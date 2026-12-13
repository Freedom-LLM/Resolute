mod common;

use common::{FakeProvider, Fixture};

const SERVER: &str = r#"import sys, json
if len(sys.argv) > 1:
    with open(sys.argv[1], "w") as started:
        started.write("started")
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
                        "inputSchema": {"type": "object", "properties": {}}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

fn fixture(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("server.py");
    std::fs::write(&script, SERVER).unwrap();
    let provider = FakeProvider::start(vec![]);
    let block = |name: &str, extra: &str| {
        format!(
            "[mcp.servers.{name}]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n\
             trust_level = \"trusted\"\n{extra}\n",
            script.display(),
            fixture.root.join(format!("{name}.started")).display()
        )
    };
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n{}{}{}",
        provider.base_url(),
        block("eager", ""),
        block("lazy", "auto_connect = false"),
        block("roaming", "scope = \"global\""),
    ));
    fixture
}

#[test]
fn gate_auto_connect_false_is_not_connected_and_names_the_way_to_connect_it() {
    let fixture = fixture("mcpautoconn");
    let listed = fixture.cli(&["mcp", "list"]).all();
    println!("--- resolute mcp list ---\n{listed}");

    assert!(fixture.root.join("eager.started").exists(), "the eager server control never started");
    assert!(!fixture.root.join("lazy.started").exists(), "the held-back server process actually started");
    let lazy = listed
        .lines()
        .find(|l| l.contains("lazy"))
        .unwrap_or_else(|| panic!("`lazy` is not named at all: {listed}"));
    assert!(lazy.contains("not started"), "the held-back server was actually connected: {lazy}");
    assert!(
        !listed.lines().any(|line| line.contains("lazy") && line.contains("[ ok ]")),
        "the held-back server appears as connected: {listed}"
    );
    assert!(
        lazy.contains("auto_connect") || listed.contains("auto_connect"),
        "the operator is not told which key kept it out: {listed}"
    );
    assert!(
        listed.contains("resolute mcp reconnect lazy"),
        "Error copy: the message does not say what to do next: {listed}"
    );
    drop(fixture);
}

#[test]
fn control_a_server_that_says_nothing_still_connects() {
    let fixture = fixture("mcpautoctl");
    let listed = fixture.cli(&["mcp", "list"]).all();
    let eager = listed
        .lines()
        .find(|l| l.contains("eager"))
        .unwrap_or_else(|| panic!("`eager` is not named at all: {listed}"));
    assert!(
        !eager.contains("auto_connect"),
        "a server that configured nothing was held back: {listed}"
    );
    assert!(
        listed.contains("echo") || listed.to_lowercase().contains("connected"),
        "the default server did not connect: {listed}"
    );
    drop(fixture);
}

#[test]
fn gate_a_global_scope_on_stdio_is_named_rather_than_silently_ignored() {
    let fixture = fixture("mcplife");
    let listed = fixture.cli(&["mcp", "list"]).all();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("scope") && listed.contains("roaming"),
        "a server asking to outlive the session is told nothing: {listed}"
    );
    assert!(
        !listed.contains("roaming: FAIL") && !listed.contains("[FAIL]  roaming"),
        "a scope notice became a refusal: {listed}"
    );
    drop(fixture);
}

#[test]
fn control_a_session_scope_and_a_silent_one_are_told_nothing() {
    let fixture = Fixture::new("mcplifectl");
    let script = fixture.root.join("server.py");
    std::fs::write(&script, SERVER).unwrap();
    let provider = FakeProvider::start(vec![]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.bound]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\nscope = \"session\"\n\n\
         [mcp.servers.quiet]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display(),
        script.display(),
    ));
    let listed = fixture.cli(&["mcp", "list"]).all();
    assert!(
        !listed.contains("is not built in this release"),
        "a server asking for the lifetime it already has was warned about it: {listed}"
    );
    assert!(
        !listed.contains("not a declared value"),
        "a declared value was called a typo: {listed}"
    );
    assert!(listed.contains("2 of 2 connected"), "{listed}");
    drop(fixture);
}

#[test]
fn gate_the_global_scope_notice_says_why_and_the_reason_is_the_transport() {
    let fixture = Fixture::new("mcpscopewhy");
    let script = fixture.root.join("server.py");
    std::fs::write(&script, SERVER).unwrap();
    let provider = FakeProvider::start(vec![]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.localglobal]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         scope = \"global\"\n\n\
         [mcp.servers.remoteglobal]\ntransport = \"websocket\"\n\
         url = \"ws://127.0.0.1:1/socket\"\nscope = \"global\"\n",
        provider.base_url(),
        script.display(),
    ));

    let listed = fixture.cli(&["mcp", "list"]).all();
    println!("--- resolute mcp list ---\n{listed}");

    assert!(
        listed.contains("one local process with one stdin")
            || listed.contains("one process with one stdin"),
        "a stdio server is not told WHY global cannot apply to it:\n{listed}"
    );
    assert!(
        listed.contains("socket or a url"),
        "the stdio notice does not say what would make the key meaningful:\n{listed}"
    );
    assert!(
        !listed.contains("is not built in this release"),
        "a remote global server is still told the feature is not built, and it \
         is. Copy that misdescribes the product is worse than none:\n{listed}"
    );
    let remote_line_is_impossible = listed
        .lines()
        .filter(|l| l.contains("remoteglobal"))
        .any(|l| l.contains("stdin"));
    assert!(
        !remote_line_is_impossible,
        "a remote server was told global is impossible for it:\n{listed}"
    );
    drop(fixture);
}
