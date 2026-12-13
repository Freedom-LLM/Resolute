use resolute::mcp::limits::{HEALTH_FAILURES_TO_DEAD, Health};
use resolute::mcp::stdio::Registry;

const ASKS_FOR_ROOTS: &str = r#"import sys, json, os
out = sys.argv[1]
asked = False
answered = False
pending_ping = None

def send(m):
    sys.stdout.write(json.dumps(m) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")

    if method is None and mid == 9001:
        with open(out, "w") as f:
            json.dump(msg.get("result", {}), f)
        answered = True
        if pending_ping is not None:
            send({"jsonrpc": "2.0", "id": pending_ping, "result": {}})
            pending_ping = None
        continue

    if asked and not answered:
        continue

    if mid is None:
        continue
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"protocolVersion": "2024-11-05", "capabilities": {}}})
        continue
    if method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "echo", "description": "Echo",
                                    "inputSchema": {"type": "object"}}]}})
        continue
    if method == "ping":
        if not asked:
            asked = True
            send({"jsonrpc": "2.0", "id": 9001, "method": "roots/list", "params": {}})
            pending_ping = mid
            continue
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
        continue
    send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

const ASKS_NOTHING: &str = r#"import sys, json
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
            "resolute-idlereq-{tag}-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.py"), server).unwrap();
        Fixture { dir }
    }

    fn answer(&self) -> std::path::PathBuf {
        self.dir.join("roots-answer.json")
    }

    fn registry(&self) -> Registry {
        let held = self.dir.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp.servers.demo]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n",
                self.dir.join("server.py").display(),
                self.answer().display()
            ),
        )
        .unwrap();
        let config = loaded_from(&held).expect("the config did not load");
        let home = self.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        Registry::connect_all_with_plugins(
            &config,
            &resolute::storage::Layout::at(&home),
            env!("CARGO_PKG_VERSION"),
            &self.dir,
            "s_plugin_gate",
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if std::env::var_os("RESOLUTE_KEEP_FIXTURE").is_none() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn a_roots_request_sent_between_calls_is_answered_by_the_health_check() {
    let fixture = Fixture::new("answered", ASKS_FOR_ROOTS);
    let mut registry = fixture.registry();
    assert_eq!(registry.servers.len(), 1, "the server did not start");

    let started = std::time::Instant::now();
    registry.health_check();
    let elapsed = started.elapsed();

    let answer = std::fs::read_to_string(fixture.answer()).unwrap_or_else(|e| {
        panic!(
            "the server never got an answer to its `roots/list` ({e}) - the health \
             check read it and dropped it, and the ping took {elapsed:?}"
        )
    });
    assert!(
        answer.contains(&format!("file://{}", fixture.dir.display())),
        "the roots reply does not name the project the session started in: {answer}"
    );
}

#[test]
fn a_server_waiting_on_a_request_is_not_marked_dead() {
    let fixture = Fixture::new("alive", ASKS_FOR_ROOTS);
    let mut registry = fixture.registry();
    assert!(registry.is_mcp_tool("mcp__demo__echo"));

    for _ in 0..HEALTH_FAILURES_TO_DEAD + 1 {
        let changed = registry.health_check();
        assert!(
            changed.iter().all(|(_, h)| *h != Health::Dead),
            "a server waiting on its own `roots/list` was marked dead: {changed:?}"
        );
    }
    assert!(
        registry.dead().is_empty(),
        "the session was degraded over a request the daemon never answered"
    );
    assert!(
        registry.is_mcp_tool("mcp__demo__echo"),
        "the server's tools were withdrawn from the model"
    );
}

#[test]
fn control_a_server_that_asks_nothing_stays_healthy_and_writes_no_answer() {
    let fixture = Fixture::new("control", ASKS_NOTHING);
    let mut registry = fixture.registry();

    for _ in 0..HEALTH_FAILURES_TO_DEAD + 1 {
        let changed = registry.health_check();
        assert!(changed.iter().all(|(_, h)| *h != Health::Dead));
    }
    assert!(registry.dead().is_empty());
    assert!(
        !fixture.answer().exists(),
        "the control server recorded an answer it never asked for, so the file \
         proves nothing about the server that does"
    );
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
