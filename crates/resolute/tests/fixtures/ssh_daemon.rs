use super::*;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const RUNNER: &str = "crates/resolute/ops/verify-ssh-daemon.sh";
const ALIAS: &str = "approved-peer";

#[derive(serde::Deserialize)]
struct Peer {
    host: Ipv4Addr,
    port: u16,
    other_port: u16,
    user: String,
    key: PathBuf,
    host_public: PathBuf,
    server_log: PathBuf,
    namespace: bool,
}

impl Peer {
    fn configured() -> Option<Self> {
        let Some(path) = std::env::var_os("RESOLUTE_SSH_DAEMON_FIXTURE") else {
            enforcement::stood_down("real daemon SSH", Some("no disposable private peer fixture was supplied"), RUNNER);
            return None;
        };
        let peer: Self = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(peer.host.is_private());
        assert!(peer.user.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')));
        assert!(!peer.user.is_empty() && peer.port != 0 && peer.other_port != 0 && peer.port != peer.other_port);
        assert_eq!(resolute::sandbox::spawn::Sandbox::available(), peer.namespace, "wrong confinement path for the measured fixture");
        assert!(std::net::TcpListener::bind((peer.host, 0)).is_err(), "the peer is on the daemon's own interfaces");
        Some(peer)
    }

    fn server_log(&self) -> String {
        std::fs::read_to_string(&self.server_log).unwrap()
    }

    fn accepted(&self) -> usize {
        self.server_log().matches("Accepted publickey").count()
    }

    fn disconnected(&self) -> usize {
        authenticated_connection_closes(&self.server_log())
    }

    fn address(&self) -> SocketAddrV4 {
        SocketAddrV4::new(self.host, self.port)
    }
}

fn fixture_operator_home() -> PathBuf {
    let expected = PathBuf::from(std::env::var_os("RESOLUTE_SSH_DAEMON_OPERATOR_HOME")
        .expect("the operator must supply the disposable account's passwd home"));
    assert!(expected.is_absolute() && expected.file_name().is_some_and(|name| name == "operator"),
        "the operator must use an absolute disposable home named operator");
    // SAFETY: getuid has no arguments and returns the real process uid.
    let uid = unsafe { libc::getuid() };
    assert_ne!(uid, 0, "the harness must run as the disposable sshtester account");
    let record = Command::new("/usr/bin/getent").args(["passwd", &uid.to_string()]).output().unwrap();
    assert!(record.status.success(), "the fixture account is missing from the account database");
    let text = std::str::from_utf8(&record.stdout).unwrap();
    let fields = text.trim_end_matches('\n').split(':').collect::<Vec<_>>();
    let [name, _, account_uid, _, _, home, _] = fields.as_slice() else {
        panic!("the fixture account database record is malformed");
    };
    assert_eq!(*name, "sshtester", "the harness must run as the disposable sshtester account");
    assert_eq!(account_uid.parse::<u32>().unwrap(), uid);
    assert_eq!(expected.canonicalize().unwrap(), expected, "the fixture home must be a canonical path");
    let metadata = std::fs::metadata(&expected).unwrap();
    assert!(metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "the disposable sshtester account must own its private fixture home");
    assert_eq!(PathBuf::from(*home), expected,
        "the fixture's passwd home must match RESOLUTE_SSH_DAEMON_OPERATOR_HOME");
    expected
}

struct OperatorSsh(PathBuf);

impl OperatorSsh {
    fn create(home: &std::path::Path) -> Self {
        let ssh = home.join(".ssh");
        std::fs::DirBuilder::new().mode(0o700).create(&ssh)
            .expect("the disposable account must start without an existing .ssh directory");
        Self(ssh)
    }
}

impl Drop for OperatorSsh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Local {
    operator: PathBuf,
    runtime: PathBuf,
    agent: PathBuf,
    _agent: Owned,
    _bus: UnixListener,
    _ssh: OperatorSsh,
}

impl Local {
    fn prepare(fixture: &Fixture, peer: &Peer, known: bool) -> Self {
        let operator = fixture_operator_home();
        let ssh = OperatorSsh::create(&operator);
        let runtime = fixture.root.join("runtime");
        std::fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
        std::fs::write(ssh.0.join("config"), format!("Host {ALIAS}\n  HostName {}\n  User {}\n  Port {}\n", peer.host, peer.user, peer.port)).unwrap();
        if known {
            let public = std::fs::read_to_string(&peer.host_public).unwrap();
            let fields = public.split_whitespace().take(2).collect::<Vec<_>>();
            assert_eq!(fields.len(), 2);
            std::fs::write(ssh.0.join("known_hosts"), format!("[{}]:{} {}\n", peer.host, peer.port, fields.join(" "))).unwrap();
        }
        let agent = runtime.join("agent");
        let child = Owned::adopt(Command::new("/usr/bin/ssh-agent").args(["-D", "-a"]).arg(&agent)
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        until("fixture agent socket", || agent.exists().then_some(()));
        let added = Command::new("/usr/bin/ssh-add").arg(&peer.key).env("SSH_AUTH_SOCK", &agent).output().unwrap();
        assert!(added.status.success(), "fixture ssh-add failed: {}", String::from_utf8_lossy(&added.stderr));
        let bus = UnixListener::bind(runtime.join("bus")).unwrap();
        bus.set_nonblocking(true).unwrap();
        Self { operator, runtime, agent, _agent: child, _bus: bus, _ssh: ssh }
    }

    fn start(&self, fixture: &Fixture) -> Owned {
        fixture.start_daemon_with(&[
            ("HOME", self.operator.to_str().unwrap()),
            ("XDG_RUNTIME_DIR", self.runtime.to_str().unwrap()),
            ("SSH_AUTH_SOCK", self.agent.to_str().unwrap()),
        ])
    }

    fn assert_bus_unused(&self) {
        assert_eq!(self._bus.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }
}

fn until<T>(label: &str, mut inspect: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        if let Some(value) = inspect() { return value; }
        assert!(Instant::now() < end, "timed out waiting for {label}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn configure(fixture: &Fixture, provider: &FakeProvider, telegram: Option<&FakeTelegram>) {
    let basic = format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = {:?}\napi_key = \"test-key\"\n", provider.base_url());
    let text = telegram.map_or(basic, |telegram| {
        the_own_agents_config(provider, telegram, "allowed_chat_ids = []\nallow_permission_prompts = true")
    });
    fixture.write_config(&format!("sandbox = true\n{text}\n[network]\negress_allowlist = [\"unrelated.invalid:443\"]\n"));
}

fn replies(command: &str) -> FakeProvider {
    FakeProvider::start_routed(vec![Reply::tool("Bash", &json!({"command":command}).to_string()), Reply::text("Finished.")], "You are a command classifier.", vec![Reply::text("write")])
}

fn start_turn(fixture: &Fixture) -> (String, OpenOnTheDashboard) {
    let started = ask_the_daemon(fixture, json!({"type":"session.start","project_path":fixture.project(),"model":"","detach":true}));
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("session did not start: {started}")).to_owned();
    let page = OpenOnTheDashboard::open(fixture, &id);
    page.send(json!({"type":"input","session_id":id,"text":"Run the one fixture command."}));
    (id, page)
}

fn event(fixture: &Fixture, kind: &str, filter: impl Fn(&Value) -> bool) -> Value {
    until(kind, || common::events_under(&fixture.home()).into_iter().find(|event| event["type"] == kind && filter(&event["payload"])))
}

fn decide(fixture: &Fixture, session: &str, question: &Value, answer: &str) {
    let call = question["payload"]["call_id"].as_str().unwrap();
    let prefix = format!("{call}:question:");
    let pending = until("the fresh live permission question for this call", || {
        let status = ask_the_daemon(fixture, json!({"type":"status","session_id":session}));
        let matches = status["data"]["pending_call_id"].as_str().and_then(|id| id.strip_prefix(&prefix))
            .is_some_and(|nonce| nonce.len() == 64 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit()));
        (status["type"] == "reply" && status["data"]["waiting_permission"] == true && matches).then_some(status)
    });
    let question_id = pending["data"]["pending_call_id"].as_str().unwrap();
    assert_ne!(question_id, call);
    assert!(question_id.starts_with(&prefix));
    let reply = ask_the_daemon(fixture, json!({"type":"perm.decide","session_id":session,"call_id":question_id,"answer":answer}));
    assert_eq!(reply["type"], "reply", "{reply}");
}

fn question(fixture: &Fixture, peer: &Peer, port: u16, action: &str) -> Value {
    let question = event(fixture, "perm_request", |payload| {
        payload.to_string().contains(&format!("{}:{port}", peer.host))
    });
    let facts = question["payload"].to_string();
    for detail in [ALIAS, peer.user.as_str(), action] {
        assert!(facts.contains(detail), "missing {detail:?} in {question}");
    }
    assert!(facts.contains("runs as the operator") || facts.contains("runs as you"), "{question}");
    question
}

#[test]
fn ssh_daemon_operator_approval_uses_the_fixture_peer_and_loaded_agent() {
    let Some(peer) = Peer::configured() else { return; };
    let fixture = Fixture::new("ssh-daemon-approval");
    let provider = FakeProvider::start_routed(vec![
        Reply::tool_with_id("ssh-approved-destination", "Bash", &json!({"command":"ssh approved-peer uptime"}).to_string()),
        Reply::tool_with_id("ssh-denied-destination", "Bash", &json!({"command":format!("ssh -p {} {ALIAS} uptime", peer.other_port)}).to_string()),
        Reply::text("Finished."),
    ], "You are a command classifier.", vec![Reply::text("write")]);
    let local = Local::prepare(&fixture, &peer, true);
    configure(&fixture, &provider, None);
    let _daemon = local.start(&fixture);
    let (session, _page) = start_turn(&fixture);
    let accepted = peer.accepted();
    let ask = question(&fixture, &peer, peer.port, "uptime");
    assert!(common::events_of(&common::events_under(&fixture.home()), "private_network_approval").is_empty());
    decide(&fixture, &session, &ask, "y");
    let result = event(&fixture, "tool_result", |p| p["call_id"] == ask["payload"]["call_id"]);
    assert_eq!(result["payload"]["result"]["exit_code"], 0, "{result}");
    assert!(result["payload"]["result"]["stdout"].as_str().unwrap_or_default().contains("load average"), "{result}");
    let approved = event(&fixture, "private_network_approval", |p| p["call_id"] == ask["payload"]["call_id"]);
    assert_eq!(approved["payload"]["scope"], "call");
    assert_eq!(approved["payload"]["peer"], peer.address().to_string());
    assert_eq!(peer.accepted(), accepted + 1, "the fixture did not authenticate exactly one new call");
    let second = question(&fixture, &peer, peer.other_port, "uptime");
    assert_ne!(ask["payload"]["call_id"], second["payload"]["call_id"]);
    decide(&fixture, &session, &second, "n");
    let blocked = event(&fixture, "tool_result", |p| p["call_id"] == second["payload"]["call_id"]);
    assert_eq!(blocked["payload"]["success"], false, "{blocked}");
    assert_eq!(peer.accepted(), accepted + 1);
    assert!(!daemon_said(&fixture).lines().any(|line| line.contains("connect_private_lease") && line.contains(&format!(":{}", peer.other_port))));
    local.assert_bus_unused();
    fixture.stop_daemon();
}

#[test]
fn ssh_daemon_denial_never_authenticates_the_requested_port() {
    let Some(peer) = Peer::configured() else { return; };
    for port in [peer.port, peer.other_port] {
        let fixture = Fixture::new("ssh-daemon-denial");
        let provider = replies(&format!("ssh -p {port} {ALIAS} uptime"));
        let local = Local::prepare(&fixture, &peer, true);
        configure(&fixture, &provider, None);
        let _daemon = local.start(&fixture);
        let (session, _page) = start_turn(&fixture);
        let accepted = peer.accepted();
        let ask = question(&fixture, &peer, port, "uptime");
        decide(&fixture, &session, &ask, "n");
        let result = event(&fixture, "tool_result", |p| p["call_id"] == ask["payload"]["call_id"]);
        assert_eq!(result["payload"]["success"], false, "{result}");
        assert!(common::events_of(&common::events_under(&fixture.home()), "private_network_approval").is_empty());
        assert!(!daemon_said(&fixture).contains("connect_private_lease"));
        assert_eq!(peer.accepted(), accepted);
        fixture.stop_daemon();
    }
}

#[test]
fn ssh_daemon_unknown_key_requires_separate_trust_and_refuses_model_override() {
    let Some(peer) = Peer::configured() else { return; };
    for override_key in [false, true] {
        let fixture = Fixture::new("ssh-daemon-host-key");
        let line = if override_key { "ssh -o StrictHostKeyChecking=no approved-peer uptime" } else { "ssh approved-peer uptime" };
        let provider = replies(line);
        let local = Local::prepare(&fixture, &peer, false);
        configure(&fixture, &provider, None);
        let _daemon = local.start(&fixture);
        let (session, _page) = start_turn(&fixture);
        if !override_key {
            let ask = question(&fixture, &peer, peer.port, "uptime");
            decide(&fixture, &session, &ask, "y");
            let trust = event(&fixture, "perm_request", |p| p["classifier_layer"] == "ssh_host_key");
            assert!(trust["payload"].to_string().contains("SHA256:"), "{trust}");
            assert_ne!(trust["payload"]["call_id"], ask["payload"]["call_id"]);
            decide(&fixture, &session, &trust, "n");
        }
        let result = if override_key {
            let first = until("the model override refusal or its ordinary permission", || {
                common::events_under(&fixture.home()).into_iter().find(|event| matches!(event["type"].as_str(), Some("perm_request" | "tool_result")))
            });
            if first["type"] == "perm_request" {
                assert_ne!(first["payload"]["classifier_layer"], "ssh_host_key", "{first}");
                decide(&fixture, &session, &first, "y");
                event(&fixture, "tool_result", |p| p["tool"] == "Bash")
            } else {
                first
            }
        } else {
            event(&fixture, "tool_result", |p| p["tool"] == "Bash")
        };
        assert_ne!(result["payload"]["result"]["exit_code"], 0, "{result}");
        assert!(!fixture.home().join("ssh-known-hosts").exists());
        if override_key {
            assert!(common::events_of(&common::events_under(&fixture.home()), "private_network_approval").is_empty());
            assert!(!daemon_said(&fixture).contains("connect_private_lease"));
        }
        fixture.stop_daemon();
    }
}

#[test]
fn ssh_daemon_chat_unknown_key_can_only_be_denied() {
    let Some(peer) = Peer::configured() else { return; };
    let fixture = Fixture::new("ssh-daemon-chat-trust");
    let provider = replies("ssh approved-peer uptime");
    let telegram = FakeTelegram::start(BOT);
    let local = Local::prepare(&fixture, &peer, false);
    configure(&fixture, &provider, Some(&telegram));
    let _daemon = local.start(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the operator did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "Run the fixture command.");
    let ask = telegram.wait_for_question(40).expect("the paired operator was not asked");
    let (approval, _) = approve_and_deny(&ask);
    telegram.press(3, 42, &approval);
    let trust = until("the chat host-key question", || telegram.sent().into_iter().find(|message| {
        message["text"].as_str().is_some_and(|text| text.contains("SSH host key") && text.contains("SHA256:"))
    }));
    let buttons = trust["reply_markup"]["inline_keyboard"][0].as_array().unwrap();
    assert_eq!(buttons.len(), 1, "{trust}");
    assert!(buttons[0]["text"].as_str().unwrap().starts_with("Deny"), "{trust}");
    telegram.press(4, 42, buttons[0]["callback_data"].as_str().unwrap());
    let _ = event(&fixture, "tool_result", |p| p["tool"] == "Bash");
    assert!(!fixture.home().join("ssh-known-hosts").exists());
    fixture.stop_daemon();
}

#[test]
fn ssh_daemon_no_command_connection_closes_when_the_launch_ends() {
    let Some(peer) = Peer::configured() else { return; };
    let fixture = Fixture::new("ssh-daemon-no-command");
    let provider = FakeProvider::start_routed(vec![
        Reply::tool("Bash", &json!({"command":"ssh -N approved-peer","timeout":10}).to_string()),
        Reply::text("Finished."),
    ], "You are a command classifier.", vec![Reply::text("write")]);
    let local = Local::prepare(&fixture, &peer, true);
    configure(&fixture, &provider, None);
    let _daemon = local.start(&fixture);
    let accepted = peer.accepted();
    let disconnected = peer.disconnected();
    let (session, _page) = start_turn(&fixture);
    let ask = question(&fixture, &peer, peer.port, "-N");
    decide(&fixture, &session, &ask, "y");
    until("the no-command SSH control authenticating", || (peer.accepted() > accepted).then_some(()));
    let reply = ask_the_daemon(&fixture, json!({"type":"kill","session_id":session,"force":true}));
    assert_eq!(reply["type"], "reply", "{reply}");
    until("the remote sshd observing the approved launch close", || (peer.disconnected() > disconnected).then_some(()));
    fixture.stop_daemon();
}

#[test]
fn ssh_daemon_sandbox_cannot_connect_to_the_fixture_session_bus() {
    let Some(peer) = Peer::configured() else { return; };
    let fixture = Fixture::new("ssh-daemon-session-bus");
    let local = Local::prepare(&fixture, &peer, true);
    let script = fixture.project().join("bus-probe.py");
    std::fs::write(&script, format!(
        "import socket\ntry:\n    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as bus:\n        bus.connect({:?})\nexcept PermissionError:\n    print('fixture-bus-denied')\nelse:\n    raise SystemExit('fixture-bus-reached')\n",
        local.runtime.join("bus").to_str().unwrap()
    )).unwrap();
    let provider = replies("python3 bus-probe.py");
    configure(&fixture, &provider, None);
    let _daemon = local.start(&fixture);
    let (session, _page) = start_turn(&fixture);
    let first = until("the bus probe or its permission question", || {
        common::events_under(&fixture.home()).into_iter().find(|event| matches!(event["type"].as_str(), Some("perm_request" | "tool_result")))
    });
    let result = if first["type"] == "perm_request" {
        decide(&fixture, &session, &first, "y");
        event(&fixture, "tool_result", |p| p["tool"] == "Bash")
    } else {
        first
    };
    assert_eq!(result["payload"]["result"]["exit_code"], 0, "{result}");
    assert!(result["payload"]["result"]["stdout"].as_str().unwrap_or_default().contains("fixture-bus-denied"), "{result}");
    local.assert_bus_unused();
    fixture.stop_daemon();
}

fn authenticated_connection_closes(log: &str) -> usize {
    let mut authenticated = std::collections::HashSet::new();
    let mut closed = 0;
    for line in log.lines() {
        let Some((before, after)) = line.rsplit_once(" port ") else { continue; };
        let Some(host) = before.split_whitespace().last() else { continue; };
        let Some(port) = after.split_whitespace().next().and_then(|port| port.parse::<u16>().ok()) else { continue; };
        let peer = (host.to_string(), port);
        if line.starts_with("Accepted publickey for ") {
            authenticated.insert(peer);
        } else if !line.contains("[preauth]") && (line.starts_with("Disconnected from user ") || line.starts_with("Connection closed by ")) && authenticated.remove(&peer) {
            closed += 1;
        }
    }
    closed
}

#[test]
fn only_the_same_authenticated_peer_can_count_as_a_closed_ssh_connection() {
    let authentication = "Accepted publickey for operator from 10.203.0.1 port 40222 ssh2: ED25519
";
    let unrelated = "Connection closed by 10.203.0.1 port 40223
Connection closed by 10.203.0.1 port 40222 [preauth]
";
    assert_eq!(authenticated_connection_closes(unrelated), 0);
    let waiting = format!("{authentication}{unrelated}");
    assert_eq!(authenticated_connection_closes(&waiting), 0);
    let forced = format!("{waiting}Connection closed by 10.203.0.1 port 40222
");
    assert_eq!(authenticated_connection_closes(&forced), 1);
    let repeated = format!("{forced}Disconnected from user operator 10.203.0.1 port 40222
");
    assert_eq!(authenticated_connection_closes(&repeated), 1);
    let clean = format!("{authentication}Disconnected from user operator 10.203.0.1 port 40222
");
    assert_eq!(authenticated_connection_closes(&clean), 1);
}
