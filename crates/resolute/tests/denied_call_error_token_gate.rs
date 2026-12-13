mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn gate_a_denied_call_carries_the_declared_error_token() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"secret.txt\",\"content\":\"x\"}"),
        Reply::text("I was denied."),
    ]);
    let fixture = Fixture::new("deniedtoken");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli_stdin(&["run", "write the file"], "n\n");
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Write")
        .unwrap_or_else(|| panic!("no Write tool_result at all: {events:#?}"));

    assert_eq!(
        result["payload"]["success"],
        serde_json::Value::Bool(false),
        "a denied call was not logged as a failure: {result}"
    );
    assert_eq!(
        result["payload"]["error"], "permission_denied",
        "the error field carries prose where a token is declared, so \
         nothing can count denials without parsing English: {result}"
    );
}

#[test]
fn gate_a_call_nobody_answered_is_not_recorded_as_refused_and_waits_for_an_answer() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"secret.txt\",\"content\":\"x\"}"),
        Reply::text("Nobody answered."),
    ]);
    let fixture = Fixture::new("unansweredtoken");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "write the file"]);
    let said = run.all();

    let events = fixture.events();
    assert!(
        !events_of(&events, "perm_request").is_empty(),
        "the control failed: the Write was never put to anyone, so nothing here was measured: {said}"
    );
    assert!(
        !events_of(&events, "tool_result")
            .iter()
            .any(|e| e["payload"]["error"] == "permission_denied"),
        "a call with nobody at the terminal to answer for it is counted as one an operator \
         refused, so the record of the session claims a decision nobody made: {events:#?}"
    );
    assert!(!run.ok, "a run that left its question unanswered reported success: {said}");
    assert!(
        said.contains("waiting for an answer") && said.contains("resolute attach"),
        "the run left a question open and did not say where to answer it: {said}"
    );
    assert!(!fixture.project().join("secret.txt").exists(), "the unanswered Write ran: {said}");
}

#[test]
fn control_the_agent_is_still_told_what_happened_and_what_to_do() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"secret.txt\",\"content\":\"x\"}"),
        Reply::text("I was denied."),
    ]);
    let fixture = Fixture::new("deniedtokencontrol");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli_stdin(&["run", "write the file"], "n\n");
    assert!(run.ok, "the session did not run: {}", run.all());

    let body = provider
        .requests()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        body.contains("operator denied"),
        "the model was never told a person refused: {body}"
    );
    assert!(
        body.contains("Do not reach the same result by another tool, command or form"),
        "the model was told what happened and not what to do next: {body}"
    );
}
