mod common;

use common::Fixture;
use common::processes::Owned;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn daemon(fixture: &Fixture, verb: &str) -> Owned {
    Owned::adopt(
        Command::new(BIN)
            .args(["daemon", verb])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the binary runs"),
    )
}

fn live_pid(fixture: &Fixture) -> Option<u32> {
    let written =
        common::reads::absent_or_read(&resolute::storage::Layout::at(fixture.home()).pid());
    let pid: u32 = written.trim().parse().ok()?;
    // SAFETY: signal 0 is never delivered; it only asks whether the process exists.
    let alive = unsafe { libc::kill(pid as i32, 0) } == 0;
    alive.then_some(pid)
}

fn wait_for(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn a_restart_stops_the_running_daemon_and_starts_another() {
    let fixture = Fixture::new("daemon-restart");
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");

    let mut first = daemon(&fixture, "start");
    assert!(
        wait_for(Duration::from_secs(20), || live_pid(&fixture) == Some(first.pid())),
        "the first daemon never wrote its pid"
    );

    let mut second = daemon(&fixture, "restart");
    assert!(
        wait_for(Duration::from_secs(30), || live_pid(&fixture) == Some(second.pid())),
        "after `daemon restart` the running daemon is {:?}, not the restart's own process {}",
        live_pid(&fixture),
        second.pid()
    );
    assert!(
        wait_for(Duration::from_secs(10), || matches!(first.try_wait(), Ok(Some(_)))),
        "the daemon that was running before the restart is still running"
    );
    let status = fixture.cli(&["daemon", "status"]);
    assert!(status.ok, "the restarted daemon does not answer: {}", status.all());

    let stopped = fixture.cli(&["daemon", "stop"]);
    assert!(stopped.ok, "{}", stopped.all());
    assert!(
        wait_for(Duration::from_secs(20), || matches!(second.try_wait(), Ok(Some(_)))),
        "the restarted daemon did not stop"
    );
}
