mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

const UNCLASSIFIABLE: &str = "zqflurb --status";

fn prompted_as(events: &[serde_json::Value]) -> Option<String> {
    events_of(events, "perm_request")
        .iter()
        .find(|e| e["payload"]["tool"] == "Bash")
        .and_then(|e| e["payload"]["action_class"].as_str().map(str::to_string))
}

fn was_refused(events: &[serde_json::Value]) -> bool {
    events_of(events, "tool_result")
        .iter()
        .filter(|e| e["payload"]["tool"] == "Bash")
        .any(|e| {
            e["payload"]["error"] == "permission_denied"
                || e["payload"]["error"] == "permission_unanswered"
        })
}

#[test]
fn gate_a_command_only_a_model_can_classify_is_asked_about() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"{UNCLASSIFIABLE}\",\"timeout\":5}}"),
        ),
        Reply::text("read"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("layerfivemodel");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "check the status"]);
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    assert!(
        !events_of(&events, "tool_call").is_empty(),
        "the command never reached the tool pipeline: {events:#?}"
    );
    assert_eq!(
        prompted_as(&events),
        None,
        "the model said `read` and the operator was asked anyway, so layer 5 \
         never fired and the command fell to layer 6: {events:#?}"
    );
    assert!(
        !was_refused(&events),
        "the model said `read` and the call was refused: {events:#?}"
    );
}

#[test]
fn control_the_same_command_is_a_write_when_the_model_says_so() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"{UNCLASSIFIABLE}\",\"timeout\":5}}"),
        ),
        Reply::text("write"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("layerfivecontrol");
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "check the status"]);

    let events = fixture.events();
    assert_eq!(
        prompted_as(&events).as_deref(),
        Some("write"),
        "the model said `write` and the operator was never asked: {events:#?}"
    );
    assert!(
        !events_of(&events, "tool_result")
            .iter()
            .any(|e| e["payload"]["tool"] == "Bash" && e["payload"]["success"] == true),
        "a write-class command with nobody at the terminal ran: {events:#?}"
    );
    assert!(
        !run.ok && run.all().contains("waiting for an answer"),
        "a write-class command nobody answered was neither left waiting nor said to be: {}",
        run.all()
    );
}

#[test]
fn gate_a_model_that_answers_neither_word_falls_back_to_write() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"{UNCLASSIFIABLE}\",\"timeout\":5}}"),
        ),
        Reply::text("I'm sorry, I cannot help with classifying shell commands."),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("layerfivegarbage");
    fixture.write_config(&model_config(&provider));

    let _left_waiting = fixture.cli(&["run", "check the status"]);

    let events = fixture.events();
    assert_eq!(
        prompted_as(&events).as_deref(),
        Some("write"),
        "a refusal was read as a verdict and the command went through unasked, \
         which is the one way this layer could make the product less safe than \
         it was without it: {events:#?}"
    );
}

#[test]
fn a_model_read_verdict_asks_when_this_session_runs_its_tools_unconfined() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"{UNCLASSIFIABLE}\",\"timeout\":5}}"),
        ),
        Reply::text("read"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("layerfiveunconfined");
    fixture.write_config(&format!("sandbox = false\n{}", model_config(&provider)));

    let run = fixture.cli_stdin(&["run", "check the status"], "n\n");

    let events = fixture.events();
    assert!(
        !events_of(&events, "tool_call").is_empty(),
        "the command never reached the tool pipeline: {}",
        run.all()
    );
    assert!(
        prompted_as(&events).is_some(),
        "the model said `read` and a session whose tools nothing confines ran it without asking: {events:#?}"
    );
}
