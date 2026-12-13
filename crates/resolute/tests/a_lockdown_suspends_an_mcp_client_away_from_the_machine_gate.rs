use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use resolute::mcp::provider::{Provider, Settings};
use resolute::mcp::server::ClientTrust;
use resolute::mcp::tokens::Store;
use resolute::mcp::{Transport, rpc};
use serde_json::{Value, json};

#[path = "common/ports.rs"]
mod ports;

struct Served {
    provider: Arc<Provider>,
    port: u16,
    token: String,
    _server: resolute::mcp::listen::Server,
    root: std::path::PathBuf,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn served(tag: &str, websocket: bool) -> Served {
    let root = resolute::storage::scratch::root().join(format!("mcp-lockdown-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a home");
    let layout = resolute::storage::Layout::at(&root);
    let (_, token) = Store::load(resolute::mcp::tokens::store_path(&layout))
        .generate(ClientTrust::Operator, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default())
        .expect("a token");
    let mut held = ports::Held::take(1);
    let port = held.port();
    held.release();
    let settings = Settings { sse_port: port, websocket_port: port, elicitation_timeout_secs: 2, ..Settings::default() };
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        layout,
        settings,
    ));
    let server = match websocket {
        true => resolute::mcp::net::serve_websocket(Arc::clone(&provider)),
        false => resolute::mcp::net::serve_sse(Arc::clone(&provider)),
    }
    .expect("the transport serves");
    Served { provider, port, token, _server: server, root }
}

fn initialize(token: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"token": token}})
}

fn a_write(name: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": "prompt.create", "params": {"name": name, "category": "checks", "body": "kept"}})
}

fn over_sse(served: &Served, message: &Value, reader: &mut BufReader<TcpStream>, endpoint: &str) -> Value {
    let body = message.to_string();
    let mut socket = TcpStream::connect(("127.0.0.1", served.port)).expect("the port is open");
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(socket, "POST {endpoint} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut said = String::new();
    let _ = socket.read_to_string(&mut said);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).expect("a line") == 0 {
            panic!("the stream closed");
        }
        if let Some(data) = line.strip_prefix("data: ")
            && let Ok(value) = serde_json::from_str::<Value>(data.trim())
            && value["id"] == message["id"]
        {
            return value;
        }
    }
}

fn an_sse_stream(served: &Served) -> (BufReader<TcpStream>, String) {
    let mut socket = TcpStream::connect(("127.0.0.1", served.port)).expect("the port is open");
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    socket.write_all(b"GET /sse HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut reader = BufReader::new(socket);
    let mut endpoint = String::new();
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).expect("the head"), 0, "the stream closed before it named an endpoint");
        if let Some(data) = line.strip_prefix("data: ") {
            endpoint = data.trim().to_string();
        }
        if line == "\n" && !endpoint.is_empty() {
            return (reader, endpoint);
        }
    }
}

fn over_websocket(socket: &mut tungstenite::WebSocket<TcpStream>, message: &Value) -> Value {
    socket.send(tungstenite::Message::text(message.to_string())).expect("the frame is sent");
    loop {
        match socket.read().expect("an answer") {
            tungstenite::Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).expect("JSON");
                if value["id"] == message["id"] {
                    return value;
                }
            }
            tungstenite::Message::Close(_) => panic!("the socket closed"),
            _ => {}
        }
    }
}

fn locally(served: &Served, transport: Transport, message: &Value) -> Value {
    // SAFETY: geteuid reads the current account without borrowing storage.
    let owner = resolute::mcp::admission::Source::Account(unsafe { libc::geteuid() });
    let client = match transport {
        Transport::UnixSocket => served.provider.admit_source(transport, owner).expect("the owner is admitted"),
        _ => served.provider.connect(transport),
    };
    let ask = |message: &Value| served.provider.handle(&client, &rpc::parse(&message.to_string()).unwrap()).unwrap().value().clone();
    let signed = ask(&initialize(&served.token));
    assert_eq!(signed["result"]["trust"], "operator", "the control failed: a local client did not sign in: {signed}");
    let answered = ask(message);
    served.provider.disconnect(&client);
    answered
}

fn locked_down(served: &Served) {
    resolute::daemon::devices::lock_down(&served.root).expect("a lockdown is raised");
}

#[test]
fn an_operator_token_over_sse_writes_nothing_while_a_lockdown_holds() {
    let served = served("sse", false);
    let (mut stream, endpoint) = an_sse_stream(&served);
    let signed = over_sse(&served, &initialize(&served.token), &mut stream, &endpoint);
    assert_eq!(signed["result"]["trust"], "operator", "the control failed: the token did not sign in over SSE: {signed}");
    locked_down(&served);
    let written = over_sse(&served, &a_write("away-over-sse"), &mut stream, &endpoint);
    assert!(written.get("result").is_none(), "an operator token over SSE wrote while a lockdown held, though every device away from the machine is suspended: {written}");
}

#[test]
fn an_operator_token_over_a_websocket_writes_nothing_while_a_lockdown_holds() {
    let served = served("ws", true);
    let socket = TcpStream::connect(("127.0.0.1", served.port)).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut socket, _) = tungstenite::client(format!("ws://127.0.0.1:{}/", served.port), socket).expect("the handshake");
    let signed = over_websocket(&mut socket, &initialize(&served.token));
    assert_eq!(signed["result"]["trust"], "operator", "the control failed: the token did not sign in over a WebSocket: {signed}");
    locked_down(&served);
    let written = over_websocket(&mut socket, &a_write("away-over-websocket"));
    assert!(written.get("result").is_none(), "an operator token over a WebSocket wrote while a lockdown held, though every device away from the machine is suspended: {written}");
}

#[test]
fn a_lockdown_leaves_the_machines_own_mcp_clients_working() {
    let served = served("local", false);
    locked_down(&served);
    for (transport, name) in [(Transport::UnixSocket, "on-the-machine-socket"), (Transport::Stdio, "on-the-machine-stdio")] {
        let written = locally(&served, transport, &a_write(name));
        assert!(written["result"]["id"].is_string(), "a lockdown stopped the {} client on the machine itself: {written}", transport.as_str());
    }
}

#[test]
fn a_question_is_neither_answered_by_nor_put_to_a_websocket_client_while_a_lockdown_holds() {
    let served = served("ws-question", true);
    let socket = TcpStream::connect(("127.0.0.1", served.port)).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut socket, _) = tungstenite::client(format!("ws://127.0.0.1:{}/", served.port), socket).expect("the handshake");
    let signed = over_websocket(&mut socket, &initialize(&served.token));
    assert_eq!(signed["result"]["trust"], "operator", "the control failed: the token did not sign in over a WebSocket: {signed}");
    let provider = Arc::clone(&served.provider);
    let asked = std::thread::spawn(move || provider.elicit("Which branch?", &json!({})).0);
    let question = loop {
        match socket.read().expect("the question") {
            tungstenite::Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).expect("JSON");
                if value["method"] == "elicitation/create" {
                    break value;
                }
            }
            tungstenite::Message::Close(_) => panic!("the socket closed"),
            _ => {}
        }
    };
    locked_down(&served);
    let answer = json!({"jsonrpc": "2.0", "id": question["id"], "result": {"action": "accept", "content": {"answer": "main"}}});
    socket.send(tungstenite::Message::text(answer.to_string())).expect("the answer is sent");
    let first = asked.join().expect("the asker");
    let second = served.provider.elicit("Which tag?", &json!({})).0;
    assert_ne!(first, resolute::mcp::elicitation::Outcome::Answered, "a WebSocket client suspended by a lockdown answered the question it was asked before it");
    assert_eq!(second, resolute::mcp::elicitation::Outcome::NoRecipient, "a question was put to a WebSocket client suspended by a lockdown");
}
