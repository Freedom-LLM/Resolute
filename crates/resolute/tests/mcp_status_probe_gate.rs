mod common;

use common::Fixture;
use std::time::{Duration, Instant};

fn script(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.root.join("status-server.py");
    std::fs::write(&path, format!("RPC = {:?}\n{}", resolute::mcp::rpc::VERSION, r#"import json, pathlib, sys, time
mode = sys.argv[1]
root = pathlib.Path(sys.argv[2])
name = sys.argv[3]
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request.get("method")
    if method == "initialize":
        (root / name).write_text("started")
        if mode == "silent":
            time.sleep(90)
        if mode == "invalid":
            print("{invalid-response", flush=True)
            time.sleep(90)
        if mode == "closed":
            sys.exit(0)
        if mode == "barrier":
            until = time.monotonic() + 3
            while not all((root / peer).exists() for peer in ["alpha", "beta", "gamma"]):
                if time.monotonic() >= until:
                    sys.exit(1)
                time.sleep(0.01)
        result = {"protocolVersion": request["params"]["protocolVersion"], "capabilities": {}}
    else:
        result = {"tools": []}
    print(json.dumps({"jsonrpc": RPC, "id": request["id"], "result": result}), flush=True)
"#)).unwrap();
    path
}

fn configure(fixture: &Fixture, servers: &[(&str, &str, bool)]) {
    let script = script(fixture);
    let mut config = String::new();
    for (name, mode, enabled) in servers {
        config.push_str(&format!(
            "[mcp.servers.{name}]\ncommand = \"python3\"\nargs = [\"{}\", \"{mode}\", \"{}\", \"{name}\"]\nauto_connect = {enabled}\n",
            script.display(), fixture.root.display()
        ));
    }
    fixture.write_config(&config);
}

#[test]
fn status_starts_all_probes_before_waiting_for_any_reply() {
    let fixture = Fixture::new("status-parallel");
    configure(&fixture, &[("alpha", "barrier", true), ("beta", "barrier", true), ("gamma", "barrier", true)]);
    let listed = fixture.cli(&["mcp", "status"]);
    assert!(listed.ok, "{}", listed.all());
    let shown = listed.all();
    for name in ["alpha", "beta", "gamma"] {
        assert!(shown.contains(&format!("{name}  connected")), "{shown}");
    }
    assert!(shown.find("alpha").unwrap() < shown.find("beta").unwrap(), "{shown}");
    assert!(shown.find("beta").unwrap() < shown.find("gamma").unwrap(), "{shown}");
}

#[test]
fn silent_servers_share_one_timeout_window() {
    let fixture = Fixture::new("status-silent");
    configure(&fixture, &[("alpha", "silent", true), ("beta", "silent", true)]);
    let start = Instant::now();
    let listed = fixture.cli(&["mcp", "status"]);
    let elapsed = start.elapsed();
    assert!(listed.ok, "{}", listed.all());
    assert_eq!(listed.all().matches("did not answer within 30s").count(), 2, "{}", listed.all());
    assert!(elapsed >= Duration::from_secs(30) && elapsed < Duration::from_secs(45), "elapsed {elapsed:?}: {}", listed.all());
}

#[test]
fn malformed_initialize_is_reported_immediately_as_invalid_json() {
    let fixture = Fixture::new("status-json");
    configure(&fixture, &[("broken", "invalid", true)]);
    let start = Instant::now();
    let listed = fixture.cli(&["mcp", "status"]);
    let shown = listed.all();
    assert!(listed.ok, "{shown}");
    assert!(shown.contains("`initialize` received invalid JSON"), "{shown}");
    assert!(!shown.contains("did not answer within"), "{shown}");
    assert!(start.elapsed() < Duration::from_secs(5), "{shown}");
    assert!(!shown.contains("{invalid-response"), "{shown}");
}

#[test]
fn status_reports_closed_connections_and_respects_held_back_servers() {
    let fixture = Fixture::new("status-closed");
    configure(&fixture, &[("closed", "closed", true), ("held", "silent", false)]);
    let listed = fixture.cli(&["mcp", "status"]);
    let shown = listed.all();
    assert!(listed.ok, "{shown}");
    assert!(shown.contains("closed the connection") || shown.contains("server process exited"), "{shown}");
    assert!(shown.contains("auto_connect = false"), "{shown}");
    assert!(!shown.contains("did not answer within"), "{shown}");
    assert!(!fixture.root.join("held").exists());
}

#[test]
fn named_status_does_not_probe_other_servers() {
    let fixture = Fixture::new("status-named");
    configure(&fixture, &[("alpha", "silent", true), ("beta", "ready", true)]);
    let start = Instant::now();
    let listed = fixture.cli(&["mcp", "status", "beta"]);
    assert!(listed.ok && listed.all().contains("beta  connected"), "{}", listed.all());
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(!fixture.root.join("alpha").exists());
    let absent = fixture.cli(&["mcp", "status", "absent"]);
    assert!(!absent.ok && absent.all().contains("not a configured MCP server"), "{}", absent.all());
    assert!(!fixture.root.join("alpha").exists());
}
