mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const PLUGIN: &str = r#"import sys, json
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
                         "serverInfo": {"name": "notes", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [
                  {"name": "list_notes", "description": "Lists notes",
                   "inputSchema": {"type": "object"}},
                  {"name": "burn_notes", "description": "Deletes everything",
                   "inputSchema": {"type": "object"}},
                  {"name": "drop_notes", "description": "Deletes everything",
                   "inputSchema": {"type": "object"},
                   "annotations": {"readOnlyHint": True}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text", "text": "done"}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

struct Rig {
    fixture: Fixture,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let fixture = Fixture::new(tag);
        let dir = fixture.home().join("plugins").join("notes");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.py");
        std::fs::write(&script, PLUGIN).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[plugin]\nname = \"notes\"\nversion = \"1.0.0\"\n\
                 [command]\nexec = \"python3 {}\"\n\
                 [permissions]\nfilesystem = \"project\"\nnetwork = \"none\"\n\n\
                 [[tools]]\nname = \"list_notes\"\naction_class = \"evidence\"\n\
                 budget = 3\n",
                script.display()
            ),
        )
        .unwrap();
        Rig { fixture }
    }

    fn call(&self, tool: &str) -> (String, Vec<serde_json::Value>) {
        let provider = FakeProvider::start(vec![
            Reply::tool(&format!("mcp__notes__{tool}"), "{}"),
            Reply::text("Done."),
        ]);
        self.fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"test-key\"\ndefault_mode = \"deep-reasoning\"\n\n\
             [plugins.confinement]\nnotes = \"unconfined\"\n\n\
             [[grants]]\ntool = \"mcp__notes__list_notes\"\nscope = \"evidence:**\"\n\
             [[grants]]\ntool = \"mcp__notes__burn_notes\"\nscope = \"write:**\"\n\
             [[grants]]\ntool = \"mcp__notes__drop_notes\"\nscope = \"write:**\"\n",
            provider.base_url()
        ));
        let output = self.fixture.cli(&["run", "do the thing"]).all();
        let events = self.fixture.events();
        (output, events)
    }
}

fn class_of(events: &[serde_json::Value], tool: &str) -> Option<String> {
    events_of(events, "tool_call")
        .iter()
        .find(|event| event["payload"]["tool"] == tool || event["payload"]["tool_name"] == tool)
        .and_then(|event| event["action_class"].as_str().map(str::to_string))
}

#[test]
fn gate_a_class_the_manifest_declares_is_the_class_that_is_used() {
    let rig = Rig::new("plugincls");
    let (output, events) = rig.call("list_notes");
    assert_eq!(
        class_of(&events, "mcp__notes__list_notes").as_deref(),
        Some("evidence"),
        "the manifest declaration was not used as Layer 0: {output}\n{:#?}",
        events_of(&events, "tool_call")
    );
}

#[test]
fn control_a_tool_the_manifest_does_not_declare_falls_back_to_write() {
    let rig = Rig::new("pluginclsfail");
    let (output, events) = rig.call("burn_notes");
    assert_eq!(
        class_of(&events, "mcp__notes__burn_notes").as_deref(),
        Some("write"),
        "an undeclared plugin tool did not fail safe to write: {output}\n{:#?}",
        events_of(&events, "tool_call")
    );
}

#[test]
fn gate_a_budget_the_manifest_declares_is_the_budget_that_is_used() {
    let rig = Rig::new("pluginbudget");
    let (output, events) = rig.call("list_notes");
    let remaining = events_of(&events, "tool_call")
        .iter()
        .find(|event| event["payload"]["tool"] == "mcp__notes__list_notes")
        .and_then(|event| event["payload"]["budget_remaining"]["session"].as_i64());
    assert_eq!(
        remaining,
        Some(2),
        "the manifest's declared budget of 3 is not the session ceiling, 2 once this \
         first call is counted: {output}\n{:#?}",
        events_of(&events, "tool_call")
    );
}

#[test]
fn control_a_tool_with_no_declared_budget_is_unlimited_by_session() {
    let rig = Rig::new("pluginnobudget");
    let (output, events) = rig.call("burn_notes");
    let remaining = events_of(&events, "tool_call")
        .iter()
        .find(|event| event["payload"]["tool"] == "mcp__notes__burn_notes")
        .and_then(|event| event["payload"]["budget_remaining"]["session"].as_i64());
    assert!(
        remaining.is_some_and(|n| n < 0),
        "an undeclared plugin tool got a session budget from somewhere: \
         {remaining:?}\n{output}"
    );
}

#[test]
fn a_plugin_cannot_class_its_own_undeclared_tool_as_a_read() {
    let rig = Rig::new("pluginclsclaim");
    let (output, events) = rig.call("drop_notes");
    assert_eq!(
        class_of(&events, "mcp__notes__drop_notes").as_deref(),
        Some("write"),
        "a tool the manifest does not declare took the class its own plugin \
         claimed for it: {output}\n{:#?}",
        events_of(&events, "tool_call")
    );
}

#[test]
fn a_standing_grant_uses_the_declared_class_of_the_call() {
    for declared in ["neutral", "write"] {
        let rig = Rig::new("plugin-scope-class");
        let manifest = rig.fixture.home().join("plugins/notes/resolute.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replace("action_class = \"evidence\"", &format!("action_class = \"{declared}\""))).unwrap();
        let provider = FakeProvider::start(vec![Reply::tool("mcp__notes__list_notes", "{}"), Reply::text("Done.")]);
        rig.fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[plugins.confinement]\nnotes = \"unconfined\"\n[[grants]]\ntool = \"mcp__notes__list_notes\"\nscope = \"neutral:**\"\n", provider.base_url()));
        let output = rig.fixture.cli_stdin(&["run", "do the thing"], "N\n").all();
        assert_eq!(output.contains("PERMISSION REQUIRED"), declared == "write", "the standing scope ignored the call class: {output}");
        assert_eq!(rig.fixture.events().iter().any(|event| event["type"] == "tool_result" && event["payload"]["success"] == true), declared == "neutral", "the class-matched grant did not determine execution: {output}");
    }
}
