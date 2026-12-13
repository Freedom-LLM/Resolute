use resolute::mcp::stdio::Registry;

const COUNTING_SERVER: &str = r#"import sys, json
counter = sys.argv[1]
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
    if method == "ping":
        with open(counter, "a") as f:
            f.write("ping\n")
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
        continue
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo",
                        "inputSchema": {"type": "object"}}]}
    else:
        r = {}
    send({"jsonrpc": "2.0", "id": mid, "result": r})
"#;

struct Fixture {
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = resolute::storage::scratch::root().join(format!(
            "resolute-hbeat-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.py"), COUNTING_SERVER).unwrap();
        Fixture { dir }
    }

    fn counter(&self) -> std::path::PathBuf {
        self.dir.join("pings.log")
    }

    fn pings(&self) -> usize {
        std::fs::read_to_string(self.counter())
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }

    fn registry(&self, interval: &str) -> Registry {
        let held = self.dir.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp]\n{interval}\n\n\
                 [mcp.servers.demo]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n",
                self.dir.join("server.py").display(),
                self.counter().display()
            ),
        )
        .unwrap();
        let config = loaded_from(&held).expect("the config did not load");
        Registry::connect_all(&config)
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
fn gate_the_interval_holds_the_sweep_back_between_turns() {
    let fixture = Fixture::new("held");
    let mut registry = fixture.registry("health_check_interval = 3600");
    assert_eq!(registry.servers.len(), 1, "the server did not start");

    for _ in 0..5 {
        registry.health_sweep();
    }
    assert_eq!(
        fixture.pings(),
        1,
        "the sweep ignored the health interval and pinged on every turn boundary"
    );
}

#[test]
fn control_a_zero_interval_sweeps_every_time() {
    let fixture = Fixture::new("every");
    let mut registry = fixture.registry("health_check_interval = 0");

    for _ in 0..5 {
        registry.health_sweep();
    }
    assert_eq!(
        fixture.pings(),
        5,
        "an interval of zero still held the sweep back"
    );
}

#[test]
fn gate_the_operators_interval_survives_the_loader() {
    let fixture = Fixture::new("survives");
    let mut registry = fixture.registry("health_check_interval = 0");
    for _ in 0..3 {
        registry.health_sweep();
    }
    assert_eq!(
        fixture.pings(),
        3,
        "`[mcp] health_check_interval` did not reach the registry, so the 30s \
         default is still in force"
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
