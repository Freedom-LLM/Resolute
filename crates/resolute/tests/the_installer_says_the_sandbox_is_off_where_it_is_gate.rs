#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::Command;

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "installer-userns-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

fn a_program(dir: &Path, name: &str, marker: &Path, exit: i32) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\necho ran >> '{}'\nexit {exit}\n", marker.display())).expect("a stand-in program");
    let mut mode = std::fs::metadata(&path).expect("metadata").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
    std::fs::set_permissions(&path, mode).expect("executable");
}

fn the_namespace_check(tag: &str, unshare_exits: i32) -> (String, bool, bool) {
    let dir = scratch(tag);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("a bin directory");
    let (probed, doctored) = (dir.join("unshare-ran"), dir.join("resolute-ran"));
    a_program(&bin, "unshare", &probed, unshare_exits);
    a_program(&bin, "resolute", &doctored, 0);
    let driver = format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'\ncheck_namespaces\n",
        crate_root().join("install/install.sh").display()
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("sh").arg("-c").arg(&driver).env("PATH", path).output().expect("sh runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let seen = (said, probed.exists(), doctored.exists());
    let _ = std::fs::remove_dir_all(&dir);
    seen
}

#[test]
fn a_host_that_refuses_to_map_a_uid_is_told_the_sandbox_is_off_and_nothing_is_run_by_the_message() {
    let (said, probed, doctored) = the_namespace_check("refused", 1);
    assert!(probed, "the installer never tried to map a uid, so a host that refuses one reads as sandboxed: {said}");
    assert!(
        said.contains("Namespaces unavailable"),
        "a host where mapping a uid into a user namespace fails (an AppArmor restriction does this) was not told the sandbox is off: {said}"
    );
    assert!(!doctored, "printing the warning ran `resolute doctor`: a backtick in a double-quoted string is a command");
    assert!(said.contains("then run `resolute doctor` to confirm it"), "the warning lost the command it names: {said}");
}

#[test]
fn control_a_host_that_maps_a_uid_is_probed_and_nothing_is_run() {
    let (said, probed, doctored) = the_namespace_check("mapped", 0);
    assert!(probed, "the control failed: the probe was not consulted: {said}");
    assert!(!doctored, "the check ran `resolute`: {said}");
    match the_kernel_refuses_user_namespaces() {
        Some(why) => enforcement::stood_down(
            "the installer's quiet answer on a host that maps a uid",
            Some(why),
            "this gate on a host whose kernel allows unprivileged user namespaces",
        ),
        None => assert!(
            !said.contains("Namespaces unavailable"),
            "a host where mapping a uid succeeds was told the sandbox is off: {said}"
        ),
    }
}

fn the_kernel_refuses_user_namespaces() -> Option<&'static str> {
    let reads_zero = |path: &str| reads::absent_or_read(Path::new(path)).trim() == "0";
    if !Path::new("/proc/self/ns/user").exists() {
        Some("this kernel has no user namespaces")
    } else if reads_zero("/proc/sys/kernel/unprivileged_userns_clone") {
        Some("kernel.unprivileged_userns_clone is 0")
    } else if reads_zero("/proc/sys/user/max_user_namespaces") {
        Some("user.max_user_namespaces is 0")
    } else {
        None
    }
}
