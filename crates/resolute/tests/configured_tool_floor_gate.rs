mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn exercise(key: &str, setting: &str) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"printf forbidden > proof.txt\"}"),
        Reply::text("Finished."),
    ]);
    let fixture = Fixture::new(key);
    fixture.write_config(&format!(
        "{setting}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\napi_key = \"test-key\"\nbase_url = \"{}\"\n",
        provider.base_url(),
    ));
    let check = fixture.cli(&["config", "check"]);
    println!("config check: {}", check.all());
    assert!(check.ok, "{}", check.all());
    let run = fixture.cli_stdin(&["run", "Write proof.txt in the project"], "y\ny\n");
    println!("run: {}", run.all());
    assert!(run.ok, "a refused tool must still let the turn finish: {}", run.all());
    let requests = provider.requests();
    assert!(!requests.is_empty(), "the fake provider must receive the turn");
    let offered: Vec<_> = requests[0]["tools"].as_array().into_iter().flatten()
        .filter_map(|tool| tool["function"]["name"].as_str()).collect();
    println!("wire tools ({}): {offered:?}", offered.len());
    let bytes = common::reads::absent_or_read_bytes(&fixture.project().join("proof.txt"));
    println!("written bytes: {bytes:?}");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    println!("tool results: {results:?}");
    assert!(bytes.is_empty(), "a forbidden tool must not write the file");
    assert!(results.iter().any(|event| {
        event["payload"]["success"] == false
            && event["payload"].to_string().contains(key)
            && event["payload"].to_string().contains("Bash")
    }), "a malicious request must be refused with its controlling key and tool value");
    assert!(!offered.contains(&"Bash"), "{key} must withhold Bash from the wire");
    if setting.contains("allowed_tools = [\"Read\"]") && key == "allowed_tools" {
        assert_eq!(offered, vec!["Read"], "the allowlist must also remove skill and server tools");
    }
}

#[test]
fn disallowed_tools_withholds_and_refuses_a_shell_call() {
    exercise("disallowed_tools", "disallowed_tools = [\"Bash\"]");
}

#[test]
fn allowed_tools_withholds_and_refuses_a_tool_outside_the_list() {
    exercise("allowed_tools", "allowed_tools = [\"Read\"]");
}

#[test]
fn a_denial_wins_over_an_allowance_for_the_same_tool() {
    exercise("disallowed_tools", "allowed_tools = [\"Bash\", \"Read\"]\ndisallowed_tools = [\"Bash\"]");
}

#[test]
fn tool_restrictions_match_tool_names_without_regard_to_case() {
    exercise("disallowed_tools", "disallowed_tools = [\"bash\"]");
}

#[test]
fn an_explicitly_empty_allowlist_allows_nothing() {
    exercise("allowed_tools", "allowed_tools = []");
}

#[test]
fn an_allowed_shell_call_still_writes_its_result() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"printf permitted > proof.txt\"}"),
        Reply::text("Finished."),
    ]);
    let fixture = Fixture::new("permitted-tool");
    fixture.write_config(&format!(
        "allowed_tools = [\"Bash\"]\n[model]\nbackend = \"custom\"\nid = \"test/model\"\napi_key = \"test-key\"\nbase_url = \"{}\"\n", provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "Write proof.txt"], "y\ny\n");
    assert!(run.ok, "{}", run.all());
    assert_eq!(common::reads::must_read_bytes(&fixture.project().join("proof.txt")), b"permitted");
    assert!(events_of(&fixture.events(), "tool_result").iter().any(|event| event["payload"]["success"] == true));
}

#[test]
fn a_skill_request_cannot_bypass_the_configured_tool_floor() {
    let provider = FakeProvider::start(vec![
        Reply::tool("skill__debug-flow", "{}"),
        Reply::text("Finished."),
    ]);
    let fixture = Fixture::new("skill-tool-floor");
    fixture.write_config(&format!(
        "allowed_tools = [\"Read\"]\n[model]\nbackend = \"custom\"\nid = \"test/model\"\napi_key = \"test-key\"\nbase_url = \"{}\"\n", provider.base_url(),
    ));
    let run = fixture.cli(&["run", "Invoke the debugging skill"]);
    assert!(run.ok, "{}", run.all());
    let requests = provider.requests();
    assert_eq!(requests[0]["tools"].as_array().expect("Read remains offered").len(), 1);
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    println!("skill tool results: {results:?}");
    assert!(results.iter().any(|event| {
        event["payload"]["success"] == false
            && event["payload"]["error"].as_str().is_some_and(|message| {
                message.contains("allowed_tools") && message.contains("skill__debug-flow")
            })
    }), "the skill dispatch must refuse with the operator's controlling configuration");
}

#[test]
fn preparation_keeps_the_starting_restriction_even_when_budgets_are_waived() {
    let fixture = Fixture::new("tool-floor-snapshot");
    fixture.write_config("disallowed_tools = [\"Bash\"]\n");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.project().join("absent-system"),
        user_dir: fixture.home(),
        project_dir: fixture.project().join(".resolute"),
    }).expect("the operator's tool restriction must load");
    let mut budgets = resolute::tools::budget::Budgets::from_config(&config);
    fixture.write_config("allowed_tools = [\"Bash\"]\n");
    budgets.set_rebel_unlimited(true);
    let result = resolute::tools::call::prepare(
        "call", "Bash", &serde_json::json!({"command": "printf permitted"}),
        &fixture.project(), None, &mut budgets,
    );
    let reason = result.expect_err("neither later configuration nor a budget waiver may allow the tool").to_string();
    assert!(reason.contains("disallowed_tools") && reason.contains("Bash"), "{reason}");
    assert_eq!(budgets.session_used("Bash"), 0, "a refusal must not consume an execution budget");
}

#[test]
fn a_server_request_cannot_bypass_the_configured_tool_floor() {
    let fixture = Fixture::new("server-tool-floor");
    let script = fixture.mcp_server_script();
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__ledger__balance", "{\"account\":\"main\"}"),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!(
        "allowed_tools = [\"Read\"]\n[model]\nbackend = \"custom\"\nid = \"test/model\"\napi_key = \"test-key\"\nbase_url = \"{}\"\n[mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"trusted\"\n",
        provider.base_url(), script.display(),
    ));
    let run = fixture.cli(&["run", "Check the account balance"]);
    assert!(run.ok, "{}", run.all());
    let requests = provider.requests();
    assert_eq!(requests[0]["tools"].as_array().expect("Read remains offered").len(), 1);
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    println!("server tool results: {results:?}");
    assert!(results.iter().any(|event| {
        event["payload"]["success"] == false
            && event["payload"]["error"].as_str().is_some_and(|message| {
                message.contains("allowed_tools") && message.contains("mcp__ledger__balance")
            })
    }), "server trust must not widen the operator's tool restriction");
}
