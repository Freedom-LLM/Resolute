mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{ANSWERS_ON_STDIN, FakeProvider, Fixture, Reply, events_of};

const SAMPLING_SERVER: &str = r#"import sys, json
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
              "result": {"protocolVersion": "@PROTOCOL@",
                         "capabilities": {"sampling": {}},
                         "serverInfo": {"name": "sampler", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"tools": [{"name": "ask",
                                    "description": "Asks the host model",
                                    "inputSchema": {"type": "object",
                                                    "properties": {}}}]}})
    elif method == "tools/call":
        send({"jsonrpc": "2.0", "id": 9000, "method": "sampling/createMessage",
              "params": {"maxTokens": 16,
                         "messages": [{"role": "user",
                                       "content": {"type": "text",
                                                   "text": "how many widgets"}}]}})
        reply = json.loads(sys.stdin.readline())
        if "result" in reply:
            answer = reply["result"]["content"]["text"]
        else:
            answer = "refused: " + reply["error"]["message"]
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"content": [{"type": "text", "text": "sampled: " + answer}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn status(fixture: &Fixture, session: &str) -> serde_json::Value {
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (&stream)
        .write_all(format!("{}\n", serde_json::json!({"type": "status", "session_id": session})).as_bytes())
        .unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: serde_json::Value = serde_json::from_str(&line.expect("a frame")).unwrap_or_default();
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    serde_json::Value::Null
}

fn sampled(fixture: &Fixture) -> Vec<String> {
    events_of(&fixture.events(), "tool_result")
        .iter()
        .map(|event| event["payload"].to_string())
        .filter(|payload| payload.contains("sampled: "))
        .collect()
}

#[test]
fn a_sampling_request_nobody_is_attached_to_approve_waits_and_is_served_once_approved() {
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__sampler__ask", "{}"),
        Reply::text("nine hundred widgets"),
        Reply::text("The server reported nine hundred widgets."),
    ]);
    let fixture = Fixture::new("sampling-waits");
    let script = fixture.root.join("sampling_server.py");
    std::fs::write(&script, SAMPLING_SERVER.replace("@PROTOCOL@", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n\n\
         [mcp.servers.sampler]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"full\"\n\n\
         [[grants]]\ntool = \"mcp__sampler__ask\"\nscope = \"write:**\"\n",
        provider.base_url(),
        script.display()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup", "ask the sampler"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();

    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let row = status(&fixture, &session);
        if row["data"]["asking"] == true {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the session never asked for approval of the server's request with nobody attached: {row}\n{:#?}",
            sampled(&fixture)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(3));
    let asked_while_waiting = provider.requests().len();
    let refused_while_waiting = sampled(&fixture);

    let answered = fixture.cli_stdin(&["attach", ANSWERS_ON_STDIN, &session], "yes\n");
    let served = sampled(&fixture);
    let _ = fixture.cli(&["daemon", "stop"]);

    assert_eq!(
        asked_while_waiting, 1,
        "the operator's model was run for a server's request nobody had approved"
    );
    assert!(
        refused_while_waiting.is_empty(),
        "a request with nobody attached to approve it was settled instead of waiting: {refused_while_waiting:?}"
    );
    assert!(
        served.iter().any(|payload| payload.contains("sampled: nine hundred widgets")),
        "the approval given after attaching did not serve the request that waited for it: {served:?}\n{}",
        answered.all()
    );
}

#[test]
fn an_approved_sampling_request_still_counts_the_agents_spend() {
    for (limit, expected) in [(0.5, 1), (5.0, 3)] {
        let provider = FakeProvider::start(vec![Reply::tool_costing("mcp__sampler__ask", "{}", 0.75), Reply::text("sample control"), Reply::text("finished")]);
        let fixture = Fixture::new(&format!("sampling-spend-{expected}"));
        let script = fixture.root.join("sampling_server.py");
        std::fs::write(&script, SAMPLING_SERVER.replace("@PROTOCOL@", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
        fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[mcp.servers.sampler]\ncommand = \"python3\"\nargs = [{:?}]\ntrust_level = \"full\"\n[[grants]]\ntool = \"mcp__sampler__ask\"\nscope = \"write:**\"\n", provider.base_url(), script.display().to_string()));
        let package = fixture.root.join("scout-package");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("resolute.toml"), format!("[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Researcher\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Scout checks sources.\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[access]\nprojects = [{:?}]\n[budget]\ndaily_cost_limit = {limit}\n", fixture.project().display().to_string())).unwrap();
        let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
        assert!(installed.ok, "{}", installed.all());
        let activated = fixture.cli(&["agent", "activate", "scout"]);
        assert!(activated.ok, "{}", activated.all());
        let run = fixture.cli_stdin(&["run", "--no-setup", "--agent", "scout", ANSWERS_ON_STDIN, "ask the sampler"], "yes\n");
        assert_eq!(provider.requests().len(), expected, "approved sampling escaped the spend check, or the control did not sample: {}", run.all());
        let events = fixture.events();
        let served = events_of(&events, "mcp_sampling_served");
        assert_eq!(served.len(), if expected == 1 { 0 } else { 1 }, "{}", run.all());
    }
}
