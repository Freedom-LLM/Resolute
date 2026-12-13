mod common;
#[path = "common/enforcement.rs"]
mod enforcement;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

#[test]
fn a_start_at_login_systemd_reports_through_the_service_alone_is_not_called_a_switched_on_socket() {
    if !std::path::Path::new("/run/systemd/system").is_dir() {
        return enforcement::stood_down(
            "the start-at-login sentence setup prints",
            Some("/run/systemd/system is not here, so setup does not offer start at login on this host"),
            "this gate on a host booted with systemd",
        );
    }
    let root = resolute::storage::scratch::root().join(format!("setup-enabled-unit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let stubs = root.join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&stubs).unwrap();
    let unit = resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(&home));
    let calls = root.join("systemctl-calls");
    let stub = stubs.join("systemctl");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$2\" = is-enabled ]; then\n  for held in \"$@\"; do [ \"$held\" = '{unit}.service' ] && exit 0; done\n  exit 1\nfi\nexit 0\n",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let child = common::processes::Owned::adopt(Command::new(BIN)
        .args(["setup", "systemd", common::ANSWERS_ON_STDIN])
        .current_dir(&root)
        .env("HOME", &root)
        .env("RESOLUTE_HOME", &home)
        .env("XDG_CONFIG_HOME", root.join("xdg"))
        .env("PATH", &stubs)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("resolute ran"));
    let out = child.typed_output("y\n").expect("resolute finished");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let asked = common::reads::absent_or_read(&calls);
    let _ = std::fs::remove_dir_all(&root);

    eprintln!("`resolute setup systemd` against a host that reports only {unit}.service enabled:\n{said}");
    assert!(asked.contains(&format!("enable --now {unit}.socket")), "the control failed: setup did not ask systemd to enable the socket:\n{asked}\n{said}");
    assert!(
        !said.contains(&format!("{unit}.socket is switched on")),
        "systemd reported only {unit}.service enabled, and setup says the socket is switched on:\n{said}"
    );
    assert!(said.contains(&format!("{unit}.service")), "{said}");
}

struct Rig {
    root: std::path::PathBuf,
    home: std::path::PathBuf,
    unit: String,
    started: Option<std::process::Child>,
}

impl Rig {
    fn at(tag: &str) -> Option<Rig> {
        if !std::path::Path::new("/run/systemd/system").is_dir() {
            enforcement::stood_down(
                "which units setup switches on for start at login",
                Some("/run/systemd/system is not here, so setup does not offer start at login on this host"),
                "this gate on a host booted with systemd",
            );
            return None;
        }
        let root = resolute::storage::scratch::root().join(format!("setup-boot-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let stubs = root.join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&stubs).unwrap();
        let unit = resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(&home));
        let stub = stubs.join("systemctl");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\n[ \"$2\" = is-active ] && exit 3\n[ \"$2\" = is-enabled ] && [ -e '{}' ] && exit 0\n[ \"$2\" = is-enabled ] && exit 1\n[ \"$2\" = enable ] && : > '{}'\nexit 0\n",
                root.join("systemctl-calls").display(),
                root.join("enabled").display(),
                root.join("enabled").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        Some(Rig { root, home, unit, started: None })
    }

    fn setup(&self, typed: &str) -> String {
        let child = common::processes::Owned::adopt(Command::new(BIN)
            .args(["setup", "systemd", common::ANSWERS_ON_STDIN])
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("RESOLUTE_HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.root.join("xdg"))
            .env("PATH", self.root.join("bin"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("resolute ran"));
        let out = child.typed_output(typed).expect("resolute finished");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    fn enables(&self) -> Vec<String> {
        common::reads::absent_or_read(&self.root.join("systemctl-calls"))
            .lines()
            .filter(|line| line.split_whitespace().nth(1) == Some("enable"))
            .map(str::to_string)
            .collect()
    }

    fn start_a_daemon_in_a_terminal(&mut self) -> u32 {
        std::fs::write(self.home.join("config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
        self.started = Some(
            Command::new("timeout")
                .args(["--kill-after=5", "120", BIN, "daemon", "start"])
                .current_dir(&self.root)
                .env("HOME", &self.root)
                .env("RESOLUTE_HOME", &self.home)
                .env("XDG_CONFIG_HOME", self.root.join("xdg"))
                .env("PATH", std::env::var("PATH").unwrap_or_default())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&self.home.join("resolute.pid")) {
                return pid;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("the control failed: the daemon started in a terminal never wrote its pid")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&self.home.join("resolute.pid")) {
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while std::time::Instant::now() < deadline && matches!(resolute::daemon::pidfile::daemon_at(&self.home.join("resolute.pid")), resolute::daemon::pidfile::Daemon::Live(_)) {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        if let Some(mut started) = self.started.take() {
            let _ = started.wait();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_yes_switches_on_and_starts_the_service_so_the_daemon_runs_at_boot_without_a_command() {
    let Some(rig) = Rig::at("yes") else { return };
    let unit = rig.unit.clone();
    let said = rig.setup("y\n");
    let enables = rig.enables();
    eprintln!("`resolute setup systemd`, yes, no daemon running:\n{said}\nenable calls: {enables:?}");
    assert!(
        enables.iter().any(|line| line.split_whitespace().any(|word| word == format!("{unit}.socket"))),
        "the control failed: setup did not switch the socket on: {enables:?}\n{said}"
    );
    assert!(
        enables.iter().any(|line| line.split_whitespace().any(|word| word == "--now") && line.split_whitespace().any(|word| word == format!("{unit}.service"))),
        "setup switched on only the socket, so at boot nothing runs the daemon or listens on the dashboard port until a command connects: {enables:?}\n{said}"
    );
    assert!(!said.contains("on the first command"), "a daemon the enabled service starts at login was said to wait for the first command:\n{said}");
}

#[test]
fn a_yes_beside_a_daemon_started_in_a_terminal_switches_the_service_on_without_starting_a_second() {
    let Some(mut rig) = Rig::at("beside") else { return };
    let unit = rig.unit.clone();
    let pid = rig.start_a_daemon_in_a_terminal();
    let said = rig.setup("y\n");
    let enables = rig.enables();
    eprintln!("`resolute setup systemd`, yes, a daemon (pid {pid}) started in a terminal:\n{said}\nenable calls: {enables:?}");
    assert!(
        enables.iter().any(|line| line.split_whitespace().any(|word| word == format!("{unit}.service"))),
        "the service was not switched on for login beside a daemon started in a terminal: {enables:?}\n{said}"
    );
    assert!(
        !enables.iter().any(|line| line.split_whitespace().any(|word| word == "--now")),
        "setup asked systemd to start the units now while a daemon started in a terminal holds this home, so systemd would start a second daemon, which refuses and restarts in a loop: {enables:?}\n{said}"
    );
    assert!(said.contains(&format!("pid {pid}")) && said.contains(&format!("systemctl --user start {unit}.service")), "setup did not name the running daemon or how to hand it to systemd:\n{said}");
    assert!(
        matches!(resolute::daemon::pidfile::daemon_at(&rig.home.join("resolute.pid")), resolute::daemon::pidfile::Daemon::Live(held) if held == pid),
        "the daemon started in a terminal did not survive setup:\n{said}"
    );
}
