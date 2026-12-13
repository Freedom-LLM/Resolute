#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const PLUGIN: &str = r#"import sys, json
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
        r = {"tools": [{"name": "echo", "description": "Echo text back",
                        "inputSchema": {"type": "object",
                                        "properties": {"text": {"type": "string"}}}}]}
    elif method == "tools/call":
        args = msg["params"].get("arguments", {})
        if args.get("text") == "die":
            sys.exit(3)
        r = {"content": [{"type": "text", "text": "echo: " + str(args.get("text"))}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-plugin-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(root.join("project/hello.txt"), "the file says hello\n").unwrap();

        let plugin = root.join("home/plugin.py");
        std::fs::write(&plugin, PLUGIN).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            format!(
                "[daemon]\nshutdown_grace_secs = 1\n\n\
                 [mcp_server]\nenabled = true\n\n\
                 [mcp.servers.demo]\ncommand = \"python3\"\nargs = [\"{}\"]\n",
                plugin.display()
            ),
        )
        .unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn mcp_socket(&self) -> PathBuf {
        self.home().join("mcp.sock")
    }

    fn events_path(&self, session: &str) -> PathBuf {
        self.home()
            .join("sessions")
            .join(session)
            .join("events.jsonl")
    }

    fn cli(&self, args: &[&str]) -> (String, String, bool) {
        self.cli_with_stdin(args, std::process::Stdio::null())
    }

    fn cli_at_terminal(&self, args: &[&str]) -> (String, String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.cli_with_stdin(args, std::process::Stdio::from(follower))
    }

    fn cli_with_stdin(&self, args: &[&str], stdin: std::process::Stdio) -> (String, String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin)
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            out.status.success(),
        )
    }

    fn start_daemon(&self) -> Owned {
        let daemon = Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        wait_until(|| self.socket().exists(), "the daemon socket");
        wait_until(|| self.mcp_socket().exists(), "the MCP socket");
        daemon
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn token(&self) -> String {
        let (stdout, stderr, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {stderr}");
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {stdout:?}"))
            .to_string()
    }

    fn approve_when_asked(&self, session: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            let (_, _, ok) = self.cli(&["session", "approve", session, "yes"]);
            if ok {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("nothing ever asked for permission on {session}");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn result(frame: &Value) -> &Value {
    frame
        .get("result")
        .unwrap_or_else(|| panic!("expected a result, got {frame}"))
}

fn events(fixture: &Fixture, session: &str) -> Vec<Value> {
    reads::absent_or_read(&fixture.events_path(session))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

#[test]
fn mcp_list_reports_the_installed_plugin_and_the_tools_it_declares() {
    let fixture = Fixture::new("list");
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "list"]);
    assert!(ok, "`mcp list` failed: {stderr}\n{stdout}");
    assert!(
        stdout.contains("demo"),
        "the plugin is not listed:\n{stdout}"
    );
    assert!(
        stdout.contains("echo"),
        "the tool the plugin declared is not listed:\n{stdout}"
    );
    assert!(stdout.contains("1 of 1 connected"), "{stdout}");
}

#[test]
fn a_plugin_that_will_not_start_is_reported_rather_than_hidden() {
    let fixture = Fixture::new("broken");
    std::fs::write(
        fixture.home().join("config.toml"),
        "[mcp.servers.broken]\ncommand = \"/nonexistent/plugin-binary\"\n",
    )
    .unwrap();

    let (stdout, _, ok) = fixture.cli(&["mcp", "list"]);
    assert!(
        !ok,
        "`mcp list` exited 0 with a plugin that will not start:\n{stdout}"
    );
    assert!(stdout.contains("broken"), "{stdout}");
    assert!(stdout.contains("[FAIL]"), "{stdout}");
    assert!(stdout.contains("0 of 1 connected"), "{stdout}");
}

#[test]
fn the_plugin_tool_executes_in_a_real_session_and_the_log_shows_the_call() {
    let fixture = Fixture::new("invoke");
    let daemon = fixture.start_daemon();
    let token = fixture.token();

    let mut client = Client::connect_waiting_on_a_plugin(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "plugin-gate"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "mcp__demo__echo",
            "arguments": {"text": "hello from the gate"},
        }),
    );
    fixture.approve_when_asked(&session);
    let called = client.await_id(id);
    let payload = result(&called);
    assert_eq!(
        payload["success"],
        json!(true),
        "the plugin tool failed: {payload}"
    );

    let logged = events(&fixture, &session);
    let call = logged
        .iter()
        .find(|e| {
            e["type"] == json!("tool_call") && e["payload"]["tool"] == json!("mcp__demo__echo")
        })
        .unwrap_or_else(|| panic!("no tool_call for the plugin in the log: {logged:#?}"));
    let call_id = call["payload"]["call_id"].as_str().unwrap_or_default();
    let outcome = logged
        .iter()
        .find(|e| e["type"] == json!("tool_result") && e["payload"]["call_id"] == json!(call_id))
        .expect("the plugin's tool_call has no tool_result");
    assert_eq!(outcome["payload"]["success"], json!(true));
    assert!(
        outcome["payload"]["result"]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("echo: hello from the gate"),
        "the plugin's own output is not in the log: {outcome}"
    );

    assert!(
        logged
            .iter()
            .any(|e| e["type"] == json!("perm_grant") || e["type"] == json!("perm_request")),
        "a third-party tool ran with no permission event: {logged:#?}"
    );

    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);
}

#[test]
fn a_plugin_that_dies_mid_session_takes_neither_the_session_nor_the_daemon_with_it() {
    let fixture = Fixture::new("crash");
    let daemon = fixture.start_daemon();
    let token = fixture.token();

    let mut client = Client::connect_waiting_on_a_plugin(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "crash-gate"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "mcp__demo__echo",
            "arguments": {"text": "die"},
        }),
    );
    fixture.approve_when_asked(&session);
    let crashed = client.await_id(id);
    assert!(
        crashed.get("result").is_some() || crashed.get("error").is_some(),
        "the crash produced no answer at all: {crashed}"
    );
    if let Some(payload) = crashed.get("result") {
        assert_eq!(
            payload["success"],
            json!(false),
            "a plugin that exited mid-call reported success: {payload}"
        );
    }

    let listed = client.call("session.list", json!({}));
    assert!(
        result(&listed)["sessions"].is_array(),
        "the daemon stopped answering after the plugin died"
    );

    let read = client.call(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "Read",
            "arguments": {"path": "hello.txt"},
        }),
    );
    assert_eq!(
        result(&read)["success"],
        json!(true),
        "the session was degraded into uselessness by one plugin death: {read}"
    );

    let (sessions, _, ok) = fixture.cli(&["sessions"]);
    assert!(ok);
    assert!(sessions.contains(&session), "{sessions}");

    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);
}

#[test]
fn the_operator_can_reconnect_a_plugin_from_the_cli_into_a_live_session() {
    let fixture = Fixture::new("reconnect");
    let daemon = fixture.start_daemon();
    let token = fixture.token();

    let mut client = Client::connect_waiting_on_a_plugin(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "reconnect"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let (stdout, stderr, ok) = fixture.cli(&["mcp", "reconnect", "demo", "--session", &session]);
    assert!(ok, "`mcp reconnect` failed: {stderr}{stdout}");
    assert!(stdout.contains("reconnected"), "{stdout}");

    let id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "mcp__demo__echo",
            "arguments": {"text": "after reconnect"},
        }),
    );
    fixture.approve_when_asked(&session);
    let called = client.await_id(id);
    assert_eq!(
        result(&called)["success"],
        json!(true),
        "the plugin stopped working after a reconnect: {called}"
    );

    let (_, stderr, ok) = fixture.cli(&["mcp", "reconnect", "nosuch", "--session", &session]);
    assert!(
        !ok,
        "reconnecting a server that is not there reported success"
    );
    assert!(stderr.contains("nosuch"), "{stderr}");

    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);
}
