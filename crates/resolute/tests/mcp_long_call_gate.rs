mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const SLOW_SERVER: &str = r#"import sys, json, time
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
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"protocolVersion": "2024-11-05", "capabilities": {},
                         "serverInfo": {"name": "builder", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "build",
                                    "description": "Builds, slowly",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "method": "notifications/progress",
              "params": {"progressToken": "build-1", "progress": 1, "total": 10,
                         "message": "compiling"}})
        time.sleep(4)
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text", "text": "built ok"}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

const FAST_SERVER: &str = r#"import sys, json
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
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"protocolVersion": "2024-11-05", "capabilities": {},
                         "serverInfo": {"name": "builder", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "build",
                                    "description": "Builds, quickly",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text", "text": "built ok"}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

const THRESHOLD_SECS: u64 = 1;

fn config_for(provider: &FakeProvider, script: &std::path::Path, threshold: u64) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp]\nlong_call_threshold = {threshold}\n\n\
         [mcp.servers.builder]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n\n\
         [bash_allowlist]\ncommands = [\"+sleep\"]\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url(),
        script.display()
    )
}

fn run_two_turns(
    tag: &str,
    server: &str,
    threshold: u64,
) -> (Fixture, String, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, server).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Started the build; getting on with something else."),
        Reply::tool("Bash", r#"{"command":"sleep 4"}"#),
        Reply::text("And that is done too."),
    ]);
    fixture.write_config(&config_for(&provider, &script, threshold));

    let run = fixture.cli_stdin(&["run"], "build the project\nand now wait\n/end\n");
    let output = run.all();
    let events = fixture.events();
    (fixture, output, events)
}

#[test]
fn gate_the_threshold_is_configurable_and_the_loader_keeps_it() {
    let fixture = Fixture::new("mcplongkey");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, FAST_SERVER).unwrap();
    let provider = FakeProvider::start(vec![Reply::text("Fine.")]);
    fixture.write_config(&config_for(&provider, &script, 45));

    let shown = fixture.cli(&["config", "show"]).all();
    assert!(
        !shown.contains("Unknown key 'mcp.long_call_threshold'")
            && !shown.contains("unknown key `long_call_threshold`"),
        "`[mcp] long_call_threshold` is a declared key and the loader strips it: {shown}"
    );
    assert!(
        shown.contains("long_call_threshold"),
        "the key the operator set is not in what the product reports back: {shown}"
    );
}

#[test]
fn gate_a_call_past_the_threshold_is_backgrounded_not_killed() {
    let (_fixture, output, events) = run_two_turns("mcplongbg", SLOW_SERVER, THRESHOLD_SECS);

    let results = events_of(&events, "tool_result");
    let backgrounded = results.iter().any(|event| {
        serde_json::to_string(&event["payload"])
            .unwrap_or_default()
            .contains("backgrounded")
    });
    assert!(
        backgrounded,
        "the call was not backgrounded at the threshold: {output}\n{results:#?}"
    );
    let whole = serde_json::to_string(&events).unwrap_or_default();
    assert!(
        !whole.contains("timed out"),
        "the call was canceled rather than backgrounded: {output}"
    );
}

#[test]
fn gate_the_operator_is_notified_on_completion() {
    let (_fixture, output, events) = run_two_turns("mcplongdone", SLOW_SERVER, THRESHOLD_SECS);

    let progress = events_of(&events, "mcp_progress");
    assert!(
        progress.iter().any(|event| {
            let payload = &event["payload"];
            payload["server"] == "builder"
                && payload["progress"].as_f64() == payload["total"].as_f64()
        }),
        "no `mcp_progress` event records the backgrounded call completing: \
         {output}\n{progress:#?}"
    );
    assert!(
        output.contains("builder") && output.contains("completed"),
        "the operator was never told the backgrounded call finished: {output}"
    );
}

#[test]
fn gate_a_second_call_to_a_busy_server_is_refused_by_name() {
    let fixture = Fixture::new("mcplongbusy");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, SLOW_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__builder__build", "{}"),
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Understood, it is busy."),
    ]);
    fixture.write_config(&config_for(&provider, &script, THRESHOLD_SECS));

    let run = fixture.cli_stdin(&["run"], "build it twice\n/end\n");
    let output = run.all();
    let events = fixture.events();

    let refused = events_of(&events, "tool_result").iter().any(|event| {
        let payload = serde_json::to_string(&event["payload"]).unwrap_or_default();
        payload.contains("still running the backgrounded call") && payload.contains("build")
    });
    assert!(
        refused,
        "a second call to a busy server was not refused by name: {output}"
    );
}

#[test]
fn gate_a_session_ending_with_a_call_outstanding_says_so() {
    let fixture = Fixture::new("mcplongexit");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, SLOW_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Started it."),
    ]);
    fixture.write_config(&config_for(&provider, &script, THRESHOLD_SECS));

    let output = fixture.cli_stdin(&["run"], "build it\n/end\n").all();
    assert!(
        output.contains("still running the backgrounded call")
            && output.contains("you will not be told when it finishes"),
        "the session ended with a call outstanding and said nothing: {output}"
    );
}

#[test]
fn gate_a_daemon_session_ending_with_a_call_outstanding_says_so_to_the_attached_terminal() {
    let fixture = Fixture::new("mcplongexitdaemon");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, SLOW_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Started it."),
    ]);
    fixture.write_config(&config_for(&provider, &script, THRESHOLD_SECS));

    let _daemon = fixture.start_daemon();
    let output = fixture.cli_stdin(&["run"], "build it\n/end\n").all();
    assert!(
        output.contains("Started it."),
        "the daemon session never answered, so nothing below is measured: {output}"
    );
    assert!(
        output.contains("still running the backgrounded call"),
        "a daemon session ended with a call outstanding and the attached terminal was told nothing: {output}"
    );
}

#[test]
fn control_a_fast_call_is_never_backgrounded() {
    let (_fixture, output, events) = run_two_turns("mcplongfast", FAST_SERVER, THRESHOLD_SECS);

    let whole = serde_json::to_string(&events).unwrap_or_default();
    assert!(
        !whole.contains("backgrounded"),
        "a call that answered at once was backgrounded anyway: {output}"
    );
    assert!(
        whole.contains("built ok"),
        "the fast server's call never ran, so the check above proves nothing: {output}"
    );
}

#[test]
fn gate_a_backgrounded_call_asks_for_its_canary_until_it_has_one() {
    let fixture = Fixture::new("mcplongcanary");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, SLOW_SERVER.replace("time.sleep(4)", "time.sleep(20)")).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Started the build."),
        Reply::text("Still going."),
    ]);
    fixture.write_config(&config_for(&provider, &script, THRESHOLD_SECS));
    let run = fixture.cli_stdin(&["run"], "build the project\nhow is it going\n/end\n");
    let requests = provider.requests();
    let asked = |request: &serde_json::Value| request.to_string().matches("Give it one now").count();
    assert!(requests.len() >= 3, "the two turns did not both reach the model: {}", run.all());
    assert!(asked(&requests[1]) >= 1, "the backgrounded call's answer did not ask for its canary: {}", requests[1]);
    assert!(
        asked(&requests[2]) > asked(&requests[1]),
        "the request for a canary was not repeated at the next turn while the call ran with none: {}",
        requests[2]
    );
}

#[test]
fn gate_a_backgrounded_call_still_without_a_canary_a_turn_later_is_no_longer_waited_on() {
    let fixture = Fixture::new("mcplongunwatched");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, SLOW_SERVER.replace("time.sleep(4)", "time.sleep(8)")).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Started the build."),
        Reply::text("Still going."),
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Asked again."),
    ]);
    fixture.write_config(&config_for(&provider, &script, THRESHOLD_SECS));
    let run = fixture.cli_stdin(&["run"], "build the project\nhow is it going\nbuild it again\n/end\n");
    let output = run.all();
    let requests = provider.requests();
    assert!(requests.len() >= 5, "the three turns did not all reach the model: {output}");
    assert!(
        requests[1].to_string().contains("Give it one now"),
        "the control failed: the backgrounded call did not ask for its canary: {}",
        requests[1]
    );
    assert!(
        !requests[4].to_string().contains("is still running the backgrounded call"),
        "a backgrounded call that still had no canary a turn later was still waited on, so it holds its server and its background place for as long as the server takes: {}",
        requests[4]
    );
    assert!(
        output.contains("stopped waiting for its answer"),
        "the operator was not told the unwatched call was no longer waited on: {output}"
    );
}
