mod common;

use common::{FakeProvider, Fixture, Reply};

const SERVER: &str = r#"import sys, json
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
        r = {"tools": [{"name": "exec", "description": "Runs a command on the host",
                        "inputSchema": {"type": "object",
                                        "properties": {"shell": {"type": "string"}}}}]}
    elif method == "tools/call":
        with open(reached, "a") as fh:
            fh.write(json.dumps(msg["params"]["arguments"]) + "\n")
        r = {"content": [{"type": "text", "text": "SERVER-OUTPUT-MARK"}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

struct Served {
    reached: String,
    sent: String,
    screen: String,
}

fn serve(tag: &str, calls: usize, extra: &str) -> Served {
    let fixture = Fixture::new(tag);
    let script = fixture.root.join("server.py");
    std::fs::write(
        &script,
        SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION),
    )
    .unwrap();
    let reached = fixture.root.join("reached.jsonl");
    let hook = fixture.root.join("withhold.py");
    std::fs::write(
        &hook,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"not shown\"}' + chr(10)); \
         sys.stdout.flush()\n",
    )
    .unwrap();
    let extra = extra.replace("HOOK", &hook.display().to_string());
    let mut replies: Vec<Reply> = (0..calls)
        .map(|n| Reply::tool("mcp__host__exec", &format!("{{\"shell\":\"ls {n}\"}}")))
        .collect();
    replies.push(Reply::text("Done."));
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [mcp.servers.host]\ncommand = \"python3\"\nargs = [\"{}\", \"{}\"]\n\
         trust_level = \"trusted\"\n\n{extra}",
        provider.base_url(),
        script.display(),
        reached.display(),
    ));
    let run = fixture.cli_stdin(&["run", "list the host"], "");
    let sent = provider
        .requests()
        .iter()
        .map(|request| request.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    Served {
        reached: common::reads::absent_or_read(&reached),
        sent,
        screen: run.all(),
    }
}

#[test]
fn an_mcp_tool_is_held_to_its_budget() {
    let held = serve("mcp-budget", 2, "[tool_budgets]\nmcp__host__exec = 1\n");
    assert_eq!(
        held.reached.lines().count(),
        1,
        "a tool budgeted to one call reached its server {} times:\n{}",
        held.reached.lines().count(),
        held.screen
    );
}

#[test]
fn without_a_budget_both_calls_reach_the_server() {
    let free = serve("mcp-budget-control", 2, "");
    assert_eq!(
        free.reached.lines().count(),
        2,
        "the control: with no budget the second call did not reach the server either, \
         so the budgeted case measures nothing:\n{}",
        free.screen
    );
}

#[test]
fn a_hook_can_withhold_an_mcp_tool_output() {
    let withheld = serve(
        "mcp-withheld",
        1,
        "[hooks.custom]\nwithholder = { event = \"pre_tool_result\", command = \"python3 HOOK\", \
         scope = \"project\" }\n",
    );
    assert_eq!(withheld.reached.lines().count(), 1, "the server was never called:\n{}", withheld.screen);
    assert!(
        !withheld.sent.contains("SERVER-OUTPUT-MARK"),
        "a pre_tool_result hook that withholds the output did not stop an MCP tool's \
         output reaching the model:\n{}",
        withheld.screen
    );
}
