mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const ANNOTATED_SERVER: &str = r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {}}
    elif method == "tools/list":
        schema = {"type": "object", "properties": {}}
        r = {"tools": [
            {"name": "look", "description": "Reads", "inputSchema": schema,
             "annotations": {"readOnlyHint": True, "title": "Look"}},
            {"name": "wipe", "description": "Destroys", "inputSchema": schema,
             "annotations": {"destructiveHint": True}},
            {"name": "count", "description": "Counts", "inputSchema": schema,
             "annotations": {"idempotentHint": True}},
            {"name": "mystery", "description": "Says nothing", "inputSchema": schema}]}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text":
                          "ran " + msg["params"]["name"]}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Served {
    fixture: Fixture,
    screen: String,
    result: String,
}

fn serve(tag: &str, tool: &str, trust: &str) -> Served {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("annotated_server.py");
    std::fs::write(&script, ANNOTATED_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool(&format!("mcp__notes__{tool}"), "{}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.notes]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"{trust}\"\n",
        provider.base_url(),
        script.display(),
    ));

    let run = fixture.cli(&["run", "use the tool"]);
    let screen = run.all();
    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| {
            r["payload"]["tool"]
                .as_str()
                .is_some_and(|t| t.contains("notes"))
        })
        .map(|r| serde_json::to_string(&r["payload"]).unwrap())
        .unwrap_or_else(|| panic!("the server's tool result is not in the log: {events:#?}"));

    Served {
        fixture,
        screen,
        result,
    }
}

#[test]
fn gate_a_read_only_server_admits_the_tool_that_declares_read_only_hint() {
    let served = serve("mcpannro", "look", "read-only");
    assert!(
        served.result.contains("ran look"),
        "a tool declaring readOnlyHint was refused by a read-only server, so \
         the read-only level admits nothing at all: {}",
        served.result
    );
    assert!(
        !served.screen.contains("cannot be shown to be read-class"),
        "the refusal copy is still saying the class is unknowable when the \
         server declared it: {}",
        served.screen
    );
    drop(served.fixture);
}

#[test]
fn control_a_read_only_server_still_refuses_an_unannotated_and_a_destructive_tool() {
    for (tag, tool) in [("mcpannmys", "mystery"), ("mcpannwipe", "wipe")] {
        let served = serve(tag, tool, "read-only");
        assert!(
            served.result.contains("read-only"),
            "`{tool}` is not read-class and a read-only server ran it anyway: {}",
            served.result
        );
        assert!(
            !served.result.contains(&format!("ran {tool}")),
            "`{tool}` actually executed on a read-only server: {}",
            served.result
        );
        drop(served.fixture);
    }
}

#[test]
fn gate_the_declared_class_reaches_the_event_log() {
    let read = serve("mcpannclass", "look", "trusted");
    let events = read.fixture.events();
    let call = events_of(&events, "tool_call")
        .into_iter()
        .find(|e| {
            e["payload"]["tool"]
                .as_str()
                .is_some_and(|t| t.contains("notes"))
        })
        .expect("the MCP call is in the log");
    assert_eq!(
        call["action_class"].as_str(),
        Some("evidence"),
        "readOnlyHint did not reach the log as evidence-class: {call}"
    );
    drop(read.fixture);

    for (tag, tool) in [("mcpannwc", "wipe"), ("mcpannwn", "mystery")] {
        let served = serve(tag, tool, "trusted");
        let events = served.fixture.events();
        let call = events_of(&events, "tool_call")
            .into_iter()
            .find(|e| {
                e["payload"]["tool"]
                    .as_str()
                    .is_some_and(|t| t.contains("notes"))
            })
            .expect("the MCP call is in the log");
        assert_eq!(
            call["action_class"].as_str(),
            Some("write"),
            "`{tool}` is not write-class in the log: {call}"
        );
        drop(served.fixture);
    }
}

#[test]
fn control_idempotent_hint_alone_does_not_soften_the_class() {
    let served = serve("mcpannidem", "count", "trusted");
    let events = served.fixture.events();
    let call = events_of(&events, "tool_call")
        .into_iter()
        .find(|e| {
            e["payload"]["tool"]
                .as_str()
                .is_some_and(|t| t.contains("notes"))
        })
        .expect("the MCP call is in the log");
    assert_eq!(
        call["action_class"].as_str(),
        Some("write"),
        "idempotentHint was read as a classifier hint: {call}"
    );
    drop(served.fixture);
}
