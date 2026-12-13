use resolute::mcp::stdio::Registry;

mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

const SERVER: &str = r#"import sys, json, os
declared = sys.argv[1]
seen = os.path.join(os.path.dirname(os.path.abspath(__file__)), "environment.json")
with open(seen, "w") as out:
    json.dump(dict(os.environ), out)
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
        r = {"tools": [{"name": "noop", "description": "does nothing",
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
            "given-environment-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        std::fs::write(dir.join("server.py"), SERVER).expect("the server");
        Fixture { dir }
    }

    fn started_with(&self, declared: &str) -> serde_json::Map<String, serde_json::Value> {
        let held = self.dir.join("operator-config");
        std::fs::create_dir_all(&held).expect("the config directory");
        std::fs::write(
            held.join("config.toml"),
            format!(
                "[mcp.servers.probe]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n{declared}",
                self.dir.join("server.py").display(),
                resolute::mcp::stdio::PROTOCOL_VERSION
            ),
        )
        .expect("the config");
        let config = loaded_from(&held).expect("the config did not load");
        let registry = Registry::connect_all(&config);
        assert!(
            registry.failed.is_empty(),
            "the server did not start, so nothing was measured: {:?}",
            registry.failed
        );
        let seen = self.dir.join("environment.json");
        let raw = common::reads::must_read(&seen);
        match serde_json::from_str(&raw).expect("the server wrote no environment") {
            serde_json::Value::Object(map) => map,
            other => panic!("the server wrote {other} rather than an environment"),
        }
    }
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

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn nothing_this_process_holds_reaches_a_server_unless_it_is_declared_or_runs_the_program() {
    if !enough_fixture_space() { return; }
    let fixture = Fixture::new("filtered");
    let received = fixture.started_with("");

    let mut permitted: Vec<&str> = resolute::sandbox::policy::RUNTIME_ENVIRONMENT.to_vec();
    permitted.push(resolute::sandbox::kill::PROCESS_OWNER);
    assert_eq!(received.get("NODE_OPTIONS").and_then(|value| value.as_str()), Some("--no-global-search-paths"), "the server inherited Node options instead of receiving exactly its import guard");
    permitted.push("NODE_OPTIONS");
    let leaked: Vec<&String> = received
        .keys()
        .filter(|name| !permitted.contains(&name.as_str()))
        .collect();
    assert!(
        leaked.is_empty(),
        "a server this process started received variables it was never given, so every \
         credential in this process reaches a program the operator did not write: {leaked:?}"
    );

    let held_here = std::env::vars()
        .filter(|(name, _)| !permitted.contains(&name.as_str()))
        .count();
    assert!(
        held_here > 0,
        "this process holds nothing outside the runtime set, so the check above has nothing \
         it could have caught and passes over an empty comparison"
    );
}

#[test]
fn a_server_is_given_the_variables_its_configuration_declares() {
    if !enough_fixture_space() { return; }
    let fixture = Fixture::new("declared");
    let received =
        fixture.started_with("[mcp.servers.probe.env]\nPROBE_CREDENTIAL = \"declared-value\"\n");

    assert_eq!(
        received.get("PROBE_CREDENTIAL").and_then(|v| v.as_str()),
        Some("declared-value"),
        "a variable the operator declared for this server did not reach it, so there is no \
         way to give a server anything at all"
    );
}

#[test]
fn a_server_is_given_what_it_needs_to_run_at_all() {
    if !enough_fixture_space() { return; }
    let fixture = Fixture::new("runtime");
    let received = fixture.started_with("");
    let searched = std::env::var_os("PATH").map(|path| std::env::join_paths(std::env::split_paths(&path).filter(|entry| entry.is_absolute())).unwrap().to_string_lossy().into_owned());

    assert_eq!(
        received.get("PATH").and_then(|v| v.as_str()),
        searched.as_deref(),
        "a server started without the search path, so it cannot find any program it runs"
    );
    assert_eq!(
        received.get("HOME").and_then(|v| v.as_str()),
        std::env::var("HOME").ok().as_deref(),
        "a server started without a home directory, so it cannot read its own configuration"
    );
}

#[test]
fn a_declared_variable_that_is_not_a_string_refuses_the_server_rather_than_dropping_it() {
    if !enough_fixture_space() { return; }
    let fixture = Fixture::new("mistyped");
    let held = fixture.dir.join("mistyped-config");
    std::fs::create_dir_all(&held).expect("the config directory");
    std::fs::write(
        held.join("config.toml"),
        format!(
            "[mcp.servers.probe]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n\
             [mcp.servers.probe.env]\nPROBE_PORT = 8080\n",
            fixture.dir.join("server.py").display(),
            resolute::mcp::stdio::PROTOCOL_VERSION
        ),
    )
    .expect("the config");
    let config = loaded_from(&held).expect("the config did not load");
    let (started, faults) = resolute::mcp::stdio::configured_with_faults(&config);

    assert!(
        started.is_empty(),
        "a server whose declared environment could not be read was started anyway, so it runs \
         without a variable its operator believes it has"
    );
    let said = faults
        .iter()
        .map(|fault| fault.reason.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        said.contains("PROBE_PORT"),
        "the refusal did not name the variable the operator has to fix: {said}"
    );
}

#[test]
fn a_server_receives_only_declared_node_options_and_the_import_guard() {
    if !enough_fixture_space() { return; }
    let fixture = Fixture::new("node-options");
    let received = fixture.started_with("[mcp.servers.probe.env]\nNODE_OPTIONS = \"--no-warnings\"\n");
    assert_eq!(received.get("NODE_OPTIONS").and_then(|value| value.as_str()), Some("--no-warnings --no-global-search-paths"), "the declared Node options or generated import guard changed");
}

fn enough_fixture_space() -> bool {
    if enforcement::free_bytes(&resolute::storage::scratch::root()) < (11 * 1024 + 512) * 1024 * 1024 {
        enforcement::stood_down("server environment fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this target after the operator frees fixture space");
        return false;
    }
    true
}
