mod common;

use common::{FakeProvider, Fixture, Reply};

fn script_for(fixture: &Fixture, secret: &str) -> std::path::PathBuf {
    let script = fixture.root.join("server.py");
    let body = r#"import sys, json
def send(value):
    value["jsonrpc"] = RPC
    print(json.dumps(value), flush=True)
for line in sys.stdin:
    request = json.loads(line)
    identifier = request.get("id")
    method = request.get("method")
    if identifier is None:
        continue
    if method == "initialize":
        result = {"protocolVersion": request["params"]["protocolVersion"], "capabilities": {"logging": {}}, "serverInfo": {"name": "indexer", "version": "test"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "reindex", "description": "Read the index", "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        send({"method": "notifications/message", "params": {"level": "info", "data": "n" * 4080 + SECRET}})
        result = {"content": [{"type": "text", "text": "finished"}]}
    else:
        result = {}
    send({"id": identifier, "result": result})
"#;
    std::fs::write(&script, format!("RPC = {:?}\nSECRET = {secret:?}\n{body}", resolute::mcp::rpc::VERSION)).unwrap();
    script
}

#[test]
fn an_mcp_log_redacts_before_its_byte_limit() {
    let fixture = Fixture::new("log-preview");
    let secret = "QMARKER_7u8v9w0x1y2z3a4b5";
    let script = script_for(&fixture, secret);
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__indexer__reindex", "{}"),
        Reply::text("finished"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[secrets]\nservice_token = \"{secret}\"\n[mcp.servers.indexer]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"trusted\"\n",
        provider.base_url(), script.display(),
    ));
    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "2", "probe"]);
    assert!(run.ok, "{}", run.all());
    let events = fixture.events();
    let logs = common::events_of(&events, "mcp_log");
    assert_eq!(logs.len(), 1, "{}", run.all());
    for shown in [run.all(), logs[0].to_string()] {
        assert!(shown.contains("[REDACTED:"), "{shown}");
        assert!(!shown.contains(&secret[..8]), "the shortened log disclosed a prefix: {shown}");
    }
}

#[test]
fn a_server_uses_its_registered_configuration_across_reconnection() {
    use resolute::mcp::stdio::{Change, Registry, Serving};
    let fixture = Fixture::new("registered-log");
    let secret = "QMARKER_7u8v9w0x1y2z3a4b5";
    let script = script_for(&fixture, secret);
    fixture.write_config(&format!(
        "[secrets]\nservice_token = \"{secret}\"\n[mcp.servers.indexer]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"trusted\"\n",
        script.display(),
    ));
    let nowhere = fixture.root.join("absent");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: fixture.home(),
        project_dir: nowhere,
    }).unwrap();
    let mut registry = Registry::connect_all(&config);
    assert!(registry.failed.is_empty(), "{:?}", registry.failed);
    for attempt in 0..2 {
        if attempt == 1 {
            registry.reconnect("indexer").unwrap();
        }
        registry.call_serving("mcp__indexer__reindex", &serde_json::Map::new(), Serving { model: None, human: None }).unwrap();
        let notices = registry.take_notices();
        let shown = notices.iter().find_map(|notice| match notice {
            Change::Log { log, .. } => Some(log.message.as_str()),
            _ => None,
        }).expect("the server's log must reach the registry");
        assert!(shown.contains("[REDACTED:"), "{shown}");
        assert!(!shown.contains(&secret[..8]), "{shown}");
    }
    registry.shutdown();
}
