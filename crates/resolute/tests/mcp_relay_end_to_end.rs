#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const TARGET: &str = r#"import sys, json, time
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
        r["capabilities"]["resources"] = {}
    elif method == "resources/list":
        r = {"resources": [{"uri": "note://bravo/one"}]}
    elif method == "resources/read":
        r = {"contents": [{"uri": msg["params"]["uri"], "text": "bravo resource body"}]}
    elif method == "tools/list":
        r = {"tools": [{"name": "search", "description": "Search",
                        "annotations": {"readOnlyHint": True},
                        "inputSchema": {"type": "object",
                                        "properties": {"q": {"type": "string"}}}},
                       {"name": "slow", "description": "Answers late",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        name = msg["params"]["name"]
        args = msg["params"].get("arguments", {})
        if name == "slow":
            time.sleep(4)
            r = {"content": [{"type": "text", "text": "late from bravo"}]}
        else:
            r = {"content": [{"type": "text", "text": "bravo found: " + str(args.get("q"))}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

const SOURCE: &str = r#"import sys, json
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
        r = {"tools": [{"name": "noop", "description": "Does nothing",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text": "alpha ok"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str, allowed: &str, leg_timeout_sec: u64) -> Fixture {
        Fixture::with_target_trust(tag, allowed, leg_timeout_sec, "trusted")
    }

    fn with_target_trust(tag: &str, allowed: &str, leg_timeout_sec: u64, trust: &str) -> Fixture {
        Fixture::with_rule(tag, allowed, leg_timeout_sec, trust, "")
    }

    fn with_rule(tag: &str, allowed: &str, leg_timeout_sec: u64, trust: &str, extra: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-relay-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();

        let source = root.join("home/alpha.py");
        let target = root.join("home/bravo.py");
        std::fs::write(&source, SOURCE).unwrap();
        std::fs::write(&target, TARGET).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            format!(
                "[daemon]\nshutdown_grace_secs = 1\n\n\
                 [mcp_server]\nenabled = true\n\n\
                 [mcp.servers.alpha]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
                 trust_level = \"trusted\"\n\n\
                 [mcp.servers.bravo]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
                 trust_level = \"{trust}\"\n\n\
                 [[mcp_relay]]\nid = \"alpha-to-bravo\"\nsource = \"alpha\"\n\
                 target = \"bravo\"\nallowed_tools = [{allowed}]\nenabled = true\n\
                 leg_timeout_sec = {leg_timeout_sec}\n{extra}",
                source.display(),
                target.display(),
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

    fn cli(&self, args: &[&str]) -> (String, bool) {
        self.cli_with_stdin(args, std::process::Stdio::null())
    }

    fn cli_at_terminal(&self, args: &[&str]) -> (String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.cli_with_stdin(args, std::process::Stdio::from(follower))
    }

    fn cli_with_stdin(&self, args: &[&str], stdin: std::process::Stdio) -> (String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin)
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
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
        drop(mcp_client::wait_for_socket(&self.socket(), Duration::from_secs(20)));
        drop(mcp_client::wait_for_socket(&self.mcp_socket(), Duration::from_secs(20)));
        daemon
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn token(&self) -> String {
        let (out, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate", "--relay-source", "alpha"]);
        assert!(ok, "token generate failed: {out}");
        out.lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {out:?}"))
            .to_string()
    }

    fn events_once(&self, session: &str, event_type: &str, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let logged = self.events(session);
            if of_type(&logged, event_type).len() >= count {
                return logged;
            }
            assert!(
                Instant::now() < deadline,
                "waited 15s for {count} `{event_type}` event(s) in {session}: {logged:#?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn events(&self, session: &str) -> Vec<Value> {
        std::fs::read_to_string(
            self.home()
                .join("sessions")
                .join(session)
                .join("events.jsonl"),
        )
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}


struct ServerA {
    write: UnixStream,
    read: BufReader<UnixStream>,
    next_id: u64,
}

impl ServerA {
    fn connect(path: &std::path::Path, token: &str) -> ServerA {
        let stream = mcp_client::wait_for_socket(path, Duration::from_secs(20));
        stream
            .set_read_timeout(Some(Duration::from_secs(120)))
            .unwrap();
        let mut client = ServerA {
            read: BufReader::new(stream.try_clone().unwrap()),
            write: stream,
            next_id: 1,
        };
        client.call(
            "initialize",
            json!({"token": token, "clientInfo": {"name": "alpha"}}),
        );
        client
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.write, "{request}").expect("cannot write to the MCP socket");
        self.write.flush().unwrap();
        loop {
            let mut line = String::new();
            let read = self.read.read_line(&mut line).expect("the socket failed");
            assert!(read > 0, "the MCP server closed the connection");
            let frame: Value =
                serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON: {line:?} ({e})"));
            if frame.get("id").and_then(Value::as_u64) == Some(id) {
                return frame;
            }
        }
    }

    fn start_session(&mut self, project: &std::path::Path) -> String {
        self.call(
            "session.start",
            json!({"project_path": project.display().to_string()}),
        )["result"]["session_id"]
            .as_str()
            .expect("no session id")
            .to_string()
    }

    fn relay(&mut self, session: &str, tool: &str, args: Value) -> Value {
        self.call(
            "tool.call",
            json!({"session_id": session, "tool": tool, "arguments": args}),
        )
    }
}

fn of_type<'e>(events: &'e [Value], event_type: &str) -> Vec<&'e Value> {
    events
        .iter()
        .filter(|e| e["type"] == json!(event_type))
        .collect()
}

#[test]
fn the_control_a_relay_completes_inside_its_timeout_and_delivers_its_result() {
    let fixture = Fixture::new("control", "\"search\"", 30);
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());

    let answered = alpha.relay(&session, "mcp__bravo__search", json!({"q": "widgets"}));
    let payload = &answered["result"];
    assert_eq!(
        payload["success"],
        json!(true),
        "the relay did not complete: {answered}"
    );
    assert!(
        payload["result"]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("bravo found: widgets"),
        "B's result was not delivered to A: {payload}"
    );

    let logged = fixture.events_once(&session, "mcp_relay", 1);
    let relays = of_type(&logged, "mcp_relay");
    assert_eq!(relays.len(), 1, "the hop was not logged: {logged:#?}");
    let relay = relays[0];
    assert_eq!(relay["payload"]["source_server"], json!("alpha"));
    assert_eq!(relay["payload"]["target_server"], json!("bravo"));
    assert_eq!(relay["payload"]["tool"], json!("search"));
    assert_eq!(relay["payload"]["depth"], json!(1));
    assert!(
        relay["payload"].get("error").is_none(),
        "a relay that succeeded recorded an error: {relay}"
    );
    assert_eq!(
        relay["payload"]["arguments"],
        json!({"q": "widgets"}),
        "the relay record does not say what the call was asked: {relay}"
    );
    assert!(
        relay["payload"]["result"].to_string().contains("bravo found: widgets"),
        "the relay record does not carry what came back: {relay}"
    );
    assert!(
        of_type(&logged, "mcp_relay_canceled").is_empty(),
        "a relay that completed was logged as canceled: {logged:#?}"
    );

    let (text, ok) = fixture.cli(&["log", &session, "--relay"]);
    assert!(ok, "{text}");
    assert!(text.contains("mcp_relay"), "{text}");
    assert!(
        !text.contains("session_start"),
        "--relay showed events that are not relay events: {text}"
    );

    fixture.stop_daemon(daemon);
}

#[test]
fn a_tool_the_rule_does_not_name_is_refused_with_relay_denied() {
    let fixture = Fixture::new("refused", "\"search\"", 30);
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());

    let answered = alpha.relay(&session, "mcp__bravo__slow", json!({}));
    let text = answered.to_string();
    assert!(
        text.contains("relay denied"),
        "an unruled tool was relayed anyway: {answered}"
    );
    assert!(
        text.contains("does not name tool slow"),
        "an enabled rule that does not permit the tool is refused as though no rule \
         existed: {answered}"
    );
    assert!(
        text.contains("It permits `search`"),
        "the refusal does not name the tool the rule does permit: {answered}"
    );
    assert!(
        !text.contains("no relay rule"),
        "two different reasons are reported with the same sentence: {answered}"
    );

    let logged = fixture.events(&session);
    assert!(
        of_type(&logged, "mcp_relay").is_empty(),
        "a refused relay logged a hop: {logged:#?}"
    );
    fixture.stop_daemon(daemon);
}

#[test]
fn a_relay_into_a_read_only_server_runs_a_tool_that_declares_it_reads_and_refuses_one_that_does_not() {
    let fixture = Fixture::with_target_trust("readonly", "\"search\", \"slow\"", 30, "read-only");
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());

    let reads = alpha.relay(&session, "mcp__bravo__search", json!({"q": "widgets"}));
    assert_eq!(
        reads["result"]["success"],
        json!(true),
        "a tool that declares readOnlyHint was refused on a relay into a read-only \
         server, though a direct call to it runs: {reads}"
    );
    let unmarked = alpha.relay(&session, "mcp__bravo__slow", json!({}));
    let text = unmarked.to_string();
    assert!(
        text.contains("relay denied") && text.contains("does not declare readOnlyHint"),
        "a tool that declares nothing was relayed into a read-only server: {unmarked}"
    );
    fixture.stop_daemon(daemon);
}

#[test]
fn a_rules_own_result_size_limit_is_the_one_a_relayed_result_is_held_to() {
    let fixture = Fixture::with_rule("limited", "\"search\"", 30, "trusted", "result_size_limit = 16\n");
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());
    let answered = alpha.relay(&session, "mcp__bravo__search", json!({"q": "widgets and more widgets"}));
    assert_eq!(
        answered["result"]["result_stubbed"],
        json!(true),
        "a result over the rule's own 16-byte limit reached the caller whole: {answered}"
    );
    fixture.stop_daemon(daemon);
}

#[test]
fn a_resource_is_read_from_another_server_through_a_rule_that_names_it() {
    let fixture = Fixture::new("resource", "\"resources/read\"", 30);
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());
    let read = alpha.call(
        "tool.read_resource",
        json!({"session_id": session, "server": "bravo", "uri": "note://bravo/one"}),
    );
    assert_eq!(read["result"]["success"], json!(true), "the resource was not relayed: {read}");
    assert!(
        read["result"]["result"].to_string().contains("bravo resource body"),
        "B's resource did not reach A: {read}"
    );
    let logged = fixture.events_once(&session, "mcp_relay", 1);
    let relay = of_type(&logged, "mcp_relay")[0];
    assert_eq!(relay["payload"]["tool"], json!("resources/read"), "{relay}");
    assert_eq!(relay["payload"]["arguments"]["uri"], json!("note://bravo/one"), "{relay}");
    let returned = read["result"]["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(!relay["payload"].to_string().contains(returned), "resource body was copied into the relay ledger");
    assert!(relay["payload"]["result"]["sha256"].as_str().is_some());
    fixture.stop_daemon(daemon);

    let fixture = Fixture::new("resource-refused", "\"search\"", 30);
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());
    let refused = alpha.call(
        "tool.read_resource",
        json!({"session_id": session, "server": "bravo", "uri": "note://bravo/one"}),
    );
    assert!(
        refused.to_string().contains("relay denied"),
        "a resource was relayed through a rule that does not name resources/read: {refused}"
    );
    let returned = read["result"]["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(!relay["payload"].to_string().contains(returned), "resource body was copied into the relay ledger");
    assert!(relay["payload"]["result"]["sha256"].as_str().is_some());
    fixture.stop_daemon(daemon);
}

#[test]
fn a_leg_that_outruns_its_timeout_is_canceled_and_a_is_told() {
    let fixture = Fixture::new("timeout", "\"*\"", 1);
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut alpha = ServerA::connect(&fixture.mcp_socket(), &token);
    let session = alpha.start_session(&fixture.project());

    let started = Instant::now();
    let answered = alpha.relay(&session, "mcp__bravo__slow", json!({}));
    let elapsed = started.elapsed();
    let text = answered.to_string();
    assert!(
        text.contains("did not answer before the time its caller had left ran out"),
        "A was not told the leg ran out of the time the relay gave it: {answered}"
    );
    assert!(
        !text.contains("late from bravo"),
        "B's late result was delivered to A: {answered}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "the call took {elapsed:?}, so the leg timeout is not what ended it"
    );

    let logged = fixture.events_once(&session, "mcp_relay", 1);
    let cancels = of_type(&logged, "mcp_relay_canceled");
    assert_eq!(
        cancels.len(),
        1,
        "the cancellation was not logged: {logged:#?}"
    );
    let cancel = cancels[0];
    assert_eq!(cancel["payload"]["source_server"], json!("alpha"));
    assert_eq!(cancel["payload"]["target_server"], json!("bravo"));
    assert_eq!(cancel["payload"]["tool"], json!("slow"));
    assert_eq!(cancel["payload"]["reason"], json!("timeout"));

    let relays = of_type(&logged, "mcp_relay");
    assert_eq!(relays.len(), 1, "{logged:#?}");
    assert!(
        relays[0]["payload"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("did not answer before the time its caller had left ran out"),
        "the hop does not record why it ended: {}",
        relays[0]
    );

    let (text, ok) = fixture.cli(&["log", &session, "--relay"]);
    assert!(ok, "{text}");
    assert!(text.contains("mcp_relay_canceled"), "{text}");

    fixture.stop_daemon(daemon);
}

#[test]
fn an_ask_each_source_cannot_inherit_a_trusted_targets_unprompted_execution() {
    let fixture = Fixture::new("source-ask-each", "\"search\"", 30);
    let config=fixture.home().join("config.toml");
    let source=std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config,source.replacen("trust_level = \"trusted\"", "trust_level = \"ask-each\"",1)).unwrap();
    let daemon=fixture.start_daemon();
    let token=fixture.token();
    let mut client=ServerA::connect(&fixture.mcp_socket(),&token);
    let session=client.start_session(&fixture.project());
    let answer=std::thread::scope(|scope| {
        let id=&session;
        let pending=scope.spawn(move ||client.relay(id,"mcp__bravo__search",json!({"q":"permission required"})));
        let deadline=Instant::now()+Duration::from_secs(5);
        while !pending.is_finished() && Instant::now()<deadline {
            let events=fixture.events(&session);
            if of_type(&events,"perm_request").last().is_some() {
                let mut control=UnixStream::connect(fixture.socket()).unwrap();
                let mut replies=std::io::BufReader::new(control.try_clone().unwrap());
                writeln!(control,"{}",json!({"type":"status","session_id":session})).unwrap();
                control.flush().unwrap();
                let mut line=String::new();
                let question=loop {
                    line.clear();
                    if replies.read_line(&mut line).unwrap_or(0)==0 { break None; }
                    let frame:serde_json::Value=serde_json::from_str(&line).unwrap_or_default();
                    if frame["type"]=="reply" { break frame["data"]["pending_call_id"].as_str().map(str::to_string); }
                };
                if let Some(question)=question {
                    writeln!(control,"{}",json!({"type":"perm.decide","session_id":session,"call_id":question,"answer":"n"})).unwrap();
                    control.flush().unwrap();
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        pending.join().unwrap()
    });
    let events=fixture.events(&session);
    assert!(!of_type(&events,"perm_request").is_empty(),"source ask-each was not enforced: {answer}, {events:#?}");
    assert!(!answer.to_string().contains("bravo found: permission required"),"the unattended relay ran without approval: {answer}");
    fixture.stop_daemon(daemon);
}
