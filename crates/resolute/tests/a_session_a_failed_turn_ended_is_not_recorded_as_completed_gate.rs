mod common;

use common::{FakeProvider, Fixture, Reply};

fn ended_state(events: &[serde_json::Value]) -> Option<String> {
    events
        .iter()
        .rev()
        .find(|event| event["type"] == "session_state_change")
        .and_then(|event| event["payload"]["to_state"].as_str().map(str::to_string))
}

#[test]
fn a_run_whose_turn_failed_ends_failed_and_not_completed_by_the_operator() {
    let fixture = Fixture::new("failed-turn-end");
    let provider = FakeProvider::start(vec![
        Reply::failure(400, "{\"error\": {\"message\": \"this request cannot be served\"}}"),
        Reply::failure(400, "{\"error\": {\"message\": \"this request cannot be served\"}}"),
        Reply::failure(400, "{\"error\": {\"message\": \"this request cannot be served\"}}"),
        Reply::failure(400, "{\"error\": {\"message\": \"this request cannot be served\"}}"),
    ]);
    fixture.write_config(&format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    assert!(!run.ok, "a run whose only turn failed reported success:\n{}", run.all());
    let events = fixture.events();
    assert_eq!(
        ended_state(&events).as_deref(),
        Some("failed"),
        "the log closes a session whose turn failed as something other than failed:\n{}",
        run.all()
    );
}

#[test]
fn control_a_run_whose_turn_answered_ends_completed() {
    let fixture = Fixture::new("answered-turn-end");
    let provider = FakeProvider::start(vec![Reply::text("done")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    assert!(run.ok, "{}", run.all());
    assert_eq!(ended_state(&fixture.events()).as_deref(), Some("completed"));
}

#[test]
fn a_run_stopped_at_its_turn_limit_ends_failed_and_not_completed_by_the_operator() {
    let fixture = Fixture::new("turn-limit-end");
    std::fs::write(fixture.project().join("a.txt"), "alpha\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"a.txt\"}"),
        Reply::tool("Read", "{\"path\":\"a.txt\"}"),
        Reply::tool("Read", "{\"path\":\"a.txt\"}"),
        Reply::text("done"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "--max-turns", "1", "read it"], "/end\n");
    let events = fixture.events();
    assert_eq!(
        ended_state(&events).as_deref(),
        Some("failed"),
        "the log closes a session its turn limit stopped as something other than failed:\n{}\n{:?}",
        run.all(),
        events.iter().filter(|e| e["type"] == "session_state_change").map(|e| e["payload"].clone()).collect::<Vec<_>>()
    );
}
