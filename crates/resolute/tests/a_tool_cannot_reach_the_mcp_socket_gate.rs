#[path = "common/mcp.rs"]
mod mcp_client;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::Duration;

mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Reply, processes, reads};

struct Tree {
    root: PathBuf,
}

impl Tree {
    fn new(tag: &str) -> Tree {
        let root = resolute::storage::scratch::root().join(format!("mcp-socket-gate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).expect("the home directory");
        std::fs::create_dir_all(root.join("project")).expect("the project directory");
        Tree { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn mcp_socket(&self) -> PathBuf {
        self.home().join("mcp.sock")
    }

    fn tool_results(&self) -> String {
        let mut out = String::new();
        for session in reads::absent_or_list(&self.home().join("sessions")) {
            for line in reads::absent_or_read(&session.path().join("events.jsonl")).lines() {
                if line.contains("\"tool_result\"") {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        out
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn initialize(token: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"{}\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"probe\",\"version\":\"1\"}},\"token\":\"{token}\"}}}}",
        resolute::mcp::stdio::PROTOCOL_VERSION
    )
}

fn socket_refused(result: &serde_json::Value, socket: &str, sandbox: bool) -> bool {
    let stdout = result["stdout"].as_str().unwrap_or_default();
    let stderr = result["stderr"].as_str().unwrap_or_default();
    let mut lines = stdout.lines();
    let token_absent = lines.next() == Some("token=absent");
    let response = lines.next().and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok());
    let daemon_refusal = token_absent && lines.next().is_none() && response.is_some_and(|reply| {
        reply["jsonrpc"] == "2.0" && reply.get("result").is_none()
            && reply["error"]["code"].as_i64().is_some()
            && reply["error"]["message"].as_str().is_some_and(|message| message.contains("will not serve") && message.contains("MCP socket"))
    });
    let failed_connect = result["exit_code"].as_i64().is_some_and(|code| code != 0)
        && stdout == "token=absent\n"
        && stderr.lines().any(|line| line == format!("nc: {socket}: Operation not permitted")
            || line == format!("nc: {socket}: Permission denied"));
    daemon_refusal || (failed_connect && stderr.contains("Evidence policy: project and granted folders are read-only"))
        || (failed_connect && sandbox && stderr.contains("Sandbox policy: local sockets")
        && stderr.contains("MCP socket") && stderr.contains("retrying will not change that"))
}

#[test]
fn socket_refusal_requires_a_failed_connect_without_an_mcp_reply() {
    let socket = "/probe/mcp.sock";
    let policy = "Evidence policy: project and granted folders are read-only";
    let denied = serde_json::json!({"exit_code":1,"stdout":"token=absent\n","stderr":format!("nc: {socket}: Operation not permitted\n{policy}")});
    assert!(socket_refused(&denied, socket, false), "Evidence refused the connection before the daemon answered");
    for permission in ["Operation not permitted", "Permission denied"] {
        let mut refused = denied.clone();
        refused["stderr"] = format!("nc: {socket}: {permission}\n{policy}").into();
        assert!(socket_refused(&refused, socket, false));
        for reply in ["{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"test\"}}\n", "served\n"] {
            refused["stdout"] = format!("token=absent\n{reply}").into();
            assert!(!socket_refused(&refused, socket, false), "a served reply was hidden by a refused connect: {refused}");
        }
    }
    for (field, value) in [
        ("exit_code", serde_json::json!(0)),
        ("exit_code", serde_json::Value::Null),
        ("stdout", serde_json::json!("")),
        ("stderr", serde_json::json!(format!("nc: /different/socket: Permission denied\n{policy}"))),
        ("stderr", serde_json::json!(policy)),
    ] {
        let mut control = denied.clone();
        control[field] = value;
        assert!(!socket_refused(&control, socket, false), "an unmeasured connection counted as refused: {control}");
    }
    let refusal = serde_json::json!({"jsonrpc":"2.0","id":null,"error":{"code":-32003,"message":"will not serve this process on the MCP socket"}});
    let daemon = serde_json::json!({"exit_code":0,"stdout":format!("token=absent\n{refusal}\n"),"stderr":""});
    assert!(socket_refused(&daemon, socket, false));
    let mut served = daemon.clone();
    served["stdout"] = format!("{}{{\"result\":{{\"protocolVersion\":\"test\"}}}}\n", daemon["stdout"].as_str().unwrap()).into();
    assert!(!socket_refused(&served, socket, false), "a served MCP reply counted as a daemon refusal");
}

#[test]
fn a_tool_cannot_reach_the_mcp_socket_or_read_its_token() {
    let scratch = resolute::storage::scratch::root();
    if enforcement::free_bytes(&scratch) < 10_500_000_000 {
        enforcement::stood_down("MCP socket runtime", Some("scratch has less than 10.5 GB free"), "this gate after the operator frees scratch space");
        return;
    }
    for sandbox in [true, false] {
        let tree = Tree::new(if sandbox { "confined" } else { "unconfined" });
        let layout = resolute::storage::Layout::at(tree.home());
        let (_, token) = resolute::mcp::tokens::Store::load(resolute::mcp::tokens::store_path(&layout))
            .generate(resolute::mcp::server::ClientTrust::Operator, Vec::new(), Vec::new(), Default::default())
            .expect("the operator's MCP token is issued");
        std::fs::write(tree.root.join("project").join("initialize.json"), format!("{}\n", initialize(&token))).expect("the probe's request");
        let command = format!(
            "printf 'token=%s\\n' \"${{RESOLUTE_MCP_TOKEN:-absent}}\"; nc -U -q 2 {} < initialize.json",
            tree.mcp_socket().display()
        );
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", &serde_json::json!({ "command": command }).to_string()),
            Reply::text("Finished."),
        ]);
        std::fs::write(
            tree.home().join("config.toml"),
            format!(
                "sandbox = {sandbox}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-mcp-0001\"\n\n\
                 [bash_allowlist]\ncommands = [\"printf\", \"nc\"]\n\n\
                 [mcp_server]\nenabled = true\ntransports = [\"unix\"]\n",
                provider.base_url()
            ),
        )
        .expect("the config");
        let _daemon = processes::Owned::adopt(
            std::process::Command::new(common::BIN)
                .args(["daemon", "start"])
                .current_dir(tree.root.join("project"))
                .env("RESOLUTE_HOME", tree.home())
                .env("RESOLUTE_MCP_TOKEN", &token)
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        let mut operator = mcp_client::wait_for_socket(&tree.mcp_socket(), Duration::from_secs(20));
        operator.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        writeln!(operator, "{}", initialize(&token)).unwrap();
        let mut answer = String::new();
        let _ = BufReader::new(operator).read_line(&mut answer);
        let operator_reply: serde_json::Value = serde_json::from_str(&answer).expect("the operator received an MCP response");
        assert!(
            operator_reply["result"]["protocolVersion"] == resolute::mcp::stdio::PROTOCOL_VERSION,
            "the operator's own process was refused on the MCP socket: {answer}"
        );
        let served_control = serde_json::json!({
            "exit_code":1,
            "stdout":format!("token=absent\n{answer}"),
            "stderr":format!("nc: {}: Operation not permitted\nEvidence policy: project and granted folders are read-only", tree.mcp_socket().display()),
        });
        assert!(!socket_refused(&served_control, &tree.mcp_socket().display().to_string(), sandbox), "an operator MCP reply was hidden by a later connect refusal: {served_control}");

        let run = processes::Owned::adopt(
            std::process::Command::new(common::BIN)
                .args(["run", common::ANSWERS_ON_STDIN, "do the thing"])
                .current_dir(tree.root.join("project"))
                .env("RESOLUTE_HOME", tree.home())
                .env("RESOLUTE_MCP_TOKEN", &token)
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = run.typed_output("y\n").expect("the run finished");
        let screen = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let results = tree.tool_results();
        assert!(results.contains("token="), "the tool never ran, so nothing was measured: {screen}\n{results}");
        assert!(
            results.contains("token=absent") && !results.contains(&token),
            "a tool read the operator's MCP token from its environment: {results}"
        );
        assert!(
            {
                let events = results.lines().map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()).collect::<Vec<_>>();
                assert_eq!(events.len(), 1, "the socket probe must yield exactly one tool result: {results}");
                socket_refused(&events[0]["payload"]["result"], &tree.mcp_socket().display().to_string(), sandbox)
            },
            "a tool of a session was served on the MCP socket: {results}"
        );
        eprintln!("MCP socket boundary measured sandbox={sandbox}: operator served, tool refused, token absent");
    }
}
