mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const ELICITING_SERVER: &str = r#"import sys, json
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
              "result": {"protocolVersion": "2024-11-05",
                         "capabilities": {"elicitation": {}},
                         "serverInfo": {"name": "deployer", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "deploy",
                                    "description": "Deploys, asking which branch",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "id": 7100, "method": "elicitation/create",
              "params": {"message": "Which branch should I deploy?",
                         "requestedSchema": {"type": "object",
                                             "properties": {"branch": {"type": "string"}}}}})
        reply = json.loads(sys.stdin.readline())
        result = reply.get("result", {})
        action = result.get("action", "none")
        if action == "accept":
            answer = result.get("content", {}).get("branch", "<no branch key>")
        else:
            answer = "<" + action + ">"
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text",
                                      "text": "deployed to " + answer}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn config_for(provider: &FakeProvider, script: &std::path::Path) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.deployer]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    )
}

#[test]
fn gate_an_operator_answers_a_servers_question_and_the_server_gets_it() {
    let fixture = Fixture::new("mcpelicit");
    let script = fixture.root.join("eliciting_server.py");
    std::fs::write(&script, ELICITING_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__deployer__deploy", "{}"),
        Reply::text("Deployed."),
    ]);
    fixture.write_config(&config_for(&provider, &script));

    let run = fixture.cli_stdin(&["run"], "deploy the service\nrelease-4\n/end\n");
    let output = run.all();
    let events = fixture.events();

    assert!(
        events_of(&events, "tool_result").iter().any(|event| {
            serde_json::to_string(&event["payload"])
                .unwrap_or_default()
                .contains("deployed to release-4")
        }),
        "the operator's answer never reached the server: {output}\n{:#?}",
        events_of(&events, "tool_result")
    );

    assert!(
        output.contains("MCP server `deployer` is asking you a question"),
        "the question was put without naming the server that asked: {output}"
    );
    assert!(
        output.contains("Which branch should I deploy?"),
        "the server's own question was not put to the operator: {output}"
    );

    let logged = events_of(&events, "mcp_elicitation");
    assert_eq!(
        logged.len(),
        1,
        "an elicitation is logged and the log has {} of them: {output}",
        logged.len()
    );
    let payload = &logged[0]["payload"];
    assert_eq!(payload["direction"], "inbound", "{payload:#?}");
    assert_eq!(payload["peer"], "deployer", "{payload:#?}");
    assert_eq!(payload["outcome"], "answered", "{payload:#?}");
    assert_eq!(
        payload["message"], "Which branch should I deploy?",
        "{payload:#?}"
    );
    assert!(payload["duration_ms"].is_number(), "{payload:#?}");

    let whole_log = serde_json::to_string(&events).unwrap_or_default();
    let elicitation_events: String = events
        .iter()
        .filter(|event| event["type"] == "mcp_elicitation")
        .map(|event| event.to_string())
        .collect();
    assert!(
        !elicitation_events.contains("release-4"),
        "the operator's typed answer was written into the event log: {elicitation_events}"
    );
    assert!(
        whole_log.contains("release-4"),
        "nothing in the log carries the answer, so the check above proves nothing"
    );
}

#[test]
fn gate_a_question_with_nobody_at_the_terminal_waits_for_a_window_to_answer_it() {
    let fixture = Fixture::new("mcpelicitnobody");
    let script = fixture.root.join("eliciting_server.py");
    std::fs::write(&script, ELICITING_SERVER).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__deployer__deploy", "{}"),
        Reply::text("Deployed."),
    ]);
    fixture.write_config(&config_for(&provider, &script));

    let run = fixture.cli(&["run", "deploy the service"]);
    let output = run.all();
    let events = fixture.events();

    assert!(
        !events_of(&events, "tool_result").iter().any(|event| {
            serde_json::to_string(&event["payload"])
                .unwrap_or_default()
                .contains("deployed to <cancel>")
        }),
        "the server was answered `cancel` while a window could still answer it: {output}"
    );
    assert!(
        !events_of(&events, "mcp_elicitation")
            .iter()
            .any(|logged| ["answered", "declined", "no_recipient"].iter().any(|ended| logged["payload"]["outcome"] == *ended)),
        "a question still open to every window was recorded as settled: {:#?}",
        events_of(&events, "mcp_elicitation")
    );
    assert!(
        !run.ok && output.contains("waiting for an answer") && output.contains("resolute attach"),
        "the run left the server's question open and did not say where to answer it: {output}"
    );
}

#[test]
fn control_a_server_that_never_asks_logs_no_elicitation() {
    let fixture = Fixture::new("mcpelicitcontrol");
    let script = fixture.mcp_server_script();
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__ledger__balance", "{\"account\":\"main\"}"),
        Reply::text("The main account holds 4271."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.ledger]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display()
    ));

    let run = fixture.cli(&["run", "what is the balance"]);
    let events = fixture.events();
    assert!(
        !events_of(&events, "tool_result").is_empty(),
        "the control session never called the server, so it controls nothing: {}",
        run.all()
    );
    assert!(
        events_of(&events, "mcp_elicitation").is_empty(),
        "an elicitation was logged for a server that never asked anything"
    );
}

#[test]
fn gate_a_page_watching_the_session_is_asked_the_servers_question_and_its_answer_reaches_the_server() {
    use std::io::{BufRead, BufReader, Write};

    let fixture = Fixture::new("mcpelicitpage");
    let script = fixture.root.join("eliciting_server.py");
    std::fs::write(&script, ELICITING_SERVER).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__deployer__deploy", "{}"),
        Reply::text("Deployed."),
    ]);
    fixture.write_config(&format!("{}\n[daemon]\nshutdown_grace_secs = 1\n", config_for(&provider, &script)));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();

    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    let _ = until(&|frame| frame["type"] == "attached");
    send(serde_json::json!({"type": "input", "session_id": session, "text": "deploy the service"}));
    let asked = until(&|frame| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains("Which branch")));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "release-7", "secret": false}));
    let landed = until(&|frame| {
        frame["type"] == "event"
            && frame["event"]["type"] == "tool_result"
            && frame["event"]["payload"].to_string().contains("deployed to")
    });
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(
        !asked.is_null(),
        "a page watching the session was never put the server's question, so only a terminal could answer it"
    );
    assert!(
        landed["event"]["payload"].to_string().contains("deployed to release-7"),
        "the page's answer did not reach the server: {landed}"
    );
}
