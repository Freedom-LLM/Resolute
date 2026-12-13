mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const CHATTY_SERVER: &str = r#"import sys, json
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
while True:
    line = sys.stdin.readline()
    if not line:
        break
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"protocolVersion": "2024-11-05",
                         "capabilities": {"logging": {}},
                         "serverInfo": {"name": "indexer", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "reindex",
                                    "description": "Rebuilds the index",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "method": "notifications/progress",
              "params": {"progressToken": "job-7", "progress": 40, "total": 100,
                         "message": "walking the corpus"}})
        send({"jsonrpc": "2.0", "method": "notifications/message",
              "params": {"level": "warning", "logger": "indexer.walk",
                         "data": "skipped 3 unreadable files"}})
        send({"jsonrpc": "2.0", "method": "notifications/decorative",
              "params": {"marker": "zzunloggablezz"}})
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text", "text": "reindexed"}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn config_for(provider: &FakeProvider, script: &std::path::Path) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.indexer]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    )
}

fn run_the_chatty_server(tag: &str) -> (Fixture, String, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("chatty_server.py");
    std::fs::write(&script, CHATTY_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__indexer__reindex", "{}"),
        Reply::text("Reindexed."),
    ]);
    fixture.write_config(&config_for(&provider, &script));

    let run = fixture.cli(&["run", "reindex the corpus"]);
    let output = run.all();
    let events = fixture.events();
    (fixture, output, events)
}

#[test]
fn gate_a_progress_notification_is_captured_as_an_mcp_progress_event() {
    let (_fixture, output, events) = run_the_chatty_server("mcpprogress");

    let logged = events_of(&events, "mcp_progress");
    assert_eq!(
        logged.len(),
        1,
        "a progress notification is captured and the log has {} of \
         them: {output}",
        logged.len()
    );
    let payload = &logged[0]["payload"];
    assert_eq!(payload["server"], "indexer", "{payload:#?}");
    assert_eq!(payload["progress"], 40.0, "{payload:#?}");
    assert_eq!(payload["total"], 100.0, "{payload:#?}");
    assert_eq!(payload["message"], "walking the corpus", "{payload:#?}");
}

#[test]
fn gate_a_server_log_message_is_captured_as_an_mcp_log_event() {
    let (_fixture, output, events) = run_the_chatty_server("mcplog");

    let logged = events_of(&events, "mcp_log");
    assert_eq!(
        logged.len(),
        1,
        "a server log message is captured and the log has {} of them: \
         {output}",
        logged.len()
    );
    let payload = &logged[0]["payload"];
    assert_eq!(payload["server"], "indexer", "{payload:#?}");
    assert_eq!(payload["level"], "warning", "{payload:#?}");
    assert_eq!(
        payload["message"], "skipped 3 unreadable files",
        "{payload:#?}"
    );
}

#[test]
fn gate_both_are_visible_to_the_operator_in_real_time() {
    let (_fixture, output, _events) = run_the_chatty_server("mcplive");

    assert!(
        output.contains("walking the corpus"),
        "the server's progress was never put on the screen: {output}"
    );
    assert!(
        output.contains("skipped 3 unreadable files"),
        "the server's log message was never put on the screen: {output}"
    );
    assert!(
        output.contains("indexer"),
        "neither line named the server it came from: {output}"
    );
}

#[test]
fn control_a_notification_with_no_declared_handling_is_not_logged() {
    let (_fixture, output, events) = run_the_chatty_server("mcpother");

    let whole_log = serde_json::to_string(&events).unwrap_or_default();
    assert!(
        !whole_log.contains("zzunloggablezz"),
        "an undeclared notification was written to the log: {}",
        events
            .iter()
            .filter(|event| event.to_string().contains("zzunloggablezz"))
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(
        events_of(&events, "mcp_progress").len() + events_of(&events, "mcp_log").len(),
        2,
        "nothing was recorded, so the check above proves nothing: {output}"
    );
}
