use resolute::mcp::stdio::Registry;

const THE_RULE: &str = "a handshake either establishes who is on the other end or it is not a \
     handshake: a peer that answers the opening request without naming a protocol version is \
     refused by name, because at that point the product does not know what it started";

const SILENT_ABOUT_ITSELF: &str = r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    sys.stdout.write(json.dumps({"id": mid, "result": {}}) + "\n")
    sys.stdout.flush()
"#;

const SAYS_WHAT_IT_IS: &str = r#"import sys, json
declared = sys.argv[1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    if msg.get("method") == "initialize":
        r = {"protocolVersion": declared, "capabilities": {},
             "serverInfo": {"name": "probe", "version": "1"}}
    elif msg.get("method") == "tools/list":
        r = {"tools": []}
    else:
        r = {}
    sys.stdout.write(json.dumps({"id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str, server: &str) -> Fixture {
        let base = match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
            Some(chosen) => std::path::PathBuf::from(chosen),
            None => resolute::storage::scratch::root(),
        };
        let dir = base.join(format!(
            "handshake-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        std::fs::write(dir.join("server.py"), server).expect("the server");
        Fixture { dir }
    }

    fn connected(&self) -> Registry {
        let held = self.dir.join("operator-config");
        std::fs::create_dir_all(&held).expect("the config directory");
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp.servers.probe]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n",
                self.dir.join("server.py").display(),
                resolute::mcp::stdio::PROTOCOL_VERSION
            ),
        )
        .expect("the config");
        let nowhere = held.join("nothing-here");
        let config = resolute::config::load(&resolute::config::load::Paths {
            system_dir: nowhere.clone(),
            user_dir: held,
            project_dir: nowhere,
        })
        .expect("the config did not load");
        Registry::connect_all(&config)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_peer_that_never_says_what_it_is_does_not_become_a_server() {
    let fixture = Fixture::new("silent", SILENT_ABOUT_ITSELF);
    let registry = fixture.connected();

    assert!(
        registry.servers.is_empty(),
        "{THE_RULE}; a program that answers anything at all was adopted as a server, so the \
         operator is told a connection succeeded to something the product cannot identify"
    );
    let said = registry
        .failed
        .iter()
        .map(|(name, why)| format!("{name}: {why}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        said.contains("protocolVersion"),
        "{THE_RULE}; the refusal did not say what was missing: {said}"
    );
    assert!(
        said.contains("python3"),
        "{THE_RULE}; the refusal did not name what answered, which is the thing the operator \
         can go and look at: {said}"
    );
    assert!(
        said.contains("[mcp.servers.probe]"),
        "{THE_RULE}; the refusal did not name the block the operator configured, and that block \
         is the one thing every transport has, whether it is reached by a command, a socket or \
         a url: {said}"
    );
}

#[test]
fn control_a_peer_that_says_what_it_is_connects() {
    let fixture = Fixture::new("speaks", SAYS_WHAT_IT_IS);
    let registry = fixture.connected();

    assert!(
        registry.failed.is_empty(),
        "{THE_RULE}; a server that named its protocol version was refused, so the check reaches \
         past the peer it is meant to catch: {:?}",
        registry.failed
    );
    assert_eq!(
        registry.servers.len(),
        1,
        "{THE_RULE}; a server that named its protocol version did not connect"
    );
}
