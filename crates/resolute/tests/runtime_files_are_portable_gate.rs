#[path = "common/reads.rs"]
mod reads;

#[test]
fn runtime_files_use_their_declared_ownership_checks() {
    use resolute::daemon::{pidfile::{check_path, PidFile}, log::DaemonLog};
    let root = resolute::storage::scratch::root().join(format!("runtime-portable-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("create isolated runtime directory");
    let pid = root.join("resolute.pid");
    std::fs::write(&pid, "4294967295\n").expect("write unmarked stale PID");
    check_path(&pid, "daemon.pid_path").expect("recognize a PID without extended attributes");
    let guard = PidFile::acquire(&pid).expect("replace the stale PID");
    assert_eq!(reads::must_read(&pid), std::process::id().to_string());
    let socket = root.join("resolute.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("create actual socket");
    check_path(&socket, "daemon.socket_path").expect("recognize actual socket");
    let log = root.join("daemon.log");
    let writer = DaemonLog::open(&log, false).expect("create a marked log");
    writer.write("portable runtime started");
    drop(writer);
    let unmarked = root.join("unmarked.log");
    std::fs::copy(&log, &unmarked).expect("copy the product's bytes without xattrs");
    let writer = DaemonLog::open(&unmarked, false).expect("current log bytes remain usable without extended attributes");
    writer.write("copied log continued");
    drop(writer);
    assert!(reads::must_read(&unmarked).contains("copied log continued"));
    let foreign = root.join("document");
    std::fs::write(&foreign, "operator document").expect("create foreign file");
    for key in ["daemon.pid_path", "daemon.log_path", "daemon.socket_path"] {
        assert!(check_path(&foreign, key).is_err(), "{key} accepted an unrelated file");
    }
    assert_eq!(reads::must_read(&foreign), "operator document");
    drop(guard);
    drop(listener);
    std::fs::remove_dir_all(root).expect("remove isolated runtime fixtures");
}

#[test]
fn marking_a_file_does_not_require_extended_attributes() {
    let file = std::fs::File::open("/dev/null").unwrap();
    resolute::daemon::pidfile::mark(&file, "daemon.log_path").unwrap();
}
