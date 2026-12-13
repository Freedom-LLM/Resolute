mod common;

use common::{FakeProvider, Fixture, Reply};
use std::time::{Duration, Instant};

#[test]
fn shutdown_cancels_an_unanswered_request_within_the_grace_bound() {
    let provider = FakeProvider::start_holding(vec![Reply::text("Late answer.")], 0, Duration::from_secs(300));
    let fixture = Fixture::new("shutdown-unanswered");
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n[daemon]\nshutdown_grace_secs=1\n", provider.base_url()));
    let mut daemon = fixture.start_daemon();
    let started = fixture.cli(&["run", "--detach", "--no-setup", "Wait for an answer."]);
    assert!(started.ok, "{}", started.all());
    let until = Instant::now() + Duration::from_secs(20);
    while provider.requests().is_empty() && Instant::now() < until { std::thread::sleep(Duration::from_millis(20)); }
    assert!(!provider.requests().is_empty(), "the provider request never began");
    let sessions = resolute::storage::Layout::at(fixture.home());
    let id = started.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap().to_string();
    let began = Instant::now();
    // SAFETY: this child is owned and has not been reaped, so its PID cannot be reused.
    assert_eq!(unsafe { libc::kill(daemon.pid() as i32, libc::SIGTERM) }, 0);
    loop {
        if let Some(status) = daemon.try_wait().unwrap() { assert!(status.success(), "{status}"); break; }
        if began.elapsed() >= Duration::from_secs(8) { daemon.kill_hard(); panic!("shutdown kept an unanswered model request alive beyond its grace bound"); }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(resolute::session::Meta::read(&sessions, &id).unwrap().state, resolute::session::state::State::Detached, "{}\n{}", common::reads::must_read(&sessions.daemon_log()), common::reads::must_read(&sessions.session(&id).join("events.jsonl")));
}
