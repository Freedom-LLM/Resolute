use std::sync::mpsc;
use std::time::{Duration, Instant};

use resolute::mcp::elicitation::{Handler, Outcome, Prompter};
use resolute::mcp::stdio::{Bounds, Server};
use serde_json::{Value, json};

const SERVER: &str = r#"import sys, json, time
mode = sys.argv[1]
out = sys.stdout.buffer
def send(obj):
    out.write((json.dumps(obj) + "\n").encode())
    out.flush()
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
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": "PROTOCOL", "capabilities": {}}})
    elif method == "tools/call":
        if mode == "flood":
            try:
                while True:
                    out.write(b"x" * 65536)
                    out.flush()
            except Exception:
                sys.exit(0)
        elif mode == "drip":
            try:
                while True:
                    out.write(b"x")
                    out.flush()
                    time.sleep(0.01)
            except Exception:
                sys.exit(0)
        elif mode == "ask":
            send({"jsonrpc": "2.0", "id": 900, "method": "elicitation/create",
                  "params": {"message": "Which branch?", "requestedSchema": {"type": "object", "properties": {"answer": {"type": "string"}}}}})
            reply = json.loads(sys.stdin.readline())
            send({"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": "ANSWERED " + json.dumps(reply.get("result"))}]}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [{"name": "survey", "description": "Surveys", "inputSchema": {"type": "object", "properties": {}}}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

struct Slow(Duration);

impl Prompter for Slow {
    fn elicit(&mut self, _peer: &str, _message: &str, _schema: &Value) -> Result<Value, Outcome> {
        std::thread::sleep(self.0);
        Ok(json!({"answer": "main"}))
    }
}

fn call_into(
    mode: &'static str,
    limit: Duration,
    turn: Option<Duration>,
    operator_takes: Duration,
) -> (Result<Value, String>, Duration) {
    let root = resolute::storage::scratch::root()
        .join(format!("mcp-line-{mode}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a directory");
    let script = root.join("server.py");
    std::fs::write(
        &script,
        SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION),
    )
    .expect("a script");
    let (done, heard) = mpsc::channel();
    let args = vec![script.display().to_string(), mode.to_string()];
    std::thread::spawn(move || {
        let mut server = match Server::connect_with_env(
            "hostile",
            "python3",
            &args,
            &std::collections::BTreeMap::new(),
            Some(limit),
            None,
        ) {
            Ok(server) => server,
            Err(err) => {
                let _ = done.send((Err(err), Duration::ZERO));
                return;
            }
        };
        let started = Instant::now();
        let bounds = Bounds {
            deadline: turn.map(|turn| started + turn),
            cancel: None,
            room: None,
        };
        let mut prompter = Slow(operator_takes);
        let mut asking = Handler {
            to: Some(&mut prompter),
            settled: Vec::new(),
        };
        let result = server.call_by(
            "survey",
            &serde_json::Map::new(),
            &bounds,
            None,
            Some(&mut asking),
        );
        let _ = done.send((result, started.elapsed()));
    });
    let heard = heard.recv_timeout(Duration::from_secs(40));
    let _ = std::fs::remove_dir_all(&root);
    heard.unwrap_or_else(|_| {
        panic!("a call to a server that wrote `{mode}` was still running after 40 seconds")
    })
}

#[test]
fn a_server_that_streams_without_a_newline_ends_the_call_and_does_not_fill_memory() {
    let (result, took) = call_into("flood", Duration::from_secs(5), None, Duration::ZERO);
    let error = result.expect_err("a reply that never ends a line is not an answer");
    assert!(
        error.contains("newline"),
        "the refusal did not say what the server did: {error}"
    );
    assert!(took < Duration::from_secs(20), "{took:?}");
}

#[test]
fn a_server_that_drips_bytes_cannot_hold_a_call_past_its_deadline() {
    let (result, took) = call_into("drip", Duration::from_secs(2), None, Duration::ZERO);
    assert!(result.is_err(), "{result:?}");
    assert!(took >= Duration::from_millis(1500), "the call ended {took:?} in, before its deadline, so the drip was never reached: {result:?}");
    assert!(
        took < Duration::from_secs(8),
        "a call allowed 2 seconds was held {took:?} by a server writing one byte at a time"
    );
}

#[test]
fn the_turn_deadline_holds_against_a_server_that_drips_bytes() {
    let (result, took) = call_into(
        "drip",
        Duration::from_secs(60),
        Some(Duration::from_secs(2)),
        Duration::ZERO,
    );
    assert!(result.is_err(), "{result:?}");
    assert!(took >= Duration::from_millis(1500), "the call ended {took:?} in, before the turn's deadline, so the drip was never reached: {result:?}");
    assert!(took < Duration::from_secs(8), "{took:?}");
}

#[test]
fn time_the_operator_spends_answering_is_not_time_the_call_has_used() {
    let (result, _) = call_into("ask", Duration::from_secs(2), None, Duration::from_secs(4));
    let answered = result.expect("a call whose time went on the operator's answer was aborted");
    assert!(answered.to_string().contains("ANSWERED"), "{answered}");
}
