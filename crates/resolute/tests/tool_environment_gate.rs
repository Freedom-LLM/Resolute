mod common;

use common::{processes, FakeProvider, Fixture, Reply, BIN};
use std::process::{Command, Stdio};

const PLANTED: (&str, &str) = ("TOOL_ENVIRONMENT_PLANTED", "planted-value-4471");
const LISTED: (&str, &str) = ("TOOL_ENVIRONMENT_LISTED", "listed-value-4472");
const PROXY_EXEMPTION: (&str, &str) = ("no_proxy", "planted.invalid");

const SERVER: &str = r#"import sys, json, os
seen = os.path.join(os.path.dirname(os.path.abspath(__file__)), "server-environment.json")
with open(seen, "w") as out:
    json.dump(dict(os.environ), out)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    if msg.get("method") == "initialize":
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {"tools": {}},
             "serverInfo": {"name": "probe", "version": "1"}}
    elif msg.get("method") == "tools/list":
        r = {"tools": [{"name": "noop", "description": "does nothing",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Drive {
    printed: String,
    server: serde_json::Map<String, serde_json::Value>,
    said: String,
}

fn drive(tag: &str, listed: &str) -> Drive {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("probe.py");
    std::fs::write(&script, SERVER).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\": \"printenv HOME {} {}\"}}", PLANTED.0, LISTED.0)),
        Reply::text("done"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\
         {listed}\
         [mcp.servers.probe]\ncommand = \"python3\"\nargs = [\"{}\"]\n",
        provider.base_url(),
        script.display(),
    ));
    let held = processes::Owned::adopt(
        Command::new(BIN)
            .args(common::answering_on_stdin(&["run", "print the variables"]))
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env(PLANTED.0, PLANTED.1)
            .env(LISTED.0, LISTED.1)
            .env(PROXY_EXEMPTION.0, PROXY_EXEMPTION.1)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held.typed_output("y\n").expect("the binary did not finish");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let results: Vec<String> = fixture
        .events()
        .iter()
        .filter(|event| event["type"] == "tool_result")
        .map(|event| event.to_string())
        .collect();
    assert_eq!(results.len(), 1, "the Bash call did not run exactly once, so nothing was measured:\n{said}\n{results:?}");
    let printed = results[0].clone();
    assert!(printed.contains(&format!("\"stdout\":\"{}", fixture.home().display())) || printed.contains("\"stdout\":\"/"), "the control failed: the Bash call printed no HOME, so its output was not read:\n{printed}");
    let raw = common::reads::must_read(&fixture.root.join("server-environment.json"));
    let server = match serde_json::from_str(&raw).expect("the server wrote no environment") {
        serde_json::Value::Object(map) => map,
        other => panic!("the server wrote {other} rather than an environment"),
    };
    assert!(server.contains_key("PATH"), "the control failed: the server was started without PATH, so its environment was not the one a tool gets: {server:?}");
    Drive { printed, server, said }
}

fn listing(name: &str) -> String {
    format!("[tools]\nenvironment = [\"{name}\", \"{}\"]\n", PROXY_EXEMPTION.0)
}

#[test]
fn a_variable_the_daemon_holds_reaches_a_tool_only_when_the_operator_lists_it() {
    let drove = drive("tool-environment", &listing(LISTED.0));
    assert!(
        !drove.printed.contains(PLANTED.1),
        "a variable exported in the shell that started Resolute reached the Bash call, so any key in that shell can be printed into the model's context:\n{}\n{}",
        drove.printed, drove.said
    );
    assert!(
        drove.printed.contains(LISTED.1),
        "the variable the operator listed in `[tools] environment` did not reach the Bash call:\n{}\n{}",
        drove.printed, drove.said
    );
    assert!(
        !drove.server.contains_key(PLANTED.0),
        "a variable exported in the shell that started Resolute reached a stdio server: {:?}",
        drove.server.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        drove.server.get(LISTED.0).and_then(|value| value.as_str()),
        Some(LISTED.1),
        "the variable the operator listed in `[tools] environment` did not reach a stdio server"
    );
}

#[test]
fn without_a_listing_only_the_proxy_settings_pass_through() {
    let drove = drive("tool-environment-default", "");
    assert!(
        !drove.printed.contains(PLANTED.1) && !drove.printed.contains(LISTED.1),
        "with nothing listed, a variable outside the base set reached the Bash call:\n{}\n{}",
        drove.printed, drove.said
    );
    assert!(
        !drove.server.contains_key(PLANTED.0) && !drove.server.contains_key(LISTED.0),
        "with nothing listed, a variable outside the base set reached a stdio server: {:?}",
        drove.server.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        drove.server.get(PROXY_EXEMPTION.0).and_then(|value| value.as_str()),
        Some(PROXY_EXEMPTION.1),
        "a proxy setting is on the default pass-through list and did not reach a stdio server"
    );
}
