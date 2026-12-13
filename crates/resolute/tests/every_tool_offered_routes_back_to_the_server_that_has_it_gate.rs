use resolute::mcp::stdio::{
    Registry, a_server_name_that_cannot_carry_a_tool, configured_with_faults, split_qualified,
};

const THE_RULE: &str = "a tool the model is offered is routed back to the server that has it, so \
     a server name that would leave a qualified tool name nothing can read back is refused where \
     the operator wrote it, rather than offering tools nothing can call";

const SERVER: &str = r#"import sys, json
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
        r = {"tools": [{"name": "probe_tool", "description": "does nothing",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Fixture {
    dir: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = resolute::storage::scratch::root().join(format!(
            "qualified-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        std::fs::write(dir.join("server.py"), SERVER).expect("the server");
        Fixture { dir }
    }

    fn config_naming(&self, server: &str) -> resolute::config::Config {
        let held = self.dir.join(format!("held-{server}"));
        std::fs::create_dir_all(&held).expect("the config directory");
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp.servers.\"{server}\"]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n",
                self.dir.join("server.py").display(),
                resolute::mcp::stdio::PROTOCOL_VERSION
            ),
        )
        .expect("the config");
        let nowhere = held.join("nothing-here");
        resolute::config::load(&resolute::config::load::Paths {
            system_dir: nowhere.clone(),
            user_dir: held,
            project_dir: nowhere,
        })
        .expect("the config did not load")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_server_whose_name_breaks_the_qualification_is_refused_where_it_is_written() {
    let fixture = Fixture::new("refused");
    let (started, faults) = configured_with_faults(&fixture.config_naming("a__b"));

    assert!(
        started.is_empty(),
        "{THE_RULE}; the server was started, so every tool it offers is one the model cannot call"
    );
    let said = faults
        .iter()
        .map(|fault| fault.reason.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        said.contains("a__b"),
        "{THE_RULE}; the refusal did not name the server the operator has to rename: {said}"
    );
    assert!(
        said.contains("mcp__"),
        "{THE_RULE}; the refusal did not say what shape a name has to fit: {said}"
    );
}

#[test]
fn every_tool_a_started_server_offers_routes_back_to_that_server() {
    let fixture = Fixture::new("routes");
    let registry = Registry::connect_all(&fixture.config_naming("probe"));

    assert!(
        registry.failed.is_empty(),
        "an ordinary server did not start, so this gate measured nothing: {:?}",
        registry.failed
    );
    let mut checked = 0;
    for server in &registry.servers {
        for tool in &server.tools {
            checked += 1;
            assert_eq!(
                split_qualified(&tool.qualified(&server.name)),
                Some((server.name.as_str(), tool.name.as_str())),
                "{THE_RULE}; `{}` under `{}` does not come back apart as itself",
                tool.name,
                server.name
            );
        }
    }
    assert!(
        checked > 0,
        "no started server offered a tool, so the walk above compared nothing"
    );
}

#[test]
fn control_an_ordinary_name_is_not_refused() {
    assert_eq!(a_server_name_that_cannot_carry_a_tool("github"), None);
    assert_eq!(a_server_name_that_cannot_carry_a_tool("code_search"), None);
    assert_eq!(a_server_name_that_cannot_carry_a_tool("a-b-c"), None);
    assert!(
        a_server_name_that_cannot_carry_a_tool("a-b.c").is_some(),
        "a server name with a `.` was accepted, which the configuration reads as a nested table"
    );
    assert!(
        a_server_name_that_cannot_carry_a_tool("a__b").is_some(),
        "{THE_RULE}; a name carrying the separator was accepted"
    );
    assert!(
        a_server_name_that_cannot_carry_a_tool("__leading").is_some(),
        "{THE_RULE}; a name starting with the separator was accepted"
    );
}
