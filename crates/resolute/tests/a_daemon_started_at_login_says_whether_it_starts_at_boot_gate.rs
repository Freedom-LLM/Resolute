mod common;
#[path = "common/enforcement.rs"]
mod enforcement;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Rig {
    root: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn rig(tag: &str, lingering: bool, may_turn_it_on: bool) -> Option<Rig> {
    if !Path::new("/run/systemd/system").is_dir() {
        enforcement::stood_down(
            "what setup and doctor say about lingering",
            Some("/run/systemd/system is not here, so setup does not offer start at login on this host"),
            "this gate on a host booted with systemd",
        );
        return None;
    }
    let root = resolute::storage::scratch::root().join(format!("lingering-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let stubs = root.join("bin");
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(&stubs).unwrap();
    let state = root.join("linger");
    std::fs::write(&state, if lingering { "yes" } else { "no" }).unwrap();
    script(&stubs.join("systemctl"), &format!("echo \"$@\" >> '{}'\nexit 0", root.join("systemctl-calls").display()));
    let allowed = if may_turn_it_on { format!("echo yes > '{}'\n  exit 0", state.display()) } else { "echo 'Access denied' >&2\n  exit 1".to_string() };
    script(&stubs.join("loginctl"), &format!("echo \"$@\" >> '{}'\ncase \"$1\" in\nshow-user) read held < '{}'; echo \"$held\" ;;\nenable-linger)\n  {allowed} ;;\nesac", root.join("loginctl-calls").display(), state.display()));
    Some(Rig { root })
}

impl Rig {
    fn run(&self, args: &[&str], typed: &str) -> String {
        let child = common::processes::Owned::adopt(
            Command::new(BIN)
                .args(args)
                .current_dir(&self.root)
                .env("HOME", &self.root)
                .env("RESOLUTE_HOME", self.root.join("home"))
                .env("XDG_CONFIG_HOME", self.root.join("xdg"))
                .env("PATH", self.root.join("bin"))
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("resolute ran"),
        );
        let out = child.typed_output(typed).expect("resolute finished");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    fn setup(&self, answer: &str) -> String {
        self.run(&["setup", "systemd", common::ANSWERS_ON_STDIN], &format!("y\n{answer}\n"))
    }

    fn doctor_row(&self) -> (String, String) {
        let said = self.run(&["doctor", "--json"], "");
        let start = said.find('{').unwrap_or_else(|| panic!("doctor printed no JSON: {said}"));
        let value: serde_json::Value = serde_json::Deserializer::from_str(&said[start..]).into_iter().next().unwrap().unwrap();
        let row = value["checks"].as_array().unwrap().iter().find(|row| row["check"] == "Starts at boot").cloned().unwrap_or_else(|| panic!("doctor has no row for starting at boot: {said}"));
        (row["status"].as_str().unwrap_or_default().to_string(), row["current"].as_str().unwrap_or_default().to_string())
    }

    fn calls(&self) -> String {
        common::reads::absent_or_read(&self.root.join("loginctl-calls"))
    }
}

#[test]
fn setup_says_a_daemon_without_lingering_stops_at_logout_and_names_the_command() {
    let Some(rig) = rig("off", false, false) else { return };
    let said = rig.setup("n");
    assert!(rig.root.join("systemctl-calls").exists(), "the control failed: setup did not reach systemd: {said}");
    assert!(said.contains("Lingering: off (stops at logout, does not start at boot)"), "{said}");
    assert!(said.contains("loginctl enable-linger"), "the command that turns lingering on is not named: {said}");
    assert!(!rig.calls().contains("enable-linger"), "lingering was turned on although the operator declined: {}", rig.calls());
}

#[test]
fn setup_says_a_lingering_daemon_starts_at_boot_and_names_no_repair() {
    let Some(rig) = rig("on", true, false) else { return };
    let said = rig.setup("n");
    assert!(said.contains("Lingering: on (starts at boot, runs after logout)"), "{said}");
    assert!(!said.contains("enable-linger"), "a repair is named for lingering that is already on: {said}");
}

#[test]
fn setup_turns_lingering_on_when_asked_and_says_what_happened() {
    let Some(rig) = rig("turned-on", false, true) else { return };
    let said = rig.setup("y");
    assert!(rig.calls().contains("enable-linger"), "the operator agreed and lingering was not turned on: {said}");
    assert!(said.contains("Lingering: now on (starts at boot, runs after logout)"), "{said}");
}

#[test]
fn setup_says_when_the_system_refuses_lingering_and_who_can_turn_it_on() {
    let Some(rig) = rig("refused", false, false) else { return };
    let said = rig.setup("y");
    assert!(said.contains("`loginctl enable-linger` refused (Access denied)") && said.contains("an administrator runs `sudo loginctl enable-linger"), "{said}");
}

#[test]
fn doctor_says_whether_the_daemon_starts_at_boot() {
    let Some(off) = rig("doctor-off", false, false) else { return };
    off.setup("n");
    let (status, said) = off.doctor_row();
    assert_eq!(status, "YELLOW", "{said}");
    assert!(said.contains("stops at logout, does not start at boot") && said.contains("loginctl enable-linger"), "{said}");
    let Some(on) = rig("doctor-on", true, false) else { return };
    on.setup("n");
    let (status, said) = on.doctor_row();
    assert_eq!(status, "GREEN", "{said}");
    assert!(said.contains("starts at boot"), "{said}");
}

#[test]
fn doctor_counts_a_service_enabled_only_until_the_next_boot_as_not_starting_at_boot() {
    let Some(rig) = rig("runtime-enabled", true, false) else { return };
    rig.setup("n");
    let unit = resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(rig.root.join("home")));
    let calls = rig.root.join("systemctl-calls");
    let says = |service_state: &str| {
        script(
            &rig.root.join("bin").join("systemctl"),
            &format!("echo \"$@\" >> '{}'\nif [ \"$2\" = is-enabled ]; then\n  for held in \"$@\"; do [ \"$held\" = '{unit}.service' ] && {{ echo {service_state}; exit 0; }}; done\n  echo enabled\n  exit 0\nfi\nexit 0", calls.display()),
        );
        rig.doctor_row()
    };
    let (status, said) = says("enabled-runtime");
    assert_eq!(status, "YELLOW", "a service enabled under /run, which the next boot forgets, is reported as starting the daemon at boot: {said}");
    assert!(said.contains("enabled-runtime") && said.contains(&format!("systemctl --user enable {unit}.service")), "the row does not say what a runtime enable means or how to make it last: {said}");
    let (status, said) = says("enabled");
    assert_eq!(status, "GREEN", "the control failed: an enabled service with lingering on is not called started at boot: {said}");
}
