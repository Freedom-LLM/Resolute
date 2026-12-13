mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const KEY: &str = "configured-key-for-the-model-6627193";

fn called_with(tag: &str, account: &str) -> serde_json::Value {
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__ledger__balance", &serde_json::json!({"account": account}).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    let script = fixture.mcp_server_script();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"{KEY}\"\n\n\
         [mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    ));
    let run = fixture.cli(&["run", "--no-setup", "check the balance"]);
    assert!(run.all().contains("Done."), "the turn did not finish:\n{}", run.all());
    let events = fixture.events();
    events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "mcp__ledger__balance")
        .cloned()
        .unwrap_or_else(|| panic!("the call never answered, so nothing is measured: {events:#?}"))
}

#[test]
fn the_control_an_ordinary_argument_reaches_the_local_server() {
    let result = called_with("local-secret-control", "main");
    assert_eq!(result["payload"]["success"], true, "the control failed: {result:#}");
}

#[test]
fn a_configured_secret_in_the_arguments_is_not_handed_to_a_local_server() {
    let result = called_with("local-secret", KEY);
    assert_eq!(
        result["payload"]["success"], false,
        "a configured secret was handed to a local MCP server, whose code can log or forward it: {result:#}"
    );
}
