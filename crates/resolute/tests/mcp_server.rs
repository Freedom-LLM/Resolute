#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-mcp-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n",
        )
        .unwrap();
        std::fs::write(root.join("project/hello.txt"), "the file says hello\n").unwrap();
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
        let daemon = self.start_daemon_waiting_for_control();
        drop(mcp_client::wait_for_socket(&self.mcp_socket(), Duration::from_secs(20)));
        daemon
    }

    fn start_daemon_waiting_for_control(&self) -> Owned {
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
        drop(mcp_client::wait_for_socket(&self.socket(), Duration::from_secs(20)));
        daemon
    }

    fn list_the_project(&self) {
        let stream = std::os::unix::net::UnixStream::connect(self.socket()).expect("the daemon socket");
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let message = json!({"type": "project.create", "path": self.project().display().to_string()});
        (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
        for line in BufReader::new(&stream).lines() {
            let frame: Value = serde_json::from_str(&line.expect("a frame")).expect("json");
            if frame["type"] == "reply" || frame["type"] == "error" {
                assert_eq!(frame["type"], "reply", "the fixture folder was not made a project: {frame}");
                return;
            }
        }
        panic!("the daemon closed without answering {message}");
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn token(&self, args: &[&str]) -> String {
        let mut argv = vec!["mcp", "server", "token", "generate"];
        argv.extend_from_slice(args);
        let (stdout, stderr, ok) = self.cli_at_terminal(&argv);
        assert!(ok, "token generate failed: {stderr}");
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {stdout:?}"))
            .to_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}


fn result(frame: &Value) -> &Value {
    frame
        .get("result")
        .unwrap_or_else(|| panic!("expected a result, got {frame}"))
}

fn error_code(frame: &Value) -> i64 {
    frame
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("expected an error, got {frame}"))
}

#[test]
fn an_external_client_authenticates_and_drives_a_session() {
    let fixture = Fixture::new("drive");
    let daemon = fixture.start_daemon();
    let token = fixture.token(&[]);

    let mut client = Client::connect(&fixture.mcp_socket());

    let refused = client.call("session.list", json!({}));
    assert_eq!(
        error_code(&refused),
        -32002,
        "an unauthenticated client must be refused, not served"
    );

    let hello = client.authenticate(&token, "integration-test");
    assert_eq!(result(&hello)["trust"], json!("operator"));
    assert_eq!(result(&hello)["serverInfo"]["name"], json!("resolute"));
    assert_eq!(
        result(&hello)["source"]["license"],
        json!("AGPL-3.0-only"),
        "a network client of the server is not offered the program's source: {hello}"
    );
    assert!(
        result(&hello)["source"]["source"].as_str().is_some_and(|source| source.ends_with("-source.tar.gz")),
        "the server's source offer names no source archive: {hello}"
    );

    let tools = client.call("tools/list", json!({}));
    let names: Vec<String> = result(&tools)["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    for expected in [
        "session.start",
        "tool.call",
        "memory.summary",
        "mode.list",
        "events.replay",
        "prompt.list",
        "scoreboard.get",
    ] {
        assert!(names.contains(&expected.to_string()), "missing {expected}");
    }

    let started = client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    );
    let session_id = result(&started)["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();
    assert!(session_id.starts_with("s_"));

    let (stdout, _, ok) = fixture.cli(&["sessions"]);
    assert!(ok);
    assert!(
        stdout.contains(&session_id),
        "`resolute sessions` does not show the MCP-started session:\n{stdout}"
    );

    let status = client.call("session.status", json!({"session_id": session_id}));
    assert_eq!(result(&status)["session_id"], json!(session_id));
    assert!(result(&status)["tool_count"].as_u64().unwrap() > 0);
    assert!(
        result(&status)["gates"]["locked"].is_array(),
        "session.status does not say which gates are locked: {status}"
    );
    assert!(
        result(&status)["tokens"].is_object(),
        "session.status carries no token count: {status}"
    );

    let called = client.call(
        "tools/call",
        json!({
            "name": "tool.call",
            "arguments": {
                "session_id": session_id,
                "tool": "Read",
                "arguments": {"path": "hello.txt"},
            }
        }),
    );
    let payload = result(&called);
    assert_eq!(
        payload["success"],
        json!(true),
        "the Read failed: {payload}"
    );
    assert_eq!(payload["tool"], json!("Read"));
    assert!(
        payload["result"]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("the file says hello"),
        "the tool result did not carry the file: {payload}"
    );

    let call_id = payload["call_id"].as_str().unwrap().to_string();
    let replayed = client.call("events.replay", json!({"session_id": session_id}));
    let types: Vec<String> = result(&replayed)["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["type"].as_str().map(str::to_string))
        .collect();
    assert!(types.contains(&"session_start".to_string()));
    assert!(types.contains(&"tool_result".to_string()));
    assert!(
        result(&replayed)["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["payload"]["call_id"].as_str() == Some(call_id.as_str())),
        "the external call is not in the session log"
    );
    let asked = result(&replayed)["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "tool_call" && e["payload"]["call_id"].as_str() == Some(call_id.as_str()))
        .cloned()
        .unwrap_or_default();
    assert!(
        asked["payload"]["requested_by"].as_str().is_some_and(|by| by.starts_with("MCP client")),
        "the log does not say which external client asked for the call: {asked}"
    );
    assert_eq!(
        result(&replayed)["unreadable"],
        json!(0),
        "a whole log was replayed as having unreadable lines"
    );
    let log = fixture
        .home()
        .join("sessions")
        .join(&session_id)
        .join("events.jsonl");
    let mut appended = std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .expect("the session log");
    std::io::Write::write_all(&mut appended, b"THIS IS NOT AN EVENT {{\n").expect("a torn line");
    drop(appended);
    let torn = client.call("events.replay", json!({"session_id": session_id}));
    assert_eq!(
        result(&torn)["unreadable"],
        json!(1),
        "a line the replay could not read was dropped with nothing said: {torn}"
    );

    let stopped = client.call("session.stop", json!({"session_id": session_id}));
    assert_eq!(result(&stopped)["stopped"], json!(true));

    fixture.stop_daemon(daemon);
}

#[test]
fn a_tool_call_the_caller_got_wrong_is_answered_as_invalid_params() {
    let fixture = Fixture::new("caller-errors");
    let daemon = fixture.start_daemon();
    let operator = fixture.token(&[]);
    let mut driver = Client::connect(&fixture.mcp_socket());
    driver.authenticate(&operator, "driver");
    let session_id = result(&driver.call("session.start", json!({"project_path": fixture.project().display().to_string()})))["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let unknown = driver.call("tool.call", json!({"session_id": "s_no_such_session", "tool": "Read", "arguments": {"path": "hello.txt"}}));
    let not_an_object = driver.call("tool.call", json!({"session_id": session_id, "tool": "Read", "arguments": "hello.txt"}));
    fixture.stop_daemon(daemon);
    assert_eq!(error_code(&unknown), -32602, "a session id the caller got wrong was answered as the server's own failure: {unknown}");
    assert_eq!(error_code(&not_an_object), -32602, "arguments that are not an object were run as no arguments: {not_an_object}");
}

#[test]
fn a_monitor_sees_metadata_and_a_limited_client_sees_only_its_own_tools() {
    let fixture = Fixture::new("trust");
    let daemon = fixture.start_daemon();

    let operator = fixture.token(&[]);
    let monitor = fixture.token(&["--trust", "monitor"]);
    let limited = fixture.token(&["--trust", "limited", "--tools", "Glob", "--projects", fixture.project().to_str().unwrap()]);

    let mut driver = Client::connect(&fixture.mcp_socket());
    driver.authenticate(&operator, "driver");
    let session_id = result(&driver.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let read = driver.call(
        "tool.call",
        json!({
            "session_id": session_id,
            "tool": "Read",
            "arguments": {"path": "hello.txt"},
        }),
    );
    assert_eq!(result(&read)["success"], json!(true));

    let mut watcher = Client::connect(&fixture.mcp_socket());
    watcher.authenticate(&monitor, "dashboard");
    let denied = watcher.call(
        "tool.call",
        json!({"session_id": session_id, "tool": "Read", "arguments": {"path": "hello.txt"}}),
    );
    assert_eq!(
        error_code(&denied),
        -32003,
        "a monitor must not be able to run a tool"
    );

    let driven = driver.call("session.status", json!({"session_id": session_id}));
    assert!(
        result(&driven).get("pending_facts").is_some(),
        "the control failed: the operator's status carries no pending_facts field, so its absence below measures nothing: {driven}"
    );
    let watched = watcher.call("session.status", json!({"session_id": session_id}));
    assert!(
        result(&watched).get("session_id").is_some()
            && result(&watched).get("pending_facts").is_none()
            && result(&watched).get("question").is_none(),
        "a monitor reads what the operator is being asked to approve: {watched}"
    );

    let replayed = watcher.call("events.replay", json!({"session_id": session_id}));
    let events = result(&replayed)["events"].as_array().unwrap().clone();
    assert!(!events.is_empty(), "a monitor sees the event stream");
    for event in &events {
        assert!(
            event.get("payload").is_none(),
            "a monitor must never see a payload: {event}"
        );
        assert!(event.get("type").is_some() && event.get("seq").is_some());
    }

    let mut scoped = Client::connect(&fixture.mcp_socket());
    scoped.authenticate(&limited, "scoped");
    let unlisted = scoped.call("events.replay", json!({"session_id": session_id}));
    assert_eq!(
        error_code(&unlisted),
        -32003,
        "a limited token read a session in a folder that is not a project: {unlisted}"
    );
    fixture.list_the_project();
    let scoped_replay = scoped.call("events.replay", json!({"session_id": session_id}));
    let scoped_events = result(&scoped_replay)["events"].as_array().unwrap().clone();
    assert!(
        scoped_events
            .iter()
            .all(|e| e["payload"]["tool"].as_str() != Some("Read")),
        "a client scoped to Glob must not see a Read: {scoped_events:?}"
    );

    let outside = scoped.call(
        "tool.call",
        json!({"session_id": session_id, "tool": "Read", "arguments": {"path": "hello.txt"}}),
    );
    assert_eq!(error_code(&outside), -32003);
    assert!(
        outside["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Glob"),
        "the refusal should say what the token does grant: {outside}"
    );

    let _ = driver.call("session.stop", json!({"session_id": session_id}));
    fixture.stop_daemon(daemon);
}

#[test]
fn a_subscriber_receives_events_as_they_happen() {
    let fixture = Fixture::new("subscribe");
    let daemon = fixture.start_daemon();
    let token = fixture.token(&[]);

    let mut driver = Client::connect(&fixture.mcp_socket());
    driver.authenticate(&token, "driver");
    let session_id = result(&driver.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .unwrap()
        .to_string();

    let watcher_token = fixture.token(&[]);
    let mut watcher = Client::connect(&fixture.mcp_socket());
    assert!(watcher.authenticate(&watcher_token, "watcher").get("result").is_some());
    let subscribed = watcher.call("events.subscribe", json!({"session_id": session_id}));
    assert_eq!(result(&subscribed)["subscribed"], json!(true));

    let _ = driver.call(
        "tool.call",
        json!({
            "session_id": session_id,
            "tool": "Read",
            "arguments": {"path": "hello.txt"},
        }),
    );
    let pushed = watcher.wait_for_notification("events.event", std::time::Duration::from_secs(30));
    assert_eq!(pushed["params"]["session_id"], json!(session_id));
    assert!(pushed["params"]["event"]["type"].is_string());

    let _ = driver.call("session.stop", json!({"session_id": session_id}));
    fixture.stop_daemon(daemon);
}

#[test]
fn a_revoked_token_stops_working_and_disconnects_the_client_holding_it() {
    let fixture = Fixture::new("revoke");
    let daemon = fixture.start_daemon();
    let secret = fixture.token(&[]);

    let mut client = Client::connect(&fixture.mcp_socket());
    assert_eq!(
        result(&client.authenticate(&secret, "doomed"))["trust"],
        json!("operator")
    );

    let (listed, _, ok) = fixture.cli(&["mcp", "server", "token", "list"]);
    assert!(ok);
    let id = listed
        .lines()
        .find(|l| l.starts_with("tok_"))
        .and_then(|l| l.split_whitespace().next())
        .expect("no token id listed")
        .to_string();
    assert!(
        !listed.contains(&secret),
        "`token list` must never print the secret"
    );

    let (_, stderr, ok) = fixture.cli_at_terminal(&["mcp", "server", "token", "revoke", &id]);
    assert!(ok, "revoke failed: {stderr}");

    let notice =
        client.wait_for_notification("server.disconnect", std::time::Duration::from_secs(30));
    assert!(
        notice["params"]["reason"]
            .as_str()
            .unwrap()
            .contains("revoked")
    );

    let before = std::fs::read_dir(fixture.home().join("sessions")).map(|dir| dir.count()).unwrap_or(0);
    let after = client.send("session.start", json!({"project_path": fixture.project().display().to_string()}));
    let answered = client.answer_or_closed(after);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let started = std::fs::read_dir(fixture.home().join("sessions")).map(|dir| dir.count()).unwrap_or(0);
    assert!(answered.is_none(), "a connection whose token was revoked had one more request answered: {answered:?}");
    assert_eq!(started, before, "a connection whose token was revoked started a session with the trust it no longer has");

    let mut retry = Client::connect(&fixture.mcp_socket());
    assert_eq!(error_code(&retry.authenticate(&secret, "retry")), -32002);

    fixture.stop_daemon(daemon);
}

#[test]
fn stopping_the_server_ends_the_connections_it_had_admitted() {
    let fixture = Fixture::new("stopped");
    let daemon = fixture.start_daemon();
    let secret = fixture.token(&[]);
    let mut client = Client::connect(&fixture.mcp_socket());
    assert_eq!(result(&client.authenticate(&secret, "lingering"))["trust"], json!("operator"));
    let (_, stderr, ok) = fixture.cli(&["mcp", "server", "stop"]);
    assert!(ok, "stop failed: {stderr}");
    let notice = client.wait_for_notification("server.disconnect", std::time::Duration::from_secs(30));
    assert!(notice["params"]["reason"].as_str().unwrap_or("").contains("stopped"), "{notice}");
    let before = std::fs::read_dir(fixture.home().join("sessions")).map(|dir| dir.count()).unwrap_or(0);
    let after = client.send("session.start", json!({"project_path": fixture.project().display().to_string()}));
    let answered = client.answer_or_closed(after);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let started = std::fs::read_dir(fixture.home().join("sessions")).map(|dir| dir.count()).unwrap_or(0);
    fixture.stop_daemon(daemon);
    assert!(answered.is_none(), "a connection kept working after the server was stopped: {answered:?}");
    assert_eq!(started, before, "a connection the stopped server had admitted started a session");
}

#[test]
fn a_stop_says_the_next_daemon_start_brings_an_enabled_server_back() {
    let fixture = Fixture::new("stop-lasts");
    let daemon = fixture.start_daemon();
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "server", "stop"]);
    fixture.stop_daemon(daemon);
    assert!(ok, "the control failed: stop failed: {stderr}");
    assert!(
        stdout.contains("until the daemon next starts") && stdout.contains("mcp_server.enabled false"),
        "a stop of a server `mcp_server.enabled` starts again at the next daemon start did not say how long it lasts or how to keep it off: {stdout}"
    );
}

#[test]
fn a_file_at_the_socket_path_is_not_deleted_to_make_room_for_the_socket() {
    let fixture = Fixture::new("socket-path-file");
    std::fs::write(fixture.mcp_socket(), "notes the operator keeps here").unwrap();
    let daemon = fixture.start_daemon_waiting_for_control();
    let (status, _, _) = fixture.cli(&["mcp", "server", "status"]);
    let kept = std::fs::read_to_string(fixture.mcp_socket()).expect("the file at the socket path is still there");
    fixture.stop_daemon(daemon);
    assert_eq!(kept, "notes the operator keeps here", "the MCP server deleted a file to bind its socket where it lay");
    assert!(!status.contains("running") || status.contains("not running"), "the server reports running on a path it could not bind: {status}");
}

#[test]
fn the_cli_reports_the_server_and_its_clients() {
    let fixture = Fixture::new("status");
    let daemon = fixture.start_daemon();
    let token = fixture.token(&["--trust", "monitor"]);

    let (status, _, ok) = fixture.cli(&["mcp", "server", "status"]);
    assert!(ok);
    assert!(status.contains("running"), "{status}");
    assert!(status.contains("mcp.sock"), "{status}");

    let mut client = Client::connect(&fixture.mcp_socket());
    client.authenticate(&token, "dashboard");

    let (clients, _, ok) = fixture.cli(&["mcp", "server", "clients"]);
    assert!(ok);
    assert!(clients.contains("dashboard"), "{clients}");
    assert!(clients.contains("monitor"), "{clients}");

    fixture.stop_daemon(daemon);
}

#[test]
fn a_method_that_does_not_exist_is_refused_rather_than_ignored() {
    let fixture = Fixture::new("unknown");
    let daemon = fixture.start_daemon();
    let token = fixture.token(&[]);

    let mut client = Client::connect(&fixture.mcp_socket());
    client.authenticate(&token, "prober");

    assert_eq!(
        error_code(&client.call("session.destroy", json!({"session_id": "s_0000"}))),
        -32601
    );
    assert_eq!(
        error_code(&client.call(
            "memory.write",
            json!({"project_path": "/tmp", "topic": "x", "content": "y"})
        )),
        -32601
    );
    writeln!(client.write, "{{ not json").unwrap();
    client.write.flush().unwrap();
    assert_eq!(error_code(&client.next_frame()), -32700);
    assert!(client.call("ping", json!({})).get("result").is_some());

    fixture.stop_daemon(daemon);
}

#[test]
fn the_stdio_transport_reaches_the_same_server() {
    let fixture = Fixture::new("stdio");
    let daemon = fixture.start_daemon();
    let token = fixture.token(&[]);

    let mut child = Owned::adopt(
        Command::new(BIN)
            .args(["mcp", "serve"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("`resolute mcp serve` did not start"),
    );

    let mut stdin = child.take_stdin().expect("the server has no stdin pipe");
    let mut stdout = BufReader::new(child.take_stdout().expect("the server has no stdout pipe"));

    let mut send = |value: Value| {
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap_or_else(|e| panic!("not JSON: {line:?} ({e})"))
    };

    let hello = send(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"token": token, "clientInfo": {"name": "spawned"}}
    }));
    assert_eq!(result(&hello)["serverInfo"]["name"], json!("resolute"));

    let listed = send(json!({"jsonrpc": "2.0", "id": 2, "method": "session.list"}));
    assert!(result(&listed)["sessions"].is_array());

    let called = send(json!({
        "jsonrpc": resolute::mcp::rpc::VERSION, "id": 3, "method": "tools/call",
        "params": {"name": "session.list", "arguments": {}}
    }));
    let content = result(&called)["content"].as_array().expect(
        "an MCP client needs content blocks to read the tool result returned by the real binary",
    );
    assert_eq!(content[0]["type"], "text");
    let decoded: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, *result(&listed));
    assert_eq!(result(&called)["isError"], false);

    let started = send(json!({
        "jsonrpc": resolute::mcp::rpc::VERSION, "id": 4, "method": "session.start",
        "params": {"project_path": fixture.project().display().to_string()}
    }));
    let session_id = result(&started)["session_id"].clone();
    let failed = send(json!({
        "jsonrpc": resolute::mcp::rpc::VERSION, "id": 5, "method": "tools/call",
        "params": {"name": "tool.call", "arguments": {
            "session_id": session_id, "tool": "Read", "arguments": {"path": "missing.txt"}
        }}
    }));
    assert_eq!(result(&failed)["isError"], true, "a failed tool is marked for the MCP client: {failed}");
    let decoded: Value = serde_json::from_str(result(&failed)["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(decoded["success"], false);
    let refused = send(json!({
        "jsonrpc": resolute::mcp::rpc::VERSION, "id": 6, "method": "tools/call",
        "params": {"name": "absent.tool", "arguments": {}}
    }));
    assert_eq!(error_code(&refused), resolute::mcp::rpc::code::INVALID_PARAMS);
    let stopped = send(json!({
        "jsonrpc": resolute::mcp::rpc::VERSION, "id": 7, "method": "session.stop",
        "params": {"session_id": session_id}
    }));
    assert_eq!(result(&stopped)["stopped"], true);

    drop(stdin);
    let _ = child.wait();
    fixture.stop_daemon(daemon);
}

#[test]
fn a_history_the_server_cannot_read_whole_is_named_on_the_wire() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("board-unread");
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.toml"),
        "[project]\nname = \"ledger\"\nsummary = \"A ledger\"\n\n\
         [[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\n\
         type = \"number\"\nsummary = \"the lines\"\n",
    )
    .unwrap();
    let history = dir.join("metrics.jsonl");
    std::fs::write(&history, "{\"metric\": \"ledger_lines\"\n").unwrap();

    let _daemon = fixture.start_daemon();
    let token = fixture.token(&[]);
    let mut client = Client::connect(&fixture.mcp_socket());
    client.authenticate(&token, "integration-test");

    let path = json!({"project_path": fixture.project().display().to_string()});
    let board = client.call("scoreboard.get", path.clone());
    assert_eq!(
        result(&board)["unread_history_lines"],
        json!(1),
        "a client is told nothing about the line the board could not read: {}",
        result(&board)
    );
    assert!(
        result(&board).get("history_unreadable").is_none(),
        "a file that reads is reported as unreadable: {}",
        result(&board)
    );

    if unsafe { libc::geteuid() } != 0 {
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o000)).unwrap();
        let blind = client.call("scoreboard.get", path);
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            result(&blind)["history_unreadable"]
                .as_str()
                .is_some_and(|s| s.contains("metrics.jsonl")),
            "a history the server could not open at all is reported as zero unread \
             lines and nothing else: {}",
            result(&blind)
        );
    }
}

#[test]
fn a_cache_holding_a_byte_that_is_not_text_still_answers_over_the_wire() {
    let fixture = Fixture::new("board-bytes");
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.toml"),
        "[project]\nname = \"ledger\"\nsummary = \"A ledger\"\n\n\
         [[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\n\
         type = \"number\"\nsummary = \"the lines\"\n",
    )
    .unwrap();

    let sound = json!({
        "metric": "ledger_lines",
        "value": 4211,
        "reporter": "bookkeeper",
        "project": "ledger",
        "session": "s_bytes",
        "seq": 1,
        "ts": resolute::events::clock::iso8601(0),
        "task_id": null,
    });
    let mut raw = format!("{sound}\n").into_bytes();
    raw.push(0xff);
    raw.push(b'\n');
    assert!(
        std::str::from_utf8(&raw).is_err(),
        "the plant is valid text, so nothing about a byte-wise read is measured"
    );
    std::fs::write(dir.join("metrics.jsonl"), &raw).unwrap();

    let _daemon = fixture.start_daemon();
    let token = fixture.token(&[]);
    let mut client = Client::connect(&fixture.mcp_socket());
    client.authenticate(&token, "integration-test");

    let path = json!({"project_path": fixture.project().display().to_string()});
    let board = client.call("scoreboard.get", path);
    let answer = result(&board);
    assert_eq!(
        answer["unread_history_lines"],
        json!(1),
        "the byte that is not text was not counted as a line that does not read: {answer}"
    );
    assert!(
        answer.get("history_unreadable").is_none(),
        "a cache the server recovered lines from was reported as unopenable: {answer}"
    );
    assert!(
        answer.to_string().contains("4211"),
        "one byte that is not text made the wire answer from nothing while \
         `resolute scoreboard` recovers the same line, so a program and an operator \
         are told different things about one project: {answer}"
    );
}

#[test]
fn a_token_change_the_running_daemon_did_not_take_up_is_said_and_fails() {
    let fixture = Fixture::new("reload-failed");
    let (stdout, stderr, ok) = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(
        ok && !stderr.contains("did not reload"),
        "with no daemon running a token change has nothing to reload, and failed:\n{stdout}\n{stderr}"
    );

    let listener = std::os::unix::net::UnixListener::bind(fixture.socket()).expect("a socket the daemon answers on");
    let answering = std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            drop(stream);
        }
    });
    let started = Instant::now();
    let (stdout, stderr, ok) = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    answering.join().expect("the socket's thread");
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "the reload waited out its timeout instead of reading the closed connection"
    );
    assert!(
        !ok && stderr.contains("did not reload its tokens"),
        "a running daemon that never took up the token change was reported as done:\n{stdout}\n{stderr}"
    );
    assert!(
        stdout.lines().any(|line| line.trim().len() == 64),
        "the token that was generated was not shown, so the operator cannot use it:\n{stdout}"
    );
}

#[test]
fn a_connection_that_trickles_and_never_authenticates_loses_its_place_when_its_window_ends() {
    use std::io::{Read, Write};
    let fixture = Fixture::new("trickle");
    let daemon = fixture.start_daemon();
    let mut stream = mcp_client::wait_for_socket(&fixture.mcp_socket(), Duration::from_secs(20));
    stream.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
    let started = std::time::Instant::now();
    let mut closed_after = None;
    while started.elapsed() < std::time::Duration::from_secs(135) {
        if stream.write_all(b" ").is_err() {
            closed_after = Some(started.elapsed());
            break;
        }
        let mut byte = [0u8; 256];
        match stream.read(&mut byte) {
            Ok(0) => {
                closed_after = Some(started.elapsed());
                break;
            }
            _ => std::thread::sleep(std::time::Duration::from_secs(2)),
        }
    }
    fixture.stop_daemon(daemon);
    let closed_after = closed_after.expect("a connection that sent a byte every two seconds and never authenticated kept its place past its 120-second window");
    assert!(closed_after >= std::time::Duration::from_secs(115), "the control failed: the connection was closed before its window ended ({closed_after:?})");
}
