mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const RESOURCE_SERVER: &str = r#"import sys, json
LOG = sys.argv[1]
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
        r = {"protocolVersion": "2024-11-05", "capabilities": {"resources": {}}}
    elif method == "tools/list":
        r = {"tools": [
            {"name": "fetch", "description": "Answers with a reference",
             "inputSchema": {"type": "object", "properties": {}}},
            {"name": "chain", "description": "Four links deep",
             "inputSchema": {"type": "object", "properties": {}}},
            {"name": "inline", "description": "Content already attached",
             "inputSchema": {"type": "object", "properties": {}}},
            {"name": "plain", "description": "Ordinary text",
             "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        name = msg["params"]["name"]
        if name == "fetch":
            r = {"content": [{"type": "text", "text": "the report is attached"},
                             {"type": "resource",
                              "resource": {"uri": "file:///quarterly.md"}}]}
        elif name == "chain":
            r = {"content": [{"type": "resource_link", "uri": "link:///1"}]}
        elif name == "inline":
            r = {"content": [{"type": "resource",
                              "resource": {"uri": "file:///note.txt",
                                           "text": "ALREADY-IN-HAND"}}]}
        else:
            r = {"content": [{"type": "text", "text": "just words"}]}
    elif method == "resources/read":
        uri = msg["params"]["uri"]
        with open(LOG, "a") as fh:
            fh.write(uri + "\n")
        if uri.startswith("link:///"):
            n = int(uri.rsplit("/", 1)[1])
            r = {"contents": [{"uri": "link:///%d" % (n + 1)}]}
        else:
            r = {"contents": [{"uri": uri,
                               "text": "REVENUE-WAS-CINNABAR-MILLION"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Served {
    fixture: Fixture,
    reads: Vec<String>,
    result: String,
    screen: String,
}

fn serve(tag: &str, tool: &str) -> Served {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("resource_server.py");
    std::fs::write(&script, RESOURCE_SERVER).unwrap();
    let log = fixture.root.join("reads.txt");

    let provider = FakeProvider::start(vec![
        Reply::tool(&format!("mcp__docs__{tool}"), "{}"),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.docs]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display(),
        log.display(),
    ));

    let run = fixture.cli(&["run", "get the document"]);
    let screen = run.all();
    assert!(
        screen.contains("Read it."),
        "the turn did not finish: {screen}"
    );

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| {
            r["payload"]["tool"]
                .as_str()
                .is_some_and(|t| t.contains("docs"))
        })
        .map(|r| serde_json::to_string(&r["payload"]).unwrap())
        .unwrap_or_else(|| panic!("the server's tool result is not in the log: {events:#?}"));

    let reads = common::reads::absent_or_read(&log)
        .lines()
        .map(str::to_string)
        .collect();

    Served {
        fixture,
        reads,
        result,
        screen,
    }
}

#[test]
fn gate_a_resource_reference_is_fetched_and_reaches_the_agent() {
    let served = serve("mcpres", "fetch");

    assert_eq!(
        served.reads,
        vec!["file:///quarterly.md"],
        "the daemon never called resources/read, so the reference is a dead end"
    );
    assert!(
        served.result.contains("REVENUE-WAS-CINNABAR-MILLION"),
        "the fetched body did not reach the agent: {}",
        served.result
    );
    assert!(
        served.result.contains("file:///quarterly.md"),
        "the body is not attributed to the resource it came from: {}",
        served.result
    );
    assert!(
        !served.result.contains("[resource content]"),
        "the reference was flattened instead of fetched: {}",
        served.result
    );
    assert!(served.result.contains("the report is attached"));
    drop(served.fixture);
}

#[test]
fn gate_the_recursion_cap_is_three_fetches_and_the_fourth_is_the_declared_stub() {
    let served = serve("mcpresdepth", "chain");

    assert_eq!(
        served.reads,
        vec!["link:///1", "link:///2", "link:///3"],
        "the recursion is capped at 3 and this is not three fetches"
    );
    assert!(
        served
            .result
            .contains("[resource ref: link:///4 - recursion depth exceeded, retrieve manually]"),
        "the declared stub is not what the agent got: {}",
        served.result
    );
    drop(served.fixture);
}

#[test]
fn control_content_already_in_hand_is_not_fetched_and_not_lost() {
    let inline = serve("mcpresinline", "inline");
    assert!(
        inline.reads.is_empty(),
        "a round trip was spent on bytes already in hand: {:?}",
        inline.reads
    );
    assert!(
        inline.result.contains("ALREADY-IN-HAND"),
        "the embedded resource was dropped: {}",
        inline.result
    );

    let plain = serve("mcpresplain", "plain");
    assert!(plain.reads.is_empty(), "{:?}", plain.reads);
    assert!(
        plain.result.contains("just words"),
        "an ordinary text result changed: {}",
        plain.result
    );
    println!("--- what the operator saw on the plain call ---");
    for line in plain.screen.lines().filter(|l| l.contains("docs")) {
        println!("{line}");
    }
    drop(inline.fixture);
    drop(plain.fixture);
}
