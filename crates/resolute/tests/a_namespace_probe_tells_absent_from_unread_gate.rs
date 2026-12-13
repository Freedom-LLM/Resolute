#[path = "common/enforcement.rs"]
mod enforcement;

use std::os::unix::fs::PermissionsExt;

fn fake_proc(tag: &str) -> std::path::PathBuf {
    let root = resolute::storage::scratch::root().join(format!("ns-probe-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("self/ns")).unwrap();
    std::fs::create_dir_all(root.join("sys/kernel")).unwrap();
    root
}

#[test]
fn a_namespace_entry_the_probe_could_not_read_is_not_taken_for_one_that_is_not_there() {
    let absent = fake_proc("absent");
    let locked = fake_proc("locked");
    for ns in ["user", "mnt", "net", "pid"] {
        std::fs::write(locked.join("self/ns").join(ns), "").unwrap();
    }
    std::fs::set_permissions(locked.join("self/ns"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = std::fs::metadata(locked.join("self/ns/user")).is_err();
    let said_absent = resolute::install::requirements::namespaces_not_read_under(&absent);
    let said_locked = resolute::install::requirements::namespaces_not_read_under(&locked);
    let kernel = resolute::install::requirements::Kernel::probe_under(&locked);
    std::fs::set_permissions(locked.join("self/ns"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&absent);
    let _ = std::fs::remove_dir_all(&locked);
    if !unreadable {
        return enforcement::stood_down(
            "a /proc/self/ns the probe cannot read",
            Some("a mode 000 directory is searchable for this account, so an unreadable entry cannot be made here"),
            "this gate as an account without CAP_DAC_OVERRIDE (not root)",
        );
    }
    assert_eq!(said_absent, None, "the control failed: entries that are not there are called unread");
    assert!(!kernel.user_namespaces, "the control failed: an entry nobody could read was taken for a namespace");
    let why = said_locked.unwrap_or_else(|| panic!("namespace entries the probe could not read are reported as not there, so doctor says none available"));
    assert!(why.contains("Permission denied") && why.contains("/self/ns"), "{why}");
}
