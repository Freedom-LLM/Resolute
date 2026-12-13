mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const SERVER: &str = r#"import sys, json, time
takes = float(sys.argv[1])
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
        r = {"protocolVersion": "PROTOCOL", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "survey", "description": "Surveys the host",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        time.sleep(takes)
        r = {"content": [{"type": "text", "text": "SURVEYED"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

fn a_turn_calling_a_server_that_takes(tag: &str, seconds: u32, args: &[&str]) -> (Fixture, std::time::Duration, String) {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("server.py");
    std::fs::write(&script, SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
    let provider = FakeProvider::start(vec![Reply::tool("mcp__host__survey", "{}"), Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.host]\ncommand = \"python3\"\nargs = [\"{}\", \"{seconds}\"]\n\
         trust_level = \"trusted\"\ntimeout_sec = 120\n",
        provider.base_url(),
        script.display(),
    ));
    let started = std::time::Instant::now();
    let mut argv = vec!["run", "--no-setup"];
    argv.extend_from_slice(args);
    argv.push("survey the host");
    let run = fixture.cli_stdin(&argv, "");
    (fixture, started.elapsed(), run.all())
}

fn survey_result(fixture: &Fixture, said: &str) -> serde_json::Value {
    let events = fixture.events();
    events_of(&events, "tool_result")
        .into_iter()
        .find(|event| event["payload"]["tool"] == "mcp__host__survey")
        .cloned()
        .unwrap_or_else(|| panic!("the server's tool recorded no result:\n{said}"))
}

#[test]
fn a_server_still_working_when_the_turn_time_runs_out_is_given_up_on() {
    let (fixture, took, said) = a_turn_calling_a_server_that_takes("mcp-turn-time", 30, &["--timeout", "3"]);
    assert!(
        took < std::time::Duration::from_secs(14),
        "a turn given 3 seconds waited {took:?} on a server allowed 120:\n{said}"
    );
    let result = survey_result(&fixture, &said);
    assert_eq!(result["payload"]["success"], false, "{result}");
    assert!(
        result.to_string().contains("the time its caller had left ran out"),
        "the call was not given up on for the turn's time, or did not say so: {result}"
    );
}

#[test]
fn control_a_server_that_answers_in_time_is_heard() {
    let (fixture, _took, said) = a_turn_calling_a_server_that_takes("mcp-turn-time-control", 1, &[]);
    let result = survey_result(&fixture, &said);
    assert_eq!(result["payload"]["success"], true, "the control failed: {result}\n{said}");
    assert!(result.to_string().contains("SURVEYED"), "{result}");
}
