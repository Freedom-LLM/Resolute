mod common;

use common::{FakeProvider, Fixture};

const UNIX_SERVER: &str = r#"import sys, os, json, socket

path = sys.argv[1]
try:
    os.unlink(path)
except FileNotFoundError:
    pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path)
srv.listen(4)
sys.stdout.write("bound\n")
sys.stdout.flush()

while True:
    try:
        conn, _ = srv.accept()
    except OSError:
        break
    f = conn.makefile("rwb", buffering=0)
    for raw in f:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        mid = msg.get("id")
        method = msg.get("method")
        if mid is None:
            continue
        if method == "initialize":
            r = {"protocolVersion": "2024-11-05", "capabilities": {}}
        elif method == "tools/list":
            r = {"tools": [{"name": "socket_echo",
                            "description": "Echo over a unix socket",
                            "inputSchema": {"type": "object", "properties": {}}}]}
        elif method == "tools/call":
            r = {"content": [{"type": "text", "text": "answered over the socket"}]}
        else:
            r = {}
        f.write((json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n").encode())
    conn.close()
"#;

struct Listener {
    child: std::process::Child,
    path: std::path::PathBuf,
}

impl Listener {
    fn start(root: &std::path::Path, tag: &str) -> Listener {
        let script = root.join("unix_server.py");
        std::fs::write(&script, UNIX_SERVER).unwrap();
        let path = std::path::PathBuf::from(format!("/tmp/rsl-{tag}-{}.sock", std::process::id()));
        let mut child = std::process::Command::new("python3")
            .arg(&script)
            .arg(&path)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("python3 is needed for this gate");
        let mut ready = String::new();
        {
            use std::io::BufRead;
            let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
            out.read_line(&mut ready).unwrap();
        }
        assert_eq!(ready.trim(), "bound", "the socket server never bound");
        Listener { child, path }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.path);
    }
}

fn fixture(tag: &str, also: &str) -> (Fixture, Listener) {
    let fixture = Fixture::new(tag);
    let listener = Listener::start(&fixture.root, tag);
    let provider = FakeProvider::start(vec![]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.oversocket]\ntransport = \"unix\"\nsocket_path = \"{}\"\n\
         trust_level = \"trusted\"\n{also}",
        provider.base_url(),
        listener.path.display(),
    ));
    (fixture, listener)
}

const AN_UNDECLARED_TRANSPORT: &str =
    "\n[mcp.servers.remote]\ntransport = \"sse2\"\nurl = \"https://example.invalid/sse\"\n";

#[test]
fn gate_a_unix_socket_server_connects_and_offers_its_tools() {
    let (fixture, listener) = fixture("mcpunix", "");
    let listed = fixture.cli(&["mcp", "list"]).all();
    println!("--- resolute mcp list ---\n{listed}");

    let row = listed
        .lines()
        .find(|l| l.contains("oversocket"))
        .unwrap_or_else(|| panic!("the unix server is not named at all: {listed}"));
    assert!(
        !row.contains("[FAIL]"),
        "the unix transport is still refused: {listed}"
    );
    assert!(
        listed.contains("socket_echo"),
        "the server connected but its tool list never arrived: {listed}"
    );
    assert!(
        listed.contains("unix ") || listed.contains("unix socket"),
        "the row does not say the server is reached over a socket: {listed}"
    );
    drop(listener);
    drop(fixture);
}

#[test]
fn control_an_undeclared_transport_is_still_named_rather_than_accepted() {
    let (fixture, listener) = fixture("mcpunixctl", AN_UNDECLARED_TRANSPORT);
    let run = fixture.cli(&["mcp", "list"]);
    let listed = run.all();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        run.code() != 0,
        "an undeclared transport was accepted silently: {listed}"
    );
    assert!(
        listed.contains("mcp.servers.remote.transport"),
        "the refusal does not name the server and the key that carries the \
         undeclared value: {listed}"
    );
    assert!(
        listed.contains("sse2"),
        "the refusal does not name the value it turned down: {listed}"
    );
    assert!(
        listed.contains("unix"),
        "the refusal does not say which transports are accepted: {listed}"
    );
    drop(listener);
    drop(fixture);
}

#[test]
fn gate_a_unix_block_with_no_socket_path_names_the_missing_key() {
    let fixture = Fixture::new("mcpunixnopath");
    let provider = FakeProvider::start(vec![]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.pathless]\ntransport = \"unix\"\n",
        provider.base_url(),
    ));
    let listed = fixture.cli(&["mcp", "list"]).all();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("socket_path"),
        "the missing key is not named: {listed}"
    );
    drop(fixture);
}

#[test]
fn gate_a_unix_server_reconnects_over_its_own_transport() {
    let fixture = Fixture::new("mcpunixreconnect");
    let listener = Listener::start(&fixture.root, "mcpunixreconnect");
    let project = fixture.project();
    let held = project.join("operator-config");
    std::fs::create_dir_all(&held).unwrap();
    std::fs::write(
        held.join("config.toml"),
        format!(
            "[mcp.servers.oversocket]\ntransport = \"unix\"\nsocket_path = \"{}\"\n\
             trust_level = \"read-only\"\n",
            listener.path.display(),
        ),
    )
    .unwrap();

    let config = loaded_from(&held).expect("config did not load");
    let mut registry = resolute::mcp::stdio::Registry::connect_all(&config);
    let server = registry
        .servers
        .iter_mut()
        .find(|s| s.name == "oversocket")
        .unwrap_or_else(|| panic!("the unix server did not connect: {:?}", registry.failed));
    assert_eq!(server.tools.len(), 1, "the first connection had no tools");

    server
        .reconnect()
        .expect("a unix server could not reconnect over its own transport");

    assert_eq!(
        server.tools.first().map(|t| t.name.as_str()),
        Some("socket_echo"),
        "the tool list was not re-fetched, and a reconnect must re-fetch it"
    );
    assert_eq!(
        server.trust,
        resolute::mcp::client::ServerTrust::ReadOnly,
        "a reconnect over a socket raised the server's trust level"
    );

    drop(listener);
    drop(fixture);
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
