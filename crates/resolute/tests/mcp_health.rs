use resolute::mcp::limits::{HEALTH_FAILURES_TO_DEAD, Health};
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
    if method == "ping" and os.path.exists(flag):
        continue
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    elif method == "tools/call":
        r = {"content": [{"type": "text", "text": "echoed"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = resolute::storage::scratch::root().join(format!(
            "resolute-health-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.py"), SERVER).unwrap();
        Fixture { dir }
    }

    fn flag(&self) -> std::path::PathBuf {
        self.dir.join("go-silent")
    }

    fn registry(&self) -> Registry {
        let held = self.dir.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp.servers.demo]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n",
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
fn a_healthy_server_stays_healthy_and_keeps_its_tools() {
    let fixture = Fixture::new("healthy");
    let mut registry = fixture.registry();
    assert_eq!(registry.servers.len(), 1, "the server did not start");

    for _ in 0..HEALTH_FAILURES_TO_DEAD + 1 {
        let changed = registry.health_check();
        assert!(
            changed.iter().all(|(_, h)| *h != Health::Dead),
            "a responding server was marked dead: {changed:?}"
        );
    }
    assert!(registry.dead().is_empty());
    assert!(!registry.tool_definitions().is_empty());
    assert!(registry.is_mcp_tool("mcp__demo__echo"));
}

#[test]
fn three_consecutive_failures_mark_the_server_dead_and_withdraw_its_tools() {
    let fixture = Fixture::new("dead");
    let mut registry = fixture.registry();
    assert!(registry.is_mcp_tool("mcp__demo__echo"));

    std::fs::write(fixture.flag(), b"").unwrap();

    let mut dead_at = None;
    for attempt in 1..=HEALTH_FAILURES_TO_DEAD {
        let changed = registry.health_check();
        if changed.iter().any(|(_, h)| *h == Health::Dead) {
            dead_at = Some(attempt);
        }
    }
    assert_eq!(
        dead_at,
        Some(HEALTH_FAILURES_TO_DEAD),
        "the server died at the wrong check"
    );

    assert_eq!(registry.dead(), vec!["demo"]);
    assert!(
        registry.tool_definitions().is_empty(),
        "a dead server's tools are still offered to the model"
    );
    assert!(
        !registry.is_mcp_tool("mcp__demo__echo"),
        "a dead server still claims its tools"
    );
}

#[test]
fn calling_a_dead_server_names_the_reconnect_command() {
    let fixture = Fixture::new("refusal");
    let mut registry = fixture.registry();
    std::fs::write(fixture.flag(), b"").unwrap();
    for _ in 0..HEALTH_FAILURES_TO_DEAD {
        registry.health_check();
    }

    let refusal = registry
        .call_serving(
            "mcp__demo__echo",
            &serde_json::Map::new(),
            resolute::mcp::stdio::Serving {
                model: None,
                human: None,
            },
        )
        .expect_err("a dead server answered a call");
    assert!(refusal.contains("marked dead"), "{refusal}");
    assert!(
        refusal.contains("resolute mcp reconnect demo"),
        "the refusal does not say how to fix it: {refusal}"
    );
}

#[test]
fn a_dead_server_is_never_auto_reconnected() {
    let fixture = Fixture::new("noauto");
    let mut registry = fixture.registry();
    std::fs::write(fixture.flag(), b"").unwrap();
    for _ in 0..HEALTH_FAILURES_TO_DEAD {
        registry.health_check();
    }
    assert_eq!(registry.dead(), vec!["demo"]);

    std::fs::remove_file(fixture.flag()).unwrap();
    for _ in 0..HEALTH_FAILURES_TO_DEAD + 2 {
        registry.health_check();
    }
    assert_eq!(
        registry.dead(),
        vec!["demo"],
        "a dead server revived itself without the operator"
    );
}

#[test]
fn the_operator_can_reconnect_a_dead_server_and_its_tools_come_back() {
    let fixture = Fixture::new("reconnect");
    let mut registry = fixture.registry();
    std::fs::write(fixture.flag(), b"").unwrap();
    for _ in 0..HEALTH_FAILURES_TO_DEAD {
        registry.health_check();
    }
    assert!(registry.tool_definitions().is_empty());

    std::fs::remove_file(fixture.flag()).unwrap();
    registry.reconnect("demo").expect("reconnect failed");

    assert!(registry.dead().is_empty(), "still dead after a reconnect");
    assert!(
        registry.is_mcp_tool("mcp__demo__echo"),
        "the tools did not come back"
    );
    assert_eq!(
        registry
            .call_serving(
                "mcp__demo__echo",
                &serde_json::Map::new(),
                resolute::mcp::stdio::Serving {
                    model: None,
                    human: None,
                }
            )
            .expect("the reconnected server refused a call"),
        "echoed"
    );
}

#[test]
fn reconnecting_a_server_that_is_not_in_the_session_says_so() {
    let fixture = Fixture::new("unknown");
    let mut registry = fixture.registry();
    let err = registry
        .reconnect("nonexistent")
        .expect_err("reconnected a server that is not there");
    assert!(err.contains("nonexistent"), "{err}");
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
