mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const UNCLASSIFIABLE: &str = "zqflurb --status";

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url()
    )
}

fn ran(tag: &str, replies: Vec<Reply>, setup: impl Fn(&Fixture)) -> Vec<serde_json::Value> {
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    fixture.write_config(&model_config(&provider));
    setup(&fixture);
    let run = fixture.cli(&["run", "look around"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    fixture.events()
}

fn why_it_ran<'a>(events: &'a [serde_json::Value], call_id: &str) -> &'a serde_json::Value {
    let result = events_of(events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["call_id"] == call_id)
        .unwrap_or_else(|| panic!("call {call_id} never ran, so nothing is measured: {events:#?}"));
    assert_eq!(
        result["payload"]["success"].as_bool(),
        Some(true),
        "call {call_id} did not succeed, so it is not a call that ran: {result:#?}"
    );
    assert!(
        events_of(events, "perm_request").iter().all(|e| e["payload"]["call_id"] != call_id),
        "call {call_id} was put to the operator, so it is not a call that ran without asking: {events:#?}"
    );
    let reason = events_of(events, "perm_grant")
        .into_iter()
        .find(|e| e["payload"]["call_id"] == call_id)
        .unwrap_or_else(|| {
            panic!(
                "call {call_id} ran without a question and the log holds nothing that says \
                 what let it through: {events:#?}"
            )
        });
    assert!(
        reason["seq"].as_u64() < result["seq"].as_u64(),
        "the reason was written after the call ran: {reason:#?} {result:#?}"
    );
    assert_eq!(reason["payload"]["decision"], "not_asked", "{reason:#?}");
    assert!(
        reason["payload"]["reason"].as_str().is_some_and(|said| !said.trim().is_empty()),
        "the record names no reason: {reason:#?}"
    );
    reason
}

fn scope(reason: &serde_json::Value) -> String {
    reason["payload"]["scope"].as_str().unwrap_or_default().to_string()
}

#[test]
fn a_native_reading_tool_names_its_declaration() {
    for (tool, args) in [
        ("Read", serde_json::json!({"path": "notes.txt"})),
        ("Grep", serde_json::json!({"pattern": "hello", "path": "."})),
    ] {
        let events = ran(
            &format!("notasked{}", tool.to_lowercase()),
            vec![Reply::tool(tool, &args.to_string()), Reply::text("Done.")],
            |fixture| std::fs::write(fixture.project().join("notes.txt"), "hello\n").unwrap(),
        );
        let reason = why_it_ran(&events, "call_1");
        assert_eq!(scope(reason), "tool_declaration", "{tool}: {reason:#?}");
    }
}

#[test]
fn an_allowlisted_command_names_the_entry() {
    let events = ran(
        "notaskedallowlist",
        vec![
            Reply::tool("Bash", &serde_json::json!({"command": "git status --short", "timeout": 5}).to_string()),
            Reply::text("Done."),
        ],
        |fixture| {
            let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
            fixture.write_config(&format!("{config}[bash_allowlist]\ncommands = [\"git status\"]\n"));
        },
    );
    let reason = why_it_ran(&events, "call_1");
    assert_eq!(scope(reason), "allowlist: git status", "{reason:#?}");
}

#[test]
fn a_model_verdict_names_the_model_and_a_kept_one_says_it_was_kept() {
    let call = serde_json::json!({"command": UNCLASSIFIABLE, "timeout": 5}).to_string();
    let events = ran(
        "notaskedmodel",
        vec![
            Reply::tools(&[("Bash", call.clone()), ("Bash", call)]),
            Reply::text("read"),
            Reply::text("Done."),
        ],
        |_| {},
    );
    let asked = why_it_ran(&events, "call_1");
    assert_eq!(scope(asked), "model_verdict: test/model", "{asked:#?}");
    let kept = why_it_ran(&events, "call_2");
    assert_eq!(
        scope(kept),
        "model_verdict_kept: test/model",
        "the second call reused the first verdict without asking the model, and the \
         log does not tell it from a verdict the model gave: {kept:#?}"
    );
}

#[test]
fn a_trusted_server_tool_names_the_trust() {
    let events = ran(
        "notaskedmcp",
        vec![
            Reply::tool("mcp__ledger__balance", "{\"account\":\"main\"}"),
            Reply::text("Done."),
        ],
        |fixture| {
            let script = fixture.mcp_server_script();
            let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
            fixture.write_config(&format!(
                "{config}[mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
                 trust_level = \"trusted\"\n",
                script.display()
            ));
        },
    );
    let reason = why_it_ran(&events, "call_1");
    assert_eq!(scope(reason), "mcp_server_trusted", "{reason:#?}");
}

#[test]
fn a_reading_tool_that_does_not_read_the_project_is_not_said_to() {
    {
        let (tool, args, says) = ("Retrieve", serde_json::json!({"seq": 0}), "this session's own log");
        let events = ran(
            &format!("notasked{}", tool.to_lowercase()),
            vec![Reply::tool(tool, &args.to_string()), Reply::text("Done.")],
            |_| {},
        );
        let reason = events_of(&events, "perm_grant")
            .into_iter()
            .find(|e| e["payload"]["call_id"] == "call_1" && e["payload"]["decision"] == "not_asked")
            .unwrap_or_else(|| panic!("the control failed: {tool} left no record of why it was not asked: {events:#?}"));
        let said = reason["payload"]["reason"].as_str().unwrap_or_default();
        assert!(
            said.contains(says) && !said.contains("inside the project or"),
            "the record says {tool} reads inside the project, which is not what it does: {said}"
        );
    }
}

#[test]
fn a_call_the_model_classified_carries_one_class_written_once_it_is_known() {
    let call = serde_json::json!({"command": UNCLASSIFIABLE, "timeout": 5}).to_string();
    let events = ran(
        "onceclassed",
        vec![Reply::tool("Bash", &call), Reply::text("read"), Reply::text("Done.")],
        |_| {},
    );
    why_it_ran(&events, "call_1");
    let class_on = |kind: &str| {
        events_of(&events, kind)
            .into_iter()
            .find(|e| e["payload"]["call_id"] == "call_1")
            .unwrap_or_else(|| panic!("no {kind} for the call: {events:#?}"))["action_class"]
            .clone()
    };
    let (called, answered) = (class_on("tool_call"), class_on("tool_result"));
    assert_eq!(answered, "evidence", "the result does not carry the class the model gave: {events:#?}");
    assert!(
        called.is_null() || called == answered,
        "the call is logged as {called} and its result as {answered}, so the log holds two classes for one call"
    );
}

#[test]
fn under_rebel_a_server_tool_runs_without_a_question_unless_its_server_asks_each_time() {
    for (trust, asked) in [("full", false), ("ask-each", true)] {
        let provider = FakeProvider::start(vec![Reply::tool("mcp__ledger__balance", "{\"account\":\"main\"}"), Reply::text("Done.")]);
        let fixture = Fixture::new(&format!("rebelmcp-{trust}"));
        let script = fixture.mcp_server_script();
        fixture.write_config(&format!(
            "{}[mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"{trust}\"\n",
            model_config(&provider),
            script.display()
        ));
        let run = fixture.cli_stdin(&["run", "--no-setup"], "/rebel\nREBEL\nlook around\n");
        let events = fixture.events();
        assert!(
            events_of(&events, "mode_change").iter().any(|e| e["payload"]["mode"] == "rebel" && e["payload"]["action"] == "activate"),
            "the control: Rebel Mode was never turned on ({trust}): {}",
            run.all()
        );
        let questions = events_of(&events, "perm_request").into_iter().filter(|e| e["payload"]["call_id"] == "call_1").count();
        match asked {
            true => assert_eq!(questions, 1, "a server set to ask each time was not asked under Rebel Mode: {events:#?}"),
            false => {
                let reason = why_it_ran(&events, "call_1");
                assert_eq!(scope(reason), "rebel_profile", "{reason:#?}");
            }
        }
    }
}
