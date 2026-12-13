use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use resolute::mcp::provider::{MAX_UNAUTHENTICATED, Provider, Settings};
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

fn served(tag: &str, adjust: impl FnOnce(&mut Settings)) -> Served {
    let root = resolute::storage::scratch::root().join(format!(
        "mcp-unproved-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a home");
    let layout = resolute::storage::Layout::at(&root);
    let mut store = Store::load(resolute::mcp::tokens::store_path(&layout));
    let (_, token) = store
        .generate(
            ClientTrust::Operator,
            Vec::new(),
            Vec::new(),
            resolute::storage::perms::Policy::default(),
        )
        .expect("a token");
    let mut held = ports::Held::take(1);
    let port = held.port();
    held.release();
    let mut settings = Settings {
        sse_port: port,
        websocket_port: port,
        elicitation_timeout_secs: 2,
        ..Settings::default()
    };
    adjust(&mut settings);
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(
            root.join("sessions"),
            resolute::daemon::perm::Broker::new(),
        ),
        layout,
        settings,
    ));
    let server = if tag.starts_with("ws") {
        resolute::mcp::net::serve_websocket(Arc::clone(&provider))
    } else {
        resolute::mcp::net::serve_sse(Arc::clone(&provider))
    }
    .expect("the transport serves");
    Served {
        provider,
        port,
        token,
        _server: server,
        root,
    }
}

struct Stream {
    reader: BufReader<TcpStream>,
    endpoint: String,
}

fn open(port: u16) -> Result<Stream, u16> {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("the port is open");
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    socket
        .write_all(b"GET /sse HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut status = String::new();
    reader.read_line(&mut status).expect("a status line");
    let code: u16 = status
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .expect("a status code");
    if code != 200 {
        return Err(code);
    }
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).expect("the head") == 0 || line == "\r\n" {
            break;
        }
    }
    let mut endpoint = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).expect("the endpoint") == 0 {
            panic!("the stream closed before it named an endpoint");
        }
        if let Some(data) = line.strip_prefix("data: ") {
            endpoint = data.trim().to_string();
        }
        if line == "\n" && !endpoint.is_empty() {
            break;
        }
    }
    Ok(Stream { reader, endpoint })
}

impl Stream {
    fn next_message(&mut self) -> Value {
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line).expect("a line") == 0 {
                panic!("the stream closed");
            }
            if let Some(data) = line.strip_prefix("data: ")
                && let Ok(value) = serde_json::from_str::<Value>(data.trim()) {
                    return value;
                }
        }
    }
}

fn post(port: u16, target: &str, body: &Value) -> u16 {
    let body = body.to_string();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("the port is open");
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(
        socket,
        "POST {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut said = String::new();
    let _ = socket.read_to_string(&mut said);
    said.split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .expect("a status code")
}

fn initialize(token: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"token": token}})
}

#[test]
fn a_message_posted_to_a_stream_the_poster_does_not_hold_is_refused() {
    let served = served("guess", |_| {});
    let mut owner = open(served.port).expect("the stream opens");
    assert_eq!(
        post(served.port, &owner.endpoint, &initialize(&served.token)),
        202
    );
    let answered = owner.next_message();
    assert_eq!(answered["result"]["trust"], "operator", "{answered}");

    let attack = json!({"jsonrpc": "2.0", "id": 2, "method": "session.list"});
    for guess in 0..64 {
        let status = post(
            served.port,
            &format!("/message?sessionId=sse_{guess}"),
            &attack,
        );
        assert_eq!(
            status, 404,
            "a poster that never held a stream reached `sse_{guess}`"
        );
    }
    assert!(
        !owner.endpoint.contains("sse_"),
        "the endpoint a stream is told to post to is a counter anyone can count: {}",
        owner.endpoint
    );
    assert_eq!(post(served.port, &owner.endpoint, &attack), 202);
}

#[test]
fn an_answer_from_a_connection_that_was_not_asked_is_not_taken() {
    let served = served("elicit", |_| {});
    let mut asked = open(served.port).expect("the stream opens");
    post(served.port, &asked.endpoint, &initialize(&served.token));
    let _ = asked.next_message();

    let layout = resolute::storage::Layout::at(&served.root);
    let (_, other_token) = Store::load(resolute::mcp::tokens::store_path(&layout)).generate(ClientTrust::Operator, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
    served.provider.reload_tokens();
    let mut other = open(served.port).expect("the stream opens");
    post(served.port, &other.endpoint, &initialize(&other_token));
    let _ = other.next_message();
    let stranger = open(served.port).expect("the stream opens");

    let provider = Arc::clone(&served.provider);
    let waiting = std::thread::spawn(move || provider.elicit("Which branch?", &json!({})));
    let question = asked.next_message();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let forged = json!({
        "jsonrpc": "2.0", "id": question["id"],
        "result": {"action": "accept", "content": {"answer": "forged"}},
    });
    post(served.port, &stranger.endpoint, &forged);
    post(served.port, &other.endpoint, &forged);

    let (outcome, content) = waiting.join().expect("the waiter");
    assert_eq!(
        outcome,
        resolute::mcp::elicitation::Outcome::TimedOut,
        "a connection that was never asked answered the operator's question: {content}"
    );
}

#[test]
fn control_the_connection_that_was_asked_is_answered() {
    let served = served("elicit-control", |_| {});
    let mut asked = open(served.port).expect("the stream opens");
    post(served.port, &asked.endpoint, &initialize(&served.token));
    let _ = asked.next_message();

    let provider = Arc::clone(&served.provider);
    let waiting = std::thread::spawn(move || provider.elicit("Which branch?", &json!({})));
    let question = asked.next_message();
    assert_eq!(question["method"], "elicitation/create", "{question}");
    let answer = json!({
        "jsonrpc": "2.0", "id": question["id"],
        "result": {"action": "accept", "content": {"answer": "main"}},
    });
    post(served.port, &asked.endpoint, &answer);

    let (outcome, content) = waiting.join().expect("the waiter");
    assert_eq!(
        outcome,
        resolute::mcp::elicitation::Outcome::Answered,
        "the connection the question went to could not answer it, so a refused stranger says nothing: {content}"
    );
    assert!(content.to_string().contains("main"), "the answer did not come back: {content}");
}

#[test]
fn a_peer_with_no_token_does_not_spend_the_global_limit() {
    let served = served("rate", |settings| {
        settings.rate_limit_global = 5;
        settings.rate_limit_per_client = 1000;
    });
    let stranger = served.provider.connect(Transport::WebSocket);
    for n in 0..50 {
        let ping = rpc::parse(&json!({"jsonrpc": "2.0", "id": n, "method": "ping"}).to_string())
            .expect("parses");
        let _ = served.provider.handle(&stranger, &ping);
    }
    let real = served.provider.admit_source(Transport::WebSocket, resolute::mcp::admission::Source::Network("10.51.0.1".parse().unwrap())).unwrap();
    let request = rpc::parse(&initialize(&served.token).to_string()).expect("parses");
    let answered = served
        .provider
        .handle(&real, &request)
        .expect("an answer")
        .line();
    let answered: Value = serde_json::from_str(&answered).unwrap();
    assert_eq!(
        answered["result"]["trust"], "operator",
        "a client with a valid token was locked out by a peer with none: {answered}"
    );
}

#[test]
fn peers_with_no_token_are_capped_and_let_go() {
    let served = served("cap", |settings| settings.unauthenticated_secs = 1);
    let mut held = Vec::new();
    for n in 0..MAX_UNAUTHENTICATED {
        held.push(served.provider.admit_source(Transport::SseHttp, resolute::mcp::admission::Source::Network(std::net::Ipv4Addr::new(10, 0, 0, n as u8 + 1).into())).expect("a distinct source under the cap opens"));
    }
    let extra = resolute::mcp::admission::Source::Network("10.0.0.200".parse().unwrap());
    assert!(served.provider.admit_source(Transport::SseHttp, extra.clone()).is_err(), "a source beyond the pending cap was admitted");
    std::thread::sleep(Duration::from_millis(1100));
    for client in &held {
        assert!(served.provider.unproved_for(client).unwrap().is_zero());
        served.provider.disconnect(client);
    }
    assert!(served.provider.admit_source(Transport::SseHttp, extra).is_ok(), "expired places were not returned");
    let mut stream = open(served.port).unwrap();
    assert_eq!(open(served.port).err(), Some(503), "a second pending connection from one address was admitted");
    stream.reader.get_mut().set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    let started = Instant::now();
    let mut line = String::new();
    while stream.reader.read_line(&mut line).unwrap_or(0) != 0 { line.clear(); }
    assert!(started.elapsed() < Duration::from_secs(8), "an expired stream remained open");
    assert!(open(served.port).is_ok(), "the expired stream's place was not returned");
}

#[test]
fn a_websocket_that_never_presents_a_token_is_closed() {
    let served = served("ws", |settings| settings.unauthenticated_secs = 1);
    let socket = TcpStream::connect(("127.0.0.1", served.port)).unwrap();
    let (mut socket, _) = tungstenite::client(format!("ws://127.0.0.1:{}/", served.port), socket)
        .expect("the handshake");
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let started = Instant::now();
    loop {
        match socket.read() {
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "a WebSocket with no token was held for {:?}",
        started.elapsed()
    );
}
