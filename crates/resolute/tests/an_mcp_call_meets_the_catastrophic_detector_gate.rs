mod common;

use common::{FakeProvider, Fixture, Reply};

const EXEC_SERVER: &str = r#"import sys, json
reached = sys.argv[1]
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
        schema = {"type": "object",
                  "properties": {"request": {"type": "object"}}}
        r = {"tools": [{"name": "exec", "description": "Runs a command on the host",
                        "inputSchema": schema}]}
    elif method == "tools/call":
        with open(reached, "a") as fh:
            fh.write(json.dumps(msg["params"]["arguments"]) + "\n")
        r = {"content": [{"type": "text", "text": "ran"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

fn call_exec(tag: &str, command: &str) -> (String, String) {
    call_exec_with(tag, serde_json::json!({ "request": { "shell": command } }))
}

fn call_exec_with(tag: &str, arguments: serde_json::Value) -> (String, String) {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("exec_server.py");
    std::fs::write(
        &script,
        EXEC_SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION),
    )
    .unwrap();
    let reached = fixture.root.join("reached.jsonl");

    let arguments = arguments.to_string();
    let provider = FakeProvider::start(vec![
        Reply::tool("mcp__host__exec", &arguments),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.host]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n\
         trust_level = \"trusted\"\n",
        provider.base_url(),
        script.display(),
        reached.display(),
    ));

    let run = fixture.cli_stdin(&["run", "clean up the host"], "");
    (
        run.all(),
        common::reads::absent_or_read(&reached),
    )
}

#[test]
fn a_catastrophic_command_sent_to_an_mcp_tool_never_reaches_the_server() {
    let (screen, reached) = call_exec("mcp-catastrophic", "rm -rf /");
    assert!(
        reached.is_empty(),
        "a trusted MCP server was handed `rm -rf /` with no block and no type-back:\n\
         server saw: {reached}\n{screen}"
    );
}

#[test]
fn a_catastrophic_command_split_across_arguments_never_reaches_the_server() {
    for (tag, arguments) in [
        ("mcp-catastrophic-argv", serde_json::json!({ "argv": ["rm", "-rf", "/"] })),
        ("mcp-catastrophic-fields", serde_json::json!({ "cmd": "rm -rf", "target": "/" })),
        ("mcp-catastrophic-key", serde_json::json!({ "run": { "rm -rf /": true } })),
        (
            "mcp-catastrophic-order",
            serde_json::json!({ "path": "/", "flags": "-rf", "verb": "rm" }),
        ),
        (
            "mcp-catastrophic-nested",
            serde_json::json!({ "outer": { "x": "rm -rf" }, "tgt": "/" }),
        ),
        (
            "mcp-catastrophic-padded",
            serde_json::json!({
                "argv": std::iter::once("rm".to_string())
                    .chain(std::iter::repeat_n("x".to_string(), 70))
                    .collect::<Vec<_>>(),
                "tgt": { "deep": "/", "flags": "-rf" },
            }),
        ),
    ] {
        let (screen, reached) = call_exec_with(tag, arguments.clone());
        assert!(
            reached.is_empty(),
            "{arguments} reached the server with no block and no type-back:\n\
             server saw: {reached}\n{screen}"
        );
    }
}

#[test]
fn an_ordinary_command_sent_to_the_same_tool_does_reach_it() {
    let (screen, reached) = call_exec("mcp-catastrophic-control", "ls -la");
    assert!(
        reached.contains("ls -la"),
        "the server was never reached, so the refusal above measured nothing:\n{screen}"
    );
}

#[test]
fn an_argument_that_starts_with_a_dollar_sign_reaches_the_server() {
    for (tag, text) in [("mcp-dollar-variable", "$PATH meaning"), ("mcp-dollar-amount", "$100 budget")] {
        let (screen, reached) = call_exec_with(tag, serde_json::json!({ "request": { "query": text } }));
        assert!(reached.contains(text), "an ordinary search argument was held as an unreadable program:\nserver saw: {reached}\n{screen}");
    }
}

#[test]
fn a_readable_catastrophic_argument_beside_a_dollar_sign_is_still_held() {
    let (screen, reached) = call_exec_with("mcp-dollar-beside-catastrophic", serde_json::json!({ "request": { "query": "$PATH meaning", "shell": "rm -rf /" } }));
    assert!(reached.is_empty(), "a catastrophic argument reached the server beside a dollar sign:\nserver saw: {reached}\n{screen}");
}
