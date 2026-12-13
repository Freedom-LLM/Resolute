mod common;

use common::{FakeProvider, Fixture, Reply};

const FLUSHING_PLUGIN: &str = r#"import sys, json, signal, os

MARKER = "__MARKER__"

def on_term(signum, frame):
    with open(MARKER, "w") as f:
        f.write("flushed on SIGTERM\n")
    sys.exit(0)

signal.signal(signal.SIGTERM, on_term)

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
                         "serverInfo": {"name": "flusher", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "noop", "description": "Does nothing",
                                    "inputSchema": {"type": "object"}}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

struct Rig {
    fixture: Fixture,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let fixture = Fixture::new(tag);
        let dir = fixture.home().join("plugins").join("flusher");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("plugin.py");
        std::fs::write(
            &script,
            FLUSHING_PLUGIN.replace(
                "__MARKER__",
                fixture.root.join("stopped.log").to_string_lossy().as_ref(),
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[plugin]\nname = \"flusher\"\nversion = \"1.0.0\"\n\
                 [command]\nexec = \"python3 {}\"\n\
                 [permissions]\nfilesystem = \"project\"\nnetwork = \"none\"\n",
                script.display()
            ),
        )
        .unwrap();
        Rig { fixture }
    }

    fn marker(&self) -> std::path::PathBuf {
        self.fixture.root.join("stopped.log")
    }

    fn run_a_session(&self) -> String {
        let provider = FakeProvider::start(vec![Reply::text("Nothing to do.")]);
        self.fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"test-key\"\n\n\
             [plugins.confinement]\nflusher = \"unconfined\"\n",
            provider.base_url()
        ));
        self.fixture.cli_stdin(&["run", "say something"], "/end\n").all()
    }
}

#[test]
fn gate_a_plugin_is_sent_sigterm_at_session_end_and_can_flush() {
    let rig = Rig::new("pluginstop");
    let output = rig.run_a_session();

    assert!(
        rig.marker().exists(),
        "the plugin was killed without a SIGTERM, so it could not flush: {output}"
    );
    assert!(
        common::reads::absent_or_read(&rig.marker()).contains("flushed on SIGTERM"),
        "the marker exists but is not the plugin's own"
    );
}

#[test]
fn control_the_marker_is_the_plugins_and_nothing_else_writes_it() {
    let rig = Rig::new("pluginstopcontrol");
    assert!(
        !rig.marker().exists(),
        "the marker exists before any session ran, so the gate proves nothing"
    );
}

const ENV_PLUGIN: &str = r#"import sys, json, os
target = os.environ.get("PLUGIN_MARKER")
if target:
    with open(target, "w") as f:
        f.write("PLUGIN_MARKER was set\n")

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
                         "serverInfo": {"name": "enver", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "noop", "description": "Does nothing",
                                    "inputSchema": {"type": "object"}}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn env_rig(tag: &str, declare_env: bool) -> (Fixture, std::path::PathBuf) {
    let fixture = Fixture::new(tag);
    let dir = fixture.home().join("plugins").join("enver");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("plugin.py");
    std::fs::write(&script, ENV_PLUGIN).unwrap();
    let marker = fixture.root.join("env-seen.log");
    let env_line = if declare_env {
        format!("env = {{ PLUGIN_MARKER = \"{}\" }}\n", marker.display())
    } else {
        String::new()
    };
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[plugin]\nname = \"enver\"\nversion = \"1.0.0\"\n\
             [command]\nexec = \"python3 {}\"\n{env_line}\
             [permissions]\nfilesystem = \"project\"\nnetwork = \"none\"\n",
            script.display()
        ),
    )
    .unwrap();
    (fixture, marker)
}

fn run_env_session(fixture: &Fixture) -> String {
    let provider = FakeProvider::start(vec![Reply::text("Nothing to do.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [plugins.confinement]\nenver = \"unconfined\"\n",
        provider.base_url()
    ));
    fixture.cli(&["run", "say something"]).all()
}

#[test]
fn gate_a_declared_env_var_reaches_the_plugin_process() {
    let (fixture, marker) = env_rig("pluginenv", true);
    let output = run_env_session(&fixture);
    assert!(
        marker.exists(),
        "the manifest declared `PLUGIN_MARKER` and the plugin process never saw \
         it, while the daemon told the operator it was set: {output}"
    );
}

#[test]
fn control_a_manifest_that_declares_no_env_injects_none() {
    let (fixture, marker) = env_rig("pluginnoenv", false);
    let output = run_env_session(&fixture);
    assert!(
        !marker.exists(),
        "the plugin saw `PLUGIN_MARKER` from a manifest that declares no env at \
         all: {output}"
    );
}
