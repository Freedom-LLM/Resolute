mod common;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::Value;

fn install_hook(fixture: &Fixture, body: &str) -> String {
    let path = fixture.root.join("ask-hook.py");
    std::fs::write(
        &path,
        format!(
            "import sys\nfor line in sys.stdin:\n    \
             sys.stdout.write('{body}' + chr(10)); sys.stdout.flush()\n"
        ),
    )
    .unwrap();
    format!("python3 {}", path.display())
}

fn config(provider: &FakeProvider, hook: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookask-0001\"\n\n\
         [hooks.custom]\ngatekeeper = {{ event = \"pre_tool_call\", command = \"{hook}\", \
         scope = \"project\" }}\n",
        provider.base_url(),
    )
}

fn write_reply(fixture: &Fixture) -> Reply {
    Reply::tool(
        "Write",
        &format!(
            "{{\"path\":\"{}\",\"content\":\"hello\"}}",
            fixture.project().join("out.txt").display()
        ),
    )
}

#[test]
fn gate_a_hook_that_asks_stops_and_puts_the_question_to_the_operator() {
    let fixture = Fixture::new("hookask");
    let hook = install_hook(
        &fixture,
        r#"{\"response\":\"ask\",\"question\":\"Is this change signed off?\"}"#,
    );
    let provider = FakeProvider::start(vec![write_reply(&fixture), Reply::text("Stopped.")]);
    fixture.write_config(&config(&provider, &hook));

    let run = fixture.cli_stdin(&["run", "write the file"], "n\n");
    let screen = run.all();

    assert!(
        screen.contains("Is this change signed off?"),
        "the hook's question never reached the operator:\n{screen}"
    );
    assert!(
        !fixture.project().join("out.txt").exists(),
        "the call the operator declined ran anyway"
    );

    let events: Vec<Value> = fixture.events();

    let changes = events_of(&events, "session_state_change");
    let seq_of = |kind: &str| events.iter().find(|e| e["type"] == kind).and_then(|e| e["seq"].as_u64());
    let (called, answered) = (seq_of("tool_call").unwrap_or(0), seq_of("tool_result").unwrap_or(u64::MAX));
    assert!(
        changes
            .iter()
            .any(|e| e["payload"]["to_state"] == "waiting_permission"
                && e["seq"].as_u64().is_some_and(|seq| seq > called && seq < answered)),
        "the session never waited on the hook's question: {changes:#?}"
    );
    assert!(
        changes
            .iter()
            .any(|e| e["payload"]["from_state"] == "waiting_permission"
                && e["payload"]["to_state"] == "running"),
        "the session never left the hook's question: {changes:#?}"
    );

    let fired = events_of(&events, "hook_fired");
    assert!(
        fired
            .iter()
            .any(|e| e["payload"]["response"] == "ask" && e["payload"]["hook"] == "gatekeeper"),
        "the ask was not logged as one: {fired:#?}"
    );

    let results = events_of(&events, "tool_result");
    let calls = events_of(&events, "tool_call");
    assert!(
        !calls.is_empty() && results.len() == calls.len(),
        "{} calls were made and {} results recorded, so the declined call's outcome is not all in the log: {results:#?}",
        calls.len(),
        results.len()
    );
    assert!(
        results.iter().all(|e| e["payload"]["success"] == false),
        "a declined call recorded as a success: {results:#?}"
    );
}

#[test]
fn gate_an_answered_ask_lets_the_call_through() {
    let fixture = Fixture::new("hookaskyes");
    let hook = install_hook(
        &fixture,
        r#"{\"response\":\"ask\",\"question\":\"Is this change signed off?\"}"#,
    );
    let provider = FakeProvider::start(vec![write_reply(&fixture), Reply::text("Wrote it.")]);
    fixture.write_config(&config(&provider, &hook));

    let run = fixture.cli_stdin(&["run", "write the file"], "y\ny\n");
    let screen = run.all();

    assert!(
        screen.contains("Is this change signed off?"),
        "the question never appeared:\n{screen}"
    );
    assert!(
        fixture.project().join("out.txt").exists(),
        "the approved call did not run:\n{screen}"
    );
}

#[test]
fn gate_a_hook_that_allows_asks_the_operator_nothing() {
    let fixture = Fixture::new("hookallow");
    let hook = install_hook(&fixture, r#"{\"response\":\"allow\"}"#);
    let provider = FakeProvider::start(vec![write_reply(&fixture), Reply::text("Wrote it.")]);
    fixture.write_config(&config(&provider, &hook));

    let run = fixture.cli_stdin(&["run", "write the file"], "y\n");
    let screen = run.all();

    assert!(
        !screen.contains("Hook `gatekeeper` asks"),
        "an allowing hook put a question to the operator:\n{screen}"
    );
    assert!(
        fixture.project().join("out.txt").exists(),
        "an allowed call did not run:\n{screen}"
    );
}

#[test]
fn gate_block_still_blocks_and_is_not_the_ask_path() {
    let fixture = Fixture::new("hookblock");
    let hook = install_hook(
        &fixture,
        r#"{\"response\":\"block\",\"reason\":\"unsigned change\"}"#,
    );
    let provider = FakeProvider::start(vec![write_reply(&fixture), Reply::text("Blocked.")]);
    fixture.write_config(&config(&provider, &hook));

    let run = fixture.cli(&["run", "write the file"]);
    let screen = run.all();

    assert!(
        screen.contains("blocked this call: unsigned change"),
        "the block route did not fire:\n{screen}"
    );
    assert!(
        screen.contains("Turn it off in `[hooks.custom]`"),
        "a hook's block does not tell the operator who turns the hook off or how:\n{screen}"
    );
    assert!(
        !screen.contains("Hook `gatekeeper` asks"),
        "a block was routed through the ask path:\n{screen}"
    );
    let events: Vec<Value> = fixture.events();
    let seq_of = |kind: &str| events.iter().find(|e| e["type"] == kind).and_then(|e| e["seq"].as_u64());
    let (called, answered) = (seq_of("tool_call").unwrap_or(0), seq_of("tool_result").unwrap_or(u64::MAX));
    assert!(
        !events_of(&events, "session_state_change")
            .iter()
            .any(|e| e["payload"]["to_state"] == "waiting_user_input"
                && e["seq"].as_u64().is_some_and(|seq| seq > called && seq < answered)),
        "a block entered waiting_user_input"
    );
}
