mod common;

use common::{FakeProvider, Fixture, Reply};

const TURNS: usize = 30;

fn a_long_session(tag: &str, extra_config: &str) -> (Fixture, String) {
    let mut replies: Vec<Reply> = (0..TURNS)
        .map(|n| Reply::tool("Bash", &format!("{{\"command\": \"echo turn-{n}\"}}")))
        .collect();
    replies.push(Reply::text("Finished."));
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "{extra_config}[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n[permissions]\nbash = \"allow\"\n",
        provider.base_url(),
    ));
    let said = fixture.cli(&["run", "keep going until you are finished"]).all();
    (fixture, said)
}

fn tool_calls(fixture: &Fixture) -> usize {
    fixture.events().iter().filter(|event| event["type"] == "tool_call").count()
}

#[test]
fn gate_a_session_with_no_turn_limit_runs_every_turn_the_model_asks_for() {
    let (fixture, said) = a_long_session("noturncap", "");
    assert_eq!(tool_calls(&fixture), TURNS, "a session given no turn limit was stopped by one: {said}");
    assert!(said.contains("Finished."), "the model's last turn never ran: {said}");
    assert!(!said.contains("the limit it was given"), "a limit nobody set was reported: {said}");
}

#[test]
fn control_a_turn_limit_that_is_set_still_stops_the_same_session() {
    let (fixture, said) = a_long_session("setturncap", "max_turns = 3\n\n");
    assert_eq!(tool_calls(&fixture), 3, "the configured limit did not bind: {said}");
    assert!(said.contains("This session has had 3 model turns"), "the stop does not name the operator's number: {said}");
}

#[test]
fn gate_the_retired_cycle_key_is_named_as_unused_rather_than_obeyed() {
    let (fixture, said) = a_long_session("oldcyclekey", "[limits]\nmax_tool_cycles = 2\n\n");
    assert_eq!(tool_calls(&fixture), TURNS, "a key the build does not read still capped the session: {said}");
    let check = fixture.cli(&["config", "check"]).all();
    assert!(check.contains("max_tool_cycles"), "the operator is not told the key does nothing: {check}");
}
