mod common;

use common::{Fixture, processes};
use std::time::{Duration, Instant, SystemTime};

fn aged(path: &std::path::Path, days: u64) {
    std::fs::write(path, b"kept").unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400)).unwrap();
}

fn a_daemon_that_swept(fixture: &Fixture) -> (bool, String) {
    let mut daemon = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the daemon starts"),
    );
    let socket = fixture.home().join("resolute.sock");
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
            return (true, log);
        }
        if daemon.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = daemon
        .output()
        .map(|out| String::from_utf8_lossy(&out.stderr).into_owned())
        .unwrap_or_default();
    (false, said)
}

#[test]
fn gate_compressed_logs_kept_for_longer_than_the_clock_can_count_are_kept() {
    let fixture = Fixture::new("logs-kept-for-ever");
    fixture.write_config("[dashboard]\nenabled = false\n\n[daemon_log]\ncompressed_retain_days = 213503982334602\n");
    let kept = fixture.home().join("daemon.log.1.gz");
    aged(&kept, 2);

    let (up, said) = a_daemon_that_swept(&fixture);
    println!("{said}");

    assert!(up, "the daemon did not come up with a long retention configured: {said}");
    assert!(
        kept.exists(),
        "a compressed log the operator asked to keep for ever was deleted: {said}"
    );
}

#[test]
fn control_a_compressed_log_past_its_retention_is_deleted() {
    let fixture = Fixture::new("logs-expired");
    fixture.write_config("[dashboard]\nenabled = false\n\n[daemon_log]\ncompressed_retain_days = 1\n");
    let expired = fixture.home().join("daemon.log.1.gz");
    aged(&expired, 2);

    let (up, said) = a_daemon_that_swept(&fixture);
    println!("{said}");

    assert!(up, "{said}");
    assert!(!expired.exists(), "the sweep did not run, so the gate beside this measures nothing: {said}");
}
