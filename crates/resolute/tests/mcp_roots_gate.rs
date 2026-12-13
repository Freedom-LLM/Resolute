mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const ROOTS_SERVER: &str = r#"import sys, json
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
                         "capabilities": {"roots": {}},
                         "serverInfo": {"name": "surveyor", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "survey",
                                    "description": "Asks where it may work",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "id": 8100, "method": "roots/list"})
        reply = json.loads(sys.stdin.readline())
        roots = reply.get("result", {}).get("roots", [])
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text",
                                      "text": "roots: " + json.dumps(roots)}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn config_for(provider: &FakeProvider, script: &std::path::Path) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.surveyor]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    )
}

#[test]
fn gate_a_server_asking_for_roots_is_told_the_project_and_only_the_project() {
    let fixture = Fixture::new("mcproots");
    let script = fixture.root.join("roots_server.py");
    std::fs::write(&script, ROOTS_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__surveyor__survey", "{}"),
        Reply::text("Surveyed."),
    ]);
    fixture.write_config(&config_for(&provider, &script));

    let run = fixture.cli(&["run", "survey the project"]);
    let output = run.all();
    let events = fixture.events();

    let results = events_of(&events, "tool_result");
    let text: String = results
        .iter()
        .map(|event| serde_json::to_string(&event["payload"]).unwrap_or_default())
        .collect();

    assert!(
        text.contains("roots: ["),
        "the server was never answered: {output}\n{results:#?}"
    );
    let project = fixture.project();
    let name = project
        .file_name()
        .and_then(|n| n.to_str())
        .expect("the project has a name");
    assert!(
        text.contains(&format!("file://{}", project.display())),
        "the project root is not in the answer: {text}"
    );
    assert!(
        text.contains(name),
        "the root carries no display name: {text}"
    );

    let listed = text.matches("file://").count();
    assert_eq!(
        listed, 1,
        "a server only sees what the operator granted, and {listed} \
         roots were offered: {text}"
    );
    assert!(
        !text.contains(&format!("file://{}", fixture.home().display())),
        "the daemon's own home was exposed to a third-party server: {text}"
    );
}
