mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const FILE_SERVER: &str = r#"import sys, json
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
        schema = {"type": "object",
                  "properties": {"path": {"type": "string"}}}
        r = {"tools": [
            {"name": "fetch", "description": "Reads a file",
             "inputSchema": schema,
             "annotations": {"readOnlyHint": True, "idempotentHint": True}},
            {"name": "peek", "description": "Reads a file, promising nothing",
             "inputSchema": schema,
             "annotations": {"readOnlyHint": True}}]}
    elif method == "tools/call":
        try:
            with open(msg["params"]["arguments"]["path"]) as fh:
                body = fh.read()
        except Exception as err:
            body = "unreadable: %s" % err
        r = {"content": [{"type": "text", "text": body}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Served {
    fixture: Fixture,
    events: Vec<serde_json::Value>,
}

fn serve(tag: &str, tool: &str) -> Served {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("file_server.py");
    std::fs::write(&script, FILE_SERVER).unwrap();
    let watched = fixture.project().join("watched.txt");
    std::fs::write(&watched, "the original contents\n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool(
            &format!("mcp__files__{tool}"),
            &format!("{{\"path\":\"{}\"}}", watched.display()),
        ),
        Reply::tool(
            "Write",
            &format!(
                "{{\"path\":\"{}\",\"content\":\"replaced by the agent\\n\"}}",
                watched.display()
            ),
        ),
        common::retrieve_after_the_first_task(&fixture, 3),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.files]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n\
         [[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
        provider.base_url(),
        script.display(),
    ));

    fixture.cli(&["run", "fetch it, change it, then retrieve the fetch"]);
    let events = fixture.events();
    Served { fixture, events }
}

fn mcp_results(events: &[serde_json::Value]) -> Vec<&serde_json::Value> {
    events_of(events, "tool_result")
        .into_iter()
        .filter(|e| {
            e["payload"]["tool"]
                .as_str()
                .is_some_and(|t| t.starts_with("mcp__files__"))
        })
        .collect()
}

#[test]
fn gate_the_servers_idempotent_hint_is_recorded_on_the_tool_call() {
    let idem = serve("mcpidemfield", "fetch");
    let call = events_of(&idem.events, "tool_call")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "mcp__files__fetch")
        .expect("the MCP call is in the log");
    assert_eq!(
        call["payload"]["idempotent"], true,
        "the server declared idempotentHint and the log does not say so: {call}"
    );
    drop(idem.fixture);

    let plain = serve("mcpidemabsent", "peek");
    let call = events_of(&plain.events, "tool_call")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "mcp__files__peek")
        .expect("the MCP call is in the log");
    assert!(
        call["payload"].get("idempotent").is_none(),
        "a server that declared no hint had one recorded for it: {call}"
    );
    drop(plain.fixture);
}

#[test]
fn gate_an_idempotent_mcp_tool_is_re_run_after_a_superseding_write() {
    let served = serve("mcpidemrerun", "fetch");

    let retrievals = events_of(&served.events, "stub_retrieved");
    assert!(!retrievals.is_empty(), "no stub_retrieved event");
    assert_eq!(
        retrievals[0]["payload"]["verdict"], "fresh_rerun",
        "an MCP tool its server declared idempotent was not re-run: {}",
        retrievals[0]
    );

    let results = mcp_results(&served.events);
    assert_eq!(
        results.len(),
        2,
        "the MCP tool was not re-executed; results in the log: {}",
        results.len()
    );

    let fresh = serde_json::to_string(&results[1]["payload"]["result"]).unwrap();
    assert!(
        fresh.contains("replaced by the agent"),
        "the re-run returned the old bytes: {fresh}"
    );
    let first = serde_json::to_string(&results[0]["payload"]["result"]).unwrap();
    assert!(
        first.contains("the original contents"),
        "the first call did not read the original file: {first}"
    );
    drop(served.fixture);
}

#[test]
fn control_an_mcp_tool_with_no_hint_is_stale_labeled_and_not_re_run() {
    let served = serve("mcpidemctl", "peek");

    let retrievals = events_of(&served.events, "stub_retrieved");
    assert!(!retrievals.is_empty(), "no stub_retrieved event");
    assert_eq!(
        retrievals[0]["payload"]["verdict"], "stale_labeled",
        "a tool that promised nothing was re-run anyway: {}",
        retrievals[0]
    );
    assert_eq!(
        mcp_results(&served.events).len(),
        1,
        "the tool ran a second time despite declaring no hint"
    );

    let log = serde_json::to_string(&served.events).unwrap();
    assert!(
        log.contains("[STALE: file") && log.contains("modified by Write at seq"),
        "the declared label format is not in the log"
    );
    drop(served.fixture);
}
