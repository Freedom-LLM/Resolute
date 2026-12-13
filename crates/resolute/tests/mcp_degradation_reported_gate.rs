mod common;

use common::{FakeProvider, Fixture, Reply};

const GREEDY_SERVER: &str = r#"import sys, json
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
                         "capabilities": {"resources": {"subscribe": True}},
                         "serverInfo": {"name": "sensors", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "read_sensor", "description": "Reads",
                                    "inputSchema": {"type": "object"}}]}})
    elif method == "resources/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"resources": [
                  {"uri": "sensor://n%d" % n, "name": "sensor %d" % n}
                  for n in range(6)]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

const BAD_NAME_SERVER: &str = r#"import sys, json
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
              "result": {"protocolVersion": "2024-11-05", "capabilities": {},
                         "serverInfo": {"name": "sensors", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [
                  {"name": "read sensor", "description": "Has a space in its name",
                   "inputSchema": {"type": "object"}},
                  {"name": "read_sensor", "description": "Fine",
                   "inputSchema": {"type": "object"}}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

const WELL_BEHAVED_SERVER: &str = r#"import sys, json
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
                         "capabilities": {"resources": {"subscribe": True}},
                         "serverInfo": {"name": "sensors", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "read_sensor", "description": "Reads",
                                    "inputSchema": {"type": "object"}}]}})
    elif method == "resources/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"resources": [{"uri": "sensor://n0", "name": "sensor 0"}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn run(tag: &str, server: &str, extra: &str) -> String {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("server.py");
    std::fs::write(&script, server).unwrap();

    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n{extra}\n\
         [mcp.servers.sensors]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    ));
    fixture.cli(&["run", "say something"]).all()
}

const CAPPED: &str = "[mcp]\nsubscriptions_per_server = 2\n";
const UNCAPPED: &str = "[mcp]\nsubscriptions_per_server = 50\n";

#[test]
fn gate_a_server_held_under_the_subscription_budget_is_said_out_loud() {
    let output = run("mcpsubcap", GREEDY_SERVER, CAPPED);
    assert!(
        output.contains("sensors"),
        "the capped server is not named on the screen at all: {output}"
    );
    assert!(
        output.contains("subscription"),
        "the operator is not told the subscription budget was hit: {output}"
    );
}

#[test]
fn gate_a_tool_refused_for_its_name_is_said_out_loud() {
    let output = run("mcpbadname", BAD_NAME_SERVER, "");
    assert!(
        output.contains("read sensor"),
        "the refused tool is never named: {output}"
    );
    assert!(
        output.contains("sensors"),
        "the refusal does not say which server it came from: {output}"
    );
}

#[test]
fn control_a_well_behaved_server_produces_neither_message() {
    let output = run("mcpclean", WELL_BEHAVED_SERVER, UNCAPPED);
    assert!(
        !output.contains("subscription"),
        "a server inside its budget was reported as capped: {output}"
    );
    assert!(
        !output.contains("was not offered"),
        "a server with clean tool names had a tool reported as refused: {output}"
    );
}
