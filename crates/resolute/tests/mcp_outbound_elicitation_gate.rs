#[path = "common/terminal.rs"]
mod operator_terminal;

mod common;

#[path = "common/mcp.rs"]
mod mcp_client;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const QUESTION: &str = "Which branch should I deploy?";
const ANSWER: &str = "release-4";

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str, extra: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-elicit-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            format!(
                "[daemon]\nshutdown_grace_secs = 1\n\n\
                 [[grants]]\ntool = \"AskUser\"\nscope = \"neutral:**\"\n\n\
                 [mcp_server]\nenabled = true\n{extra}"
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
                .stderr(Stdio::from(
                    std::fs::File::create(self.root.join("daemon.err")).unwrap(),
                ))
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

    fn events(&self, session_id: &str) -> Vec<Value> {
        let path = self
            .home()
            .join("sessions")
            .join(session_id)
            .join("events.jsonl");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("no event log at {}: {e}", path.display()));
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        process_guard::stop_daemon(&self.home());
        if std::env::var_os("RESOLUTE_KEEP_FIXTURE").is_none() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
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

struct Answering {
    wire: mcp_client::Client,
    asked: Vec<Value>,
}

impl Answering {
    fn connect(path: &std::path::Path) -> Answering {
        Answering {
            wire: mcp_client::Client::connect(path),
            asked: Vec::new(),
        }
    }

    fn call_answering(&mut self, method: &str, params: Value, answer: Option<&str>) -> Value {
        let id = self.wire.send(method, params);
        loop {
            let frame = self.wire.next_frame();
            if frame.get("id").and_then(Value::as_u64) == Some(id)
                && (frame.get("result").is_some() || frame.get("error").is_some())
            {
                return frame;
            }
            if frame.get("method").and_then(Value::as_str) == Some("elicitation/create") {
                let question_id = frame["id"].as_u64().expect("a request carries an id");
                self.asked.push(frame.clone());
                let reply = match answer {
                    Some(text) => json!({"action": "accept", "content": {"answer": text}}),
                    None => json!({"action": "decline"}),
                };
                self.wire.send_frame(&json!({
                    "jsonrpc": resolute::mcp::rpc::VERSION,
                    "id": question_id,
                    "result": reply,
                }));
            }
        }
    }

    fn authenticate(&mut self, token: &str, name: &str) {
        let frame = self.call_answering(
            "initialize",
            json!({"token": token, "clientInfo": {"name": name}}),
            None,
        );
        assert!(
            frame.get("result").is_some(),
            "the client could not authenticate: {frame}"
        );
    }
}

fn result(frame: &Value) -> &Value {
    frame
        .get("result")
        .unwrap_or_else(|| panic!("expected a result, got {frame}"))
}

fn events_of<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events.iter().filter(|e| e["type"] == kind).collect()
}

fn drive(fixture: &Fixture, answer: Option<&str>) -> (Value, Vec<Value>, Vec<Value>) {
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut answerer = Answering::connect(&fixture.mcp_socket());
    answerer.authenticate(&token, "watcher");
    answerer
        .wire
        .write
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let answering = answer.map(str::to_string);
    let listening = std::thread::spawn(move || {
        let frame = answerer.wire.next_frame();
        assert_eq!(frame["method"], "elicitation/create", "{frame}");
        let id = frame["id"].as_u64().expect("a request carries an id");
        let reply = match &answering {
            Some(text) => json!({"action": "accept", "content": {"answer": text}}),
            None => json!({"action": "decline"}),
        };
        answerer.wire.send_frame(&json!({
            "jsonrpc": resolute::mcp::rpc::VERSION,
            "id": id,
            "result": reply,
        }));
        frame
    });

    let client_token = fixture.token();
    let mut client = Answering::connect(&fixture.mcp_socket());
    client.authenticate(&client_token, "dashboard");

    let started = client.call_answering(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
        None,
    );
    let session_id = result(&started)["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let called = client.call_answering(
        "tools/call",
        json!({
            "name": "tool.call",
            "arguments": {
                "session_id": session_id,
                "tool": "AskUser",
                "arguments": {"question": QUESTION},
            }
        }),
        None,
    );
    let payload = result(&called).clone();
    let asked = match listening.join() {
        Ok(frame) => vec![frame],
        Err(_) => Vec::new(),
    };
    drop(client);
    fixture.stop_daemon(daemon);
    let events = fixture.events(&session_id);
    (payload, asked, events)
}

#[test]
fn gate_an_unattended_ask_user_is_routed_to_a_connected_operator_client() {
    let fixture = Fixture::new("routed", "");
    let (payload, asked, events) = drive(&fixture, Some(ANSWER));

    assert_eq!(asked.len(), 1, "the client was not asked: {asked:#?}");
    let session = asked[0]["params"]["_meta"]["session_id"].as_str().unwrap_or_default().to_string();
    assert!(!session.is_empty(), "the question does not say which session asks: {:#?}", asked[0]);
    assert_eq!(
        asked[0]["params"]["message"],
        format!("Session `{session}` asks: {QUESTION}"),
        "the question that arrived is not the one the agent asked: {:#?}",
        asked[0]
    );

    assert_eq!(
        payload["success"],
        json!(true),
        "AskUser failed in a session with a client that answered it: {payload:#?}"
    );
    assert_eq!(
        payload["result"]["response"],
        json!(ANSWER),
        "the client's answer did not reach the agent: {payload:#?}"
    );

    let logged = events_of(&events, "mcp_elicitation");
    assert_eq!(
        logged.len(),
        1,
        "the outbound elicitation was not logged: {logged:#?}"
    );
    assert_eq!(logged[0]["payload"]["direction"], "outbound");
    assert_eq!(logged[0]["payload"]["outcome"], "answered");
    assert_eq!(logged[0]["payload"]["message"], QUESTION);
    assert!(logged[0]["payload"]["duration_ms"].is_number());

    let elicitations: String = logged.iter().map(|e| e.to_string()).collect();
    assert!(
        !elicitations.contains(ANSWER),
        "the answer was written into the event payload: {elicitations}"
    );
    let whole_log = serde_json::to_string(&events).unwrap_or_default();
    assert!(
        whole_log.contains(ANSWER),
        "nothing in the log carries the answer, so the check above proves nothing"
    );
}

#[test]
fn control_a_config_that_admits_no_mcp_client_parks_until_a_terminal_answers() {
    let fixture = Fixture::new("nobody", "elicitation_trust_levels = []\n");
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Answering::connect(&fixture.mcp_socket());
    client.authenticate(&token, "dashboard");
    let started = client.call_answering("session.start", json!({"project_path":fixture.project().display().to_string()}), None);
    let session = result(&started)["session_id"].as_str().unwrap().to_string();
    let called_session = session.clone();
    let pending = std::thread::spawn(move || {
        let called = client.call_answering("tools/call", json!({"name":"tool.call","arguments":{"session_id":called_session,"tool":"AskUser","arguments":{"question":QUESTION}}}), None);
        (result(&called).clone(), client.asked)
    });
    wait_until(|| {
        let control = resolute::cli::client::Client::connect(&fixture.socket()).unwrap();
        control.request(&resolute::daemon::protocol::ClientMessage::Status {session_id:session.clone()}, |frame| match frame {
            resolute::daemon::protocol::ServerMessage::Reply {data} => Some(Ok(data.clone())), _ => None,
        }).unwrap()["asking"] == true
    }, "the parked question");
    assert!(!pending.is_finished(), "the question continued without an answer");
    let control = resolute::cli::client::Client::connect(&fixture.socket()).unwrap();
    let held = control.request(&resolute::daemon::protocol::ClientMessage::Status {session_id:session.clone()}, |frame| match frame {
        resolute::daemon::protocol::ServerMessage::Reply {data} => Some(Ok(data.clone())), _ => None,
    }).unwrap();
    assert_eq!(held["state"], "waiting_user_input");
    let mut answer = Owned::adopt(Command::new(BIN).args(common::answering_on_stdin(&["attach", &session])).current_dir(fixture.project()).env("RESOLUTE_HOME",fixture.home()).env("NO_COLOR","1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    use std::io::Write;
    answer.take_stdin().unwrap().write_all(format!("{ANSWER}\n").as_bytes()).unwrap();
    let output = answer.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let (payload, asked) = pending.join().unwrap();
    assert!(asked.is_empty(), "a client was asked despite its trust exclusion: {asked:#?}");
    assert_eq!(payload["success"], true);
    assert_eq!(payload["result"]["response"], ANSWER);
    let events = fixture.events(&session);
    let logged = events_of(&events, "mcp_elicitation");
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0]["payload"]["direction"], "outbound");
    assert_eq!(logged[0]["payload"]["outcome"], "no_recipient");
    fixture.stop_daemon(daemon);
}

#[test]
fn probe_an_external_read_returns_through_this_fixture() {
    let fixture = Fixture::new("probe", "");
    std::fs::write(fixture.project().join("hello.txt"), "the file says hello\n").unwrap();
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Answering::connect(&fixture.mcp_socket());
    client.authenticate(&token, "dashboard");
    let started = client.call_answering(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
        None,
    );
    let session_id = result(&started)["session_id"].as_str().unwrap().to_string();
    let called = client.call_answering(
        "tools/call",
        json!({
            "name": "tool.call",
            "arguments": {
                "session_id": session_id,
                "tool": "Read",
                "arguments": {"path": "hello.txt"},
            }
        }),
        None,
    );
    let payload = result(&called).clone();
    drop(client);
    fixture.stop_daemon(daemon);
    assert_eq!(payload["success"], json!(true), "{payload:#?}");
}
