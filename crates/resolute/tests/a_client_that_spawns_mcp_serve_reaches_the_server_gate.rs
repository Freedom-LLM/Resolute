use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const TOKEN_VARIABLE: &str = "RESOLUTE_MCP_TOKEN";

struct Bridge {
    root: std::path::PathBuf,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn first_line_the_server_receives(tag: &str, token: Option<&str>, sent: &Value) -> (Value, String) {
    let bridge = Bridge {
        root: resolute::storage::scratch::root()
            .join(format!("mcp-bridge-{tag}-{}", std::process::id())),
    };
    let _ = std::fs::remove_dir_all(&bridge.root);
    std::fs::create_dir_all(bridge.root.join("home")).expect("a home");
    let socket = bridge.root.join("m.sock");
    std::fs::write(
        bridge.root.join("home/config.toml"),
        format!("[mcp_server]\nunix_socket = \"{}\"\n", socket.display()),
    )
    .expect("a config");
    let listener = UnixListener::bind(&socket).expect("a socket");

    let mut command = Command::new(BIN);
    command
        .args(["mcp", "serve"])
        .current_dir(&bridge.root)
        .env("RESOLUTE_HOME", bridge.root.join("home"))
        .env("NO_COLOR", "1")
        .env_remove(TOKEN_VARIABLE)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(token) = token {
        command.env(TOKEN_VARIABLE, token);
    }
    let mut child = Owned::adopt(command.spawn().expect("the bridge starts"));
    let mut stdin = child.take_stdin().expect("a stdin");
    writeln!(stdin, "{sent}").expect("the request is written");
    stdin.flush().unwrap();

    let (stream, _) = listener.accept().expect("the bridge connects");
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .expect("a line arrives");
    drop(stdin);
    let _ = child.kill();
    let output = child.output().expect("the bridge ends");
    (
        serde_json::from_str(line.trim()).expect("the bridge forwards JSON"),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn initialize(params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params})
}

#[test]
fn an_ordinary_initialize_reaches_the_server_with_the_token_the_client_was_given() {
    let (forwarded, _) = first_line_the_server_receives(
        "plain",
        Some("tok-from-the-environment"),
        &initialize(json!({"protocolVersion": resolute::mcp::stdio::PROTOCOL_VERSION, "clientInfo": {"name": "c"}})),
    );
    assert_eq!(
        forwarded["params"]["token"], "tok-from-the-environment",
        "the server was sent {forwarded}, which an ordinary client's initialize could never be \
         authenticated by"
    );
    assert_eq!(forwarded["params"]["clientInfo"]["name"], "c");
}

#[test]
fn a_token_the_client_already_sent_is_not_replaced() {
    let (forwarded, _) = first_line_the_server_receives(
        "kept",
        Some("tok-from-the-environment"),
        &initialize(json!({"token": "tok-the-client-chose"})),
    );
    assert_eq!(forwarded["params"]["token"], "tok-the-client-chose");
}

#[test]
fn a_request_other_than_initialize_is_forwarded_untouched() {
    let sent = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
    let (forwarded, _) = first_line_the_server_receives("other", Some("tok"), &sent);
    assert_eq!(forwarded, sent);
}

#[test]
fn a_bridge_with_no_token_says_where_one_goes() {
    let (forwarded, said) =
        first_line_the_server_receives("none", None, &initialize(json!({})));
    assert!(
        forwarded["params"].get("token").is_none(),
        "{forwarded}"
    );
    assert!(
        said.contains(TOKEN_VARIABLE),
        "a bridge started with no token said nothing about how to give it one: {said}"
    );
}
