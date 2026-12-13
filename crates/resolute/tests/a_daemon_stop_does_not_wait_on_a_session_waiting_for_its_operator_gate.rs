mod common;

use common::{FakeProvider, Fixture, Reply};
use std::time::{Duration, Instant};

const GRACE_SECS: u64 = 20;

fn a_daemon_with(provider: &FakeProvider, tag: &str) -> (Fixture, common::processes::Owned) {
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = {GRACE_SECS}\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    (fixture, daemon)
}

fn the_log(fixture: &Fixture) -> String {
    common::reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|session| common::reads::absent_or_try_read(&session.path().join("events.jsonl")).unwrap_or_default())
        .collect()
}

fn waits_for_its_operator(log: &str) -> bool {
    log.lines().rfind(|line| line.contains("\"session_state_change\""))
        .is_some_and(|line| line.contains("\"to_state\":\"waiting_user_input\""))
}

fn until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done()
}

fn stop(daemon: &mut common::processes::Owned) -> Duration {
    let began = Instant::now();
    // SAFETY: the pid is the fixture's own daemon child, still unreaped.
    unsafe { libc::kill(daemon.pid() as i32, libc::SIGTERM) };
    let exited = until(Duration::from_secs(GRACE_SECS + 15), || daemon.try_wait().ok().flatten().is_some());
    assert!(exited, "the daemon did not stop within its grace period and then some");
    began.elapsed()
}

#[test]
fn a_session_waiting_for_its_operator_does_not_hold_the_daemon_for_the_grace_period() {
    let provider = FakeProvider::start(vec![Reply::text("Answered and waiting.")]);
    let (fixture, mut daemon) = a_daemon_with(&provider, "stop-idle-session");
    let run = fixture.cli(&["run", "--detach", "answer and wait"]);
    assert!(run.ok, "the control failed: run --detach did not start:\n{}", run.all());
    assert!(
        until(Duration::from_secs(20), || {
            let log = the_log(&fixture);
            log.contains("Answered and waiting.") && waits_for_its_operator(&log)
        }),
        "the session never came to wait for its operator, so nothing here was measured:\n{}",
        the_log(&fixture)
    );

    let took = stop(&mut daemon);

    assert!(
        took < Duration::from_secs(GRACE_SECS / 2),
        "the daemon spent {took:?} of its {GRACE_SECS}s grace waiting on a session that was only waiting for its operator"
    );
    assert!(
        the_log(&fixture).contains("\"to_state\":\"detached\""),
        "the waiting session was not detached when the daemon stopped:\n{}",
        the_log(&fixture)
    );
}

#[test]
fn control_a_session_in_the_middle_of_a_turn_is_waited_for() {
    let provider = FakeProvider::start_concurrent(vec![Reply::text("Slow answer.")], Duration::from_secs(6));
    let (fixture, mut daemon) = a_daemon_with(&provider, "stop-working-session");
    let run = fixture.cli(&["run", "--detach", "answer slowly"]);
    assert!(run.ok, "the control failed: run --detach did not start:\n{}", run.all());
    assert!(
        until(Duration::from_secs(20), || the_log(&fixture).contains("answer slowly")),
        "the turn never began, so nothing here was measured:\n{}",
        the_log(&fixture)
    );

    let took = stop(&mut daemon);

    assert!(
        took >= Duration::from_secs(3),
        "the daemon stopped after {took:?} without waiting for a turn that was still working"
    );
}
