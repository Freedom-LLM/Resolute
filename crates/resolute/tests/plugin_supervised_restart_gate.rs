mod common;

use common::{FakeProvider, Fixture, Reply};

const PLUGIN: &str = r#"import sys, json, os
with open("MARKER", "a") as fh:
    fh.write("started\n")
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
        r = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}
    elif method == "tools/list":
        r = {"tools": [{"name": "crash", "description": "Die mid-call",
                        "inputSchema": {"type": "object", "properties": {}}},
                       {"name": "ping", "description": "Answer normally",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        if msg["params"].get("name") == "crash":
            os._exit(9)
        r = {"content": [{"type": "text", "text": "pong"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Rig {
    fixture: Fixture,
    marker: std::path::PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let fixture = Fixture::new(tag);
        let dir = fixture.home().join("plugins").join("crasher");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.py");
        let marker = fixture.home().join("started.log");
        std::fs::write(
            &script,
            PLUGIN.replace("MARKER", marker.to_string_lossy().as_ref()),
        )
        .unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[plugin]\nname = \"crasher\"\nversion = \"1.0.0\"\n\
                 [command]\nexec = \"python3 {}\"\n\
                 [permissions]\nfilesystem = \"project\"\nnetwork = \"none\"\n",
                script.display()
            ),
        )
        .unwrap();
        Rig { fixture, marker }
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(&self.marker)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    fn session(&self, replies: Vec<Reply>) -> String {
        self.session_waiting(replies, 1)
    }

    fn session_waiting(&self, replies: Vec<Reply>, backoff: u32) -> String {
        let provider = FakeProvider::start(replies);
        self.fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"test-key\"\n\n\
             [plugins.confinement]\ncrasher = \"unconfined\"\n\n\
             [plugin_restart]\nbackoff_seconds = [{backoff}, {backoff}, {backoff}]\nmax_retries = 3\n\n\
             [[grants]]\ntool = \"mcp__crasher__crash\"\nscope = \"write:**\"\n\
             [[grants]]\ntool = \"mcp__crasher__ping\"\nscope = \"write:**\"\n",
            provider.base_url()
        ));
        self.fixture.cli(&["run", "do the thing"]).all()
    }

    fn events(&self) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        let sessions = self.fixture.home().join("sessions");
        for entry in common::reads::absent_or_list(&sessions) {
            let log = entry.path().join("events.jsonl");
            let text = common::reads::absent_or_read(&log);
            out.extend(
                text.lines()
                    .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()),
            );
        }
        out
    }

    fn tool_result_errors(&self) -> Vec<String> {
        self.events()
            .iter()
            .filter(|e| e["type"] == "tool_result")
            .filter_map(|e| e["payload"]["error"].as_str().map(str::to_string))
            .collect()
    }

    fn plugin_errors(&self) -> Vec<String> {
        let mut out = Vec::new();
        let sessions = self.fixture.home().join("sessions");
        for entry in common::reads::absent_or_list(&sessions) {
            let log = entry.path().join("events.jsonl");
            let text = common::reads::absent_or_read(&log);
            for line in text.lines() {
                let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                    continue;
                };
                if event["type"] == "error" && event["payload"]["source"] == "plugin" {
                    out.push(
                        event["payload"]["message"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                    );
                }
            }
        }
        out
    }
}

fn call(tool: &str) -> Reply {
    Reply::tool(tool, "{}")
}

#[test]
fn control_a_plugin_that_answers_is_never_supervised() {
    let rig = Rig::new("supctl");
    let screen = rig.session(vec![
        call("mcp__crasher__ping"),
        Reply::text("The plugin answered."),
    ]);
    println!("{screen}");
    assert_eq!(rig.starts(), 1, "a healthy plugin must not be restarted");
    assert!(
        rig.plugin_errors().is_empty(),
        "a healthy plugin wrote an error event: {:?}",
        rig.plugin_errors()
    );
    assert!(
        !screen.contains("is unavailable, so its tools cannot be called"),
        "the refusal sentence appeared for a plugin that is available:\n{screen}"
    );
}

#[test]
fn gate_a_plugin_that_dies_mid_call_is_supervised_and_restarted() {
    let rig = Rig::new("supcrash");
    let screen = rig.session(vec![
        call("mcp__crasher__crash"),
        call("mcp__crasher__ping"),
        Reply::text("Done."),
    ]);
    println!("{screen}");

    let errors = rig.plugin_errors();
    assert!(
        !errors.is_empty(),
        "every supervision step is logged as an `error` event with \
         source=plugin, and none was written:\n{screen}"
    );

    assert!(
        screen.contains("attempt 1 of 3"),
        "the restart sentence is missing:\n{screen}"
    );

    let errors = rig.tool_result_errors();
    assert!(
        errors.iter().any(|e| e == "plugin_crashed"),
        "the agent is owed a failed tool_result, error=plugin_crashed, for the call \
         the plugin died holding; the log has: {errors:?}\n{screen}"
    );
    assert!(
        !screen.contains("resolute mcp reconnect"),
        "a crashed PLUGIN was handed the MCP manual-reconnect line, which is the \
         rule for a configured MCP server:\n{screen}"
    );
}

#[test]
fn gate_a_plugin_that_keeps_crashing_is_dead_for_the_session() {
    let rig = Rig::new("supdead");
    let mut replies: Vec<Reply> = (0..8).map(|_| call("mcp__crasher__crash")).collect();
    replies.push(Reply::text("Given up."));
    let screen = rig.session_waiting(replies, 0);
    println!("{screen}");
    assert!(
        screen.contains("failed to restart after 3 attempts"),
        "the dead sentence is missing, so the cap either did not apply or was \
         never reached:\n{screen}"
    );
    assert!(
        screen.contains("unavailable for this session"),
        "the agent must be told the tools are gone for the session:\n{screen}"
    );    assert_eq!(
        rig.starts(),
        4,
        "a plugin is dead after its restarts were spent, so it was started once and \
         restarted three times; a count below that means deaths were counted with \
         no restart between them:\n{screen}"
    );
}
