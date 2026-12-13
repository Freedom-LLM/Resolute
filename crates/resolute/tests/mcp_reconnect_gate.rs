#[path = "common/reads.rs"]
mod reads;

use resolute::mcp::client::ServerTrust;
use resolute::mcp::limits::Health;
use resolute::mcp::stdio::Registry;

const SERVER: &str = r#"import sys, json, os
flag = sys.argv[1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if os.path.exists(flag) and method == "ping":
        sys.exit(0)
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05",
             "capabilities": {"resources": {"subscribe": True}}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    elif method == "resources/list":
        r = {"resources": [{"uri": "file:///watched", "name": "watched"}]}
    elif method == "resources/subscribe":
        r = {}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text": "echoed"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

const SILENT_SERVER: &str = r#"import sys, json, os
flag = sys.argv[1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "ping" and os.path.exists(flag):
        continue
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str, server: &str) -> Fixture {
        let dir = resolute::storage::scratch::root().join(format!(
            "resolute-mcpreconnect-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.py"), server).unwrap();
        Fixture { dir }
    }

    fn flag(&self) -> std::path::PathBuf {
        self.dir.join("go-away")
    }

    fn registry(&self, trust: &str) -> Registry {
        let held = self.dir.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp.servers.demo]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n{trust}",
                self.dir.join("server.py").display(),
                self.flag().display()
            ),
        )
        .unwrap();
        let config = loaded_from(&held).expect("the config did not load");
        Registry::connect_all(&config)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn gate_the_operators_trust_level_survives_a_reconnect() {
    let fixture = Fixture::new("trust", SERVER);
    let mut registry = fixture.registry("trust_level = \"read-only\"\n");
    assert_eq!(
        registry.servers[0].trust,
        ServerTrust::ReadOnly,
        "the configured trust level did not reach the server"
    );

    registry.reconnect("demo").expect("the reconnect failed");

    assert_eq!(
        registry.servers[0].trust,
        ServerTrust::ReadOnly,
        "reconnecting widened the server's trust level to the default"
    );
    assert!(
        !registry.servers[0].tools.is_empty(),
        "the tool list was not re-fetched"
    );
}

#[test]
fn control_a_server_with_no_configured_trust_keeps_the_default() {
    let fixture = Fixture::new("trustdefault", SERVER);
    let mut registry = fixture.registry("");
    assert_eq!(registry.servers[0].trust, ServerTrust::Full);
    registry.reconnect("demo").expect("the reconnect failed");
    assert_eq!(registry.servers[0].trust, ServerTrust::Full);
}

#[test]
fn gate_subscriptions_are_restored_on_reconnect() {
    let fixture = Fixture::new("resubscribe", SERVER);
    let mut registry = fixture.registry("");
    assert_eq!(
        registry.servers[0].session.subscribed,
        vec!["file:///watched".to_string()],
        "the server was not subscribed on connection"
    );
    assert_eq!(registry.subscriptions.for_server("demo"), 1);

    registry.reconnect("demo").expect("the reconnect failed");

    assert_eq!(
        registry.servers[0].session.subscribed,
        vec!["file:///watched".to_string()],
        "the subscriptions were not restored"
    );
    assert_eq!(
        registry.subscriptions.for_server("demo"),
        1,
        "the reconnect charged the budget twice for one server"
    );
    assert_eq!(registry.subscriptions.total(), 1);
}

#[test]
fn gate_a_server_whose_process_died_is_brought_back() {
    let fixture = Fixture::new("respawn", SERVER);
    let mut registry = fixture.registry("");
    assert_eq!(registry.health_check(), Vec::new(), "a healthy server");

    std::fs::write(fixture.flag(), "die").unwrap();
    let changed = registry.health_check();

    let back = registry.take_reconnects();
    assert_eq!(back.len(), 1, "nothing was reconnected: {changed:?}");
    assert_eq!(back[0].server, "demo");
    assert_eq!(
        back[0].attempts, 1,
        "the first retry should have worked: a fresh process answers"
    );
    assert_eq!(
        back[0].subscriptions, 1,
        "the restarted server is not watching its resource again"
    );
    assert!(
        registry.servers[0].alive(),
        "the server was left dead after a successful restart"
    );
    assert!(!registry.servers[0].tools.is_empty());

    assert!(registry.take_reconnects().is_empty());

    let _ = std::fs::remove_file(fixture.flag());
    assert_eq!(registry.health_check(), Vec::new());
    assert!(registry.take_reconnects().is_empty());
}

#[test]
fn a_plugin_whose_process_died_is_left_to_its_supervisor() {
    let fixture = Fixture::new("plugin-respawn", SERVER);
    let mut registry = fixture.registry("");
    registry.servers[0].plugin = Some(resolute::mcp::stdio::PluginOrigin {
        tier: None,
        permissions: Default::default(),
        confined: true,
        declared_classes: Vec::new(),
    });
    assert_eq!(registry.health_check(), Vec::new(), "a healthy plugin");

    std::fs::write(fixture.flag(), "die").unwrap();
    registry.health_check();
    assert!(
        registry.take_reconnects().is_empty(),
        "the health check restarted a plugin itself, outside the restart policy, the \
         three-restart limit and the confinement its supervisor applies"
    );
    assert_eq!(
        registry.plugin_faults.len(),
        1,
        "the plugin's death was not handed to its supervisor: {:?}",
        registry.plugin_faults
    );
    let _ = std::fs::remove_file(fixture.flag());
    registry.health_check();
    assert_eq!(
        registry.plugin_faults.len(),
        1,
        "one death was counted twice, so a plugin reaches its restart limit without \
         being restarted"
    );
}

#[test]
fn control_a_server_that_is_only_slow_is_never_respawned() {
    let fixture = Fixture::new("silent", SILENT_SERVER);
    let mut registry = fixture.registry("");
    std::fs::write(fixture.flag(), "quiet").unwrap();

    let mut last = Health::Healthy;
    for _ in 0..resolute::mcp::limits::HEALTH_FAILURES_TO_DEAD {
        if let Some((_, health)) = registry.health_check().first() {
            last = *health;
        }
        assert!(
            registry.take_reconnects().is_empty(),
            "a server that was merely slow was killed and restarted"
        );
    }
    assert_eq!(last, Health::Dead, "the three-strikes rule stopped working");
    assert!(!registry.servers[0].alive());

    let _ = std::fs::remove_file(fixture.flag());
    assert_eq!(
        registry.health_check(),
        Vec::new(),
        "a dead server was pinged"
    );
    assert!(registry.take_reconnects().is_empty());
    assert!(!registry.servers[0].alive());
}

fn loaded_from(dir: &std::path::Path) -> Result<resolute::config::Config, String> {
    let nowhere = dir.join("nothing-here");
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: dir.to_path_buf(),
        project_dir: nowhere,
    })
    .map_err(|err| err.to_string())
}

const HALF_A_LINE: &str = r#"import sys, time
sys.stdin.readline()
sys.stdout.write("{")
sys.stdout.flush()
time.sleep(120)
"#;

#[test]
fn a_server_that_answers_half_a_line_is_given_up_on_at_its_deadline() {
    let fixture = Fixture::new("half-line", HALF_A_LINE);
    let script = fixture.dir.join("server.py").display().to_string();
    let (told, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let connected = resolute::mcp::stdio::Server::connect_with_env(
            "half",
            "python3",
            &[script],
            &std::collections::BTreeMap::new(),
            Some(std::time::Duration::from_secs(2)),
            None,
        );
        let _ = told.send((connected.is_ok(), started.elapsed()));
    });
    let (connected, took) = heard
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("a server that wrote half a line and stopped held the handshake past its deadline");
    assert!(!connected, "a server that never finished its answer was taken as connected");
    assert!(
        took < std::time::Duration::from_secs(10),
        "the handshake gave up only after {took:?}, far past its two-second deadline"
    );
}

const HANGS_OR_DIES_ON_A_CALL: &str = r#"import sys, json, os, time
flag = sys.argv[1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "tools/call":
        if os.path.exists(flag):
            sys.exit(3)
        time.sleep(120)
    if method == "initialize":
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

fn a_plugin_registry(fixture: &Fixture) -> Registry {
    a_plugin_registry_given(fixture, std::time::Duration::from_secs(1))
}

fn a_plugin_registry_given(fixture: &Fixture, limit: std::time::Duration) -> Registry {
    let server = resolute::mcp::stdio::Server::connect_with_env(
        "stuck",
        "python3",
        &[
            fixture.dir.join("server.py").display().to_string(),
            fixture.flag().display().to_string(),
        ],
        &std::collections::BTreeMap::new(),
        Some(limit),
        None,
    )
    .expect("the plugin answered its handshake");
    let mut registry = Registry::default();
    registry.servers.push(server);
    registry.servers[0].plugin = Some(resolute::mcp::stdio::PluginOrigin {
        tier: None,
        permissions: Default::default(),
        confined: true,
        declared_classes: Vec::new(),
    });
    registry
}

fn call_it(registry: &mut Registry) -> Result<String, String> {
    registry.call_serving(
        "mcp__stuck__echo",
        &serde_json::Map::new(),
        resolute::mcp::stdio::Serving {
            model: None,
            human: None,
        },
    )
}

#[test]
fn a_plugin_that_does_not_answer_a_call_in_time_is_killed_and_left_to_its_supervisor() {
    let fixture = Fixture::new("plugin-hang", HANGS_OR_DIES_ON_A_CALL);
    let mut registry = a_plugin_registry(&fixture);

    let started = std::time::Instant::now();
    let first = call_it(&mut registry);
    assert!(first.is_err(), "a call nobody answered came back as a result");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the call was held for {:?}, past the plugin's one-second limit",
        started.elapsed()
    );
    assert!(
        registry.servers[0].exited().is_some(),
        "a plugin that did not answer within its limit is still running, so a hung \
         plugin holds its process and is never restarted"
    );
    assert_eq!(
        registry.plugin_faults.len(),
        1,
        "the timeout was not handed to the plugin's supervisor: {:?}",
        registry.plugin_faults
    );
    assert_eq!(
        registry.plugin_died_in_the_call,
        Some("plugin_timeout"),
        "the call's result does not say the plugin timed out"
    );

    assert!(call_it(&mut registry).is_err());
    assert_eq!(
        registry.plugin_faults.len(),
        1,
        "a call during the restart wait was counted as another death"
    );
}

#[test]
fn a_call_cut_short_by_the_callers_time_leaves_a_healthy_plugin_running_and_uncharged() {
    let fixture = Fixture::new("plugin-callers-time", HANGS_OR_DIES_ON_A_CALL);
    let mut registry = a_plugin_registry_given(&fixture, std::time::Duration::from_secs(60));
    registry.relay_deadline = Some(std::time::Instant::now() + std::time::Duration::from_secs(1));

    let started = std::time::Instant::now();
    let first = call_it(&mut registry);
    assert!(first.is_err(), "a call nobody answered came back as a result");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the call was held for {:?}, past the caller's one-second deadline",
        started.elapsed()
    );
    assert!(
        registry.servers[0].exited().is_none(),
        "the caller's time ran out, not the plugin's sixty seconds, and the plugin was killed for it"
    );
    assert!(
        registry.plugin_faults.is_empty(),
        "the caller's time running out was charged to the plugin as a death: {:?}",
        registry.plugin_faults
    );
    assert_eq!(registry.plugin_died_in_the_call, None);
}

#[test]
fn a_plugin_that_crashed_is_counted_once_when_called_again_before_its_restart() {
    let fixture = Fixture::new("plugin-crash-twice", HANGS_OR_DIES_ON_A_CALL);
    std::fs::write(fixture.flag(), "die").unwrap();
    let mut registry = a_plugin_registry(&fixture);

    assert!(call_it(&mut registry).is_err(), "a call to a crashing plugin succeeded");
    assert_eq!(
        registry.plugin_faults.len(),
        1,
        "the crash was not handed to the plugin's supervisor: {:?}",
        registry.plugin_faults
    );
    assert_eq!(
        registry.plugin_died_in_the_call,
        Some("plugin_crashed"),
        "the call's result does not say the plugin crashed"
    );
    assert!(call_it(&mut registry).is_err());
    assert_eq!(
        registry.plugin_faults.len(),
        1,
        "a second call before the restart wrote into the dead process and counted \
         a second death, so the plugin spends its restarts without being restarted"
    );
}

const GARBLES_AND_ASKS_BEFORE_IT_ANSWERS: &str = r#"import sys, json
said = sys.argv[1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "tools/call":
        sys.stdout.write("this is not json\n")
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": "asked", "method": "no/such/method"}) + "\n")
        sys.stdout.flush()
        reply = sys.stdin.readline()
        with open(said, "w") as out:
            out.write(reply)
        r = {"content": [{"type": "text", "text": "answered"}]}
    elif method == "initialize":
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn a_line_that_is_not_json_is_skipped_and_an_unknown_request_is_answered_as_not_found() {
    let fixture = Fixture::new("plugin-garbles", GARBLES_AND_ASKS_BEFORE_IT_ANSWERS);
    let mut registry = a_plugin_registry(&fixture);

    let answered = call_it(&mut registry);
    assert_eq!(
        answered.as_deref(),
        Ok("answered"),
        "one line that is not JSON failed a call the server went on to answer"
    );
    let reply = std::fs::read_to_string(fixture.flag())
        .expect("the server wrote down the reply it was given");
    let reply: serde_json::Value = serde_json::from_str(reply.trim())
        .unwrap_or_else(|_| panic!("the server's request was never answered: {reply:?}"));
    assert_eq!(reply["id"], "asked", "{reply}");
    assert_eq!(
        reply["error"]["code"], -32601,
        "a request for a method the host does not have was not answered Method not found: {reply}"
    );
    assert!(
        registry.take_notices().iter().any(|notice| matches!(
            notice,
            resolute::mcp::stdio::Change::Garbled { server, .. } if server == "stuck"
        )),
        "the skipped line left no record"
    );
}

const WRITES_DOWN_ITS_INITIALIZE: &str = r#"import sys, json
said = sys.argv[1]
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
        with open(said, "w") as out:
            out.write(json.dumps(msg["params"]))
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": []}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn the_client_declares_the_requests_it_serves() {
    let fixture = Fixture::new("client-capabilities", WRITES_DOWN_ITS_INITIALIZE);
    let _registry = a_plugin_registry(&fixture);
    let sent: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.flag()).expect("the server wrote down its initialize"),
    )
    .expect("the initialize parameters are JSON");
    for capability in ["roots", "sampling", "elicitation"] {
        assert!(
            sent["capabilities"].get(capability).is_some(),
            "the client serves {capability} requests and does not declare it, so a \
             server that reads the declaration never asks: {sent}"
        );
    }
}

const SAYS_WHEN_IT_IS_ASKED_TO_STOP: &str = r#"import sys, json, signal, os
flag = sys.argv[1]
def asked(signum, frame):
    open(flag, "w").write("asked")
    sys.exit(0)
signal.signal(signal.SIGTERM, asked)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    method = msg.get("method")
    if method == "initialize":
        r = {"protocolVersion": msg["params"]["protocolVersion"], "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

#[test]
fn a_configured_server_is_asked_to_stop_before_it_is_killed_when_the_session_ends() {
    let fixture = Fixture::new("polite-stop", SAYS_WHEN_IT_IS_ASKED_TO_STOP);
    let mut registry = fixture.registry("");
    assert_eq!(registry.servers.len(), 1, "the control: the server did not connect: {:?}", registry.failed);
    registry.shutdown();
    let asked = reads::absent_or_read(&fixture.flag());
    assert_eq!(
        asked, "asked",
        "a server from [mcp.servers] was killed at session end without being asked to stop first"
    );
}
