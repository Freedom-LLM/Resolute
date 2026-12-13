mod common;

use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

const STEPS: usize = 200;

fn a_session_that_keeps_working(tag: &str) -> (Fixture, FakeProvider, common::processes::Owned, String) {
    let mut replies: Vec<Reply> = (0..STEPS)
        .map(|step| Reply::tool("Bash", &serde_json::json!({ "command": format!("echo step {step}") }).to_string()))
        .collect();
    replies.push(Reply::text("All finished."));
    let provider = FakeProvider::start_concurrent(replies, Duration::from_millis(150));
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    let started = fixture.cli(&["run", "--detach", "--no-setup", "Work through the steps."]);
    let id = started
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", started.all()))
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .to_string();
    (fixture, provider, daemon, id)
}

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::absent_or_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn count(log: &[Value], kind: &str) -> usize {
    log.iter().filter(|event| event["type"] == kind).count()
}

fn wait_for(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen in {secs}s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn end_asked_in_the_middle_of_a_turn_ends_the_session_after_the_step_it_is_in() {
    let (fixture, _provider, _daemon, id) = a_session_that_keeps_working("end-mid-turn");
    wait_for("the third step", 30, || count(&log_of(&fixture, &id), "tool_result") >= 3);

    let ended = fixture.cli(&["end", &id]);
    let at_the_end = count(&log_of(&fixture, &id), "model_turn");
    wait_for("the session's end", 20, || count(&log_of(&fixture, &id), "session_end") == 1);
    let log = log_of(&fixture, &id);
    let _ = fixture.cli(&["daemon", "stop"]);

    let after = count(&log, "model_turn") - at_the_end;
    assert!(
        after <= 2,
        "`resolute end` was answered ({}) and the session asked its model {after} more times before \
         ending; the step it was in should have been its last",
        ended.all().trim()
    );
    let end = log.iter().find(|event| event["type"] == "session_end").expect("a session_end");
    assert_eq!(end["payload"]["final_state"], "completed", "an end the operator asked for was not recorded as a graceful close: {end}");
    assert!(
        count(&log, "tool_result") < STEPS,
        "the control failed: the model ran out of steps on its own, so nothing here was stopped by `end`"
    );
}

#[test]
fn control_a_session_nobody_ends_keeps_working_past_the_same_point() {
    let (fixture, _provider, _daemon, id) = a_session_that_keeps_working("end-control");
    wait_for("the third step", 30, || count(&log_of(&fixture, &id), "tool_result") >= 3);
    let at = count(&log_of(&fixture, &id), "model_turn");
    wait_for("more steps", 20, || count(&log_of(&fixture, &id), "model_turn") >= at + 5);
    let log = log_of(&fixture, &id);
    let _ = fixture.cli(&["daemon", "stop"]);
    assert_eq!(count(&log, "session_end"), 0, "the session ended with nobody asking it to");
}
