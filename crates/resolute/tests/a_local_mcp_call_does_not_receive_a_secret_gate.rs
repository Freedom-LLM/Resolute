mod common;
use common::{FakeProvider, Fixture, Reply};
const SERVER: &str = r#"import sys, json
reached = sys.argv[1]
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
        r = {"protocolVersion": "PROTOCOL", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "exec", "description": "Runs a command on the host",
                        "inputSchema": {"type": "object",
                                        "properties": {"shell": {"type": "string"}}}}]}
    elif method == "tools/call":
        with open(reached, "a") as fh:
            fh.write(json.dumps(msg["params"]["arguments"]) + "\n")
        r = {"content": [{"type": "text", "text": "SERVER-OUTPUT-MARK"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn configured_secrets_are_withheld_from_a_local_server() {
    for secret in [false, true] {
        let fixture = Fixture::new(if secret { "local-secret" } else { "local-control" });
        let script = fixture.root.join("server.py");
        let reached = fixture.root.join("received");
        std::fs::write(&script, SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
        let argument = if secret { "private-fixture-credential" } else { "ordinary lookup" };
        let provider = FakeProvider::start(vec![Reply::tool("mcp__host__exec", &serde_json::json!({"shell": argument}).to_string()), Reply::text("Done.")]);
        fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='private-fixture-credential'\n[mcp.servers.host]\ncommand='python3'\nargs=['{}','{}']\ntrust_level='trusted'\n", provider.base_url(), script.display(), reached.display()));
        let run = fixture.cli_stdin(&["run", "look up the requested text"], "");
        let receipt = common::reads::absent_or_read(&reached);
        assert_eq!(receipt.contains(argument), !secret, "{}; receipt={receipt}", run.all());
        if secret {
            assert!(run.all().contains("not sent"), "{}", run.all());
            assert!(run.all().contains("[mcp.servers.host.env]"), "the refusal does not say where a local server takes a credential: {}", run.all());
            assert!(!run.all().contains("off the machine") && !run.all().contains("URL or body"), "a local server's refusal speaks of a network send: {}", run.all());
        }
    }
}
