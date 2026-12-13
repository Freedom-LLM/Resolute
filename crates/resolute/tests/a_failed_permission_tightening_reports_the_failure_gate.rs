use resolute::daemon::log::DaemonLog;
use resolute::storage::perms::{Class, Outcome, Policy, enforce};
use std::os::unix::fs::PermissionsExt;

#[test]
fn a_failed_permission_tightening_is_neither_missing_nor_already_tight() {
    let path = std::path::Path::new("/proc/self/status");
    let before = std::fs::metadata(path)
        .expect("the process status fixture must exist")
        .permissions()
        .mode();
    let outcome = enforce(path, Class::Data, Policy::default(), &DaemonLog::stderr_only());
    match outcome {
        Outcome::Unchanged { at, why } => {
            assert_ne!(at & 0o077, 0, "the fixture did not require tightening");
            assert!(!why.is_empty(), "the failed chmod lost its reason");
        }
        other => panic!("a failed chmod was reported as {other:?}"),
    }
    assert_eq!(
        std::fs::metadata(path)
            .expect("the process status fixture must remain")
            .permissions()
            .mode(),
        before,
        "the read-only kernel file unexpectedly changed"
    );
}
