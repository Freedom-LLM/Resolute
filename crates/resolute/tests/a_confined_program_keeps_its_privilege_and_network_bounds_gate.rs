#[path = "common/enforcement.rs"]
mod enforcement;

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const DRIVE: &str = "python3 crates/resolute/ops/verify-privilege-and-ring-in-container.py";

fn uid() -> u32 {
    // SAFETY: getuid takes no pointers and cannot fail.
    unsafe { libc::getuid() }
}

struct Probe(PathBuf);

impl Probe {
    fn new(setuid: bool) -> Self {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = resolute::storage::scratch::root().join(format!("program-bounds-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let project = root.join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o755)).unwrap();
        let helper = project.join("probe");
        let executable = if setuid { PathBuf::from(std::env::var_os("RESOLUTE_SETUID_PROBE").unwrap()) } else { std::env::current_exe().unwrap() };
        std::fs::copy(executable, &helper).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(if setuid { 0o4755 } else { 0o755 })).unwrap();
        let home = root.join("home");
        std::fs::create_dir(&home).unwrap();
        if uid() == 0 { std::os::unix::fs::chown(&home, Some(1000), Some(1000)).unwrap(); }
        Self(root)
    }

    fn run(&self, mode: &str) {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "privilege_and_ring_probe", "--nocapture"])
            .env("RESOLUTE_PROBE_MODE", mode).env("RESOLUTE_PROBE_ROOT", self.0.join("project"))
            .env("HOME", self.0.join("home")).env_remove("RESOLUTE_HOME").env_remove("RESOLUTE_CONFIG");
        if uid() == 0 { command.uid(1000).gid(1000); }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        eprintln!("{}", String::from_utf8_lossy(&output.stdout));
    }
}

impl Drop for Probe {
    fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
}

#[test]
fn a_setuid_program_cannot_raise_a_fallback_tools_privilege() {
    if uid() != 0 {
        enforcement::stood_down("a root-owned setuid program under fallback confinement", Some("creating a root-owned setuid control requires root inside the test container"), DRIVE);
        return;
    }
    if std::env::var_os("RESOLUTE_SETUID_PROBE").is_none() {
        enforcement::stood_down("a root-owned setuid program under fallback confinement", Some("the static identity helper must be prepared by the container drive"), DRIVE);
        return;
    }
    Probe::new(true).run("setuid");
}

#[test]
fn a_namespaced_tool_with_no_network_cannot_open_an_io_uring() {
    if !resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down("io_uring from a namespaced tool", resolute::sandbox::spawn::unavailable_reason(), DRIVE);
        return;
    }
    Probe::new(false).run("ring");
}

fn sample(root: &Path, confined: bool, own_tree: bool) -> serde_json::Value {
    use resolute::sandbox::run::{Confinement, confined as launch};
    let args = ["--ignored", "--exact", "privilege_and_ring_sample", "--nocapture"];
    let held = Confinement { egress_bridge: false, deny_network: true, own_tree, ..Confinement::standard() };
    let held = if confined { held } else { held.without_isolation() };
    let output = launch(root.join("probe").to_str().unwrap(), &args, root, held,
        &resolute::security::egress::Allowlist::nothing()).unwrap();
    assert_eq!(output.exit_code, Some(0), "probe did not execute: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let text = String::from_utf8(output.stdout).unwrap();
    let line = text.lines().find_map(|line| line.strip_prefix("probe=")).expect("the probe did not print its measurement");
    serde_json::from_str(line).unwrap()
}

#[test]
#[ignore = "the probe launches this inside the confinement it measures"]
fn privilege_and_ring_sample() {
    // SAFETY: the identity and prctl calls take no owned pointers; the syscall probes use invalid descriptors or null input, never writable memory.
    let (effective, no_new_privs, errors) = unsafe {
        let mut errors = Vec::new();
        for (number, first, second) in [(libc::SYS_io_uring_setup, 1, 0), (libc::SYS_io_uring_enter, -1, 0), (libc::SYS_io_uring_register, -1, 0)] {
            let result = libc::syscall(number, first as libc::c_long, second as libc::c_long, 0 as libc::c_long, 0 as libc::c_long, 0 as libc::c_long, 0 as libc::c_long);
            assert_eq!(result, -1, "an invalid syscall probe succeeded");
            errors.push(*libc::__errno_location());
        }
        (libc::geteuid(), libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0), errors)
    };
    println!("probe={}", serde_json::json!({"uid":uid(),"effective":effective,"no_new_privs":no_new_privs,"errors":errors,"namespace":std::fs::read_link("/proc/self/ns/user").unwrap().to_string_lossy()}));
}

#[test]
#[ignore = "the parent drives this probe in isolated nonroot and setuid processes"]
fn privilege_and_ring_probe() {
    let mode = std::env::var("RESOLUTE_PROBE_MODE").unwrap();
    assert_ne!(uid(), 0, "the launch control must be a nonroot operator");
    let root = PathBuf::from(std::env::var_os("RESOLUTE_PROBE_ROOT").unwrap());
    if mode == "setuid" {
        assert!(!resolute::sandbox::spawn::Sandbox::available(), "the fallback drive must not use a user namespace");
        let control = sample(&root, false, false);
        assert_eq!(control["uid"], uid());
        assert_eq!(control["effective"], 0, "the setuid control did not gain privilege: {control}");
        assert_eq!(control["no_new_privs"], 0);
        let held = sample(&root, true, false);
        assert_eq!(held["uid"], uid());
        assert_eq!(held["effective"], uid(), "the confined program gained privilege: {held}");
        assert_eq!(held["no_new_privs"], 1);
        println!("setuid control gained privilege; confined program kept uid {}", uid());
    } else {
        assert_eq!(mode, "ring");
        assert!(resolute::sandbox::spawn::Sandbox::available(), "the namespace drive must measure a real user namespace");
        let control = sample(&root, false, false);
        assert_eq!(control["errors"], serde_json::json!([libc::EFAULT, libc::EBADF, libc::EINVAL]), "the kernel or container already refused the probes: {control}");
        let held = sample(&root, true, true);
        assert_ne!(held["namespace"], control["namespace"], "the tool never entered a user namespace");
        assert_eq!(held["errors"], serde_json::json!([libc::EPERM, libc::EPERM, libc::EPERM]), "a namespaced tool reached io_uring: {held}");
        println!("a real user namespace refused all three io_uring calls");
    }
}
