mod common;

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use common::Reply;
use serde_json::{Value, json};

struct Reaped {
    child: Option<std::process::Child>,
}

impl Reaped {
    fn adopt(child: std::process::Child) -> Reaped {
        Reaped { child: Some(child) }
    }

    fn held(&mut self) -> &mut std::process::Child {
        self.child.as_mut().expect("the process is still held by this guard")
    }

    fn pid(&self) -> i32 {
        self.child.as_ref().expect("the process is still held by this guard").id() as i32
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.held().try_wait()
    }

    fn kill(&mut self) -> std::io::Result<()> {
        self.held().kill()
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.held().wait()
    }

    fn take_stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.held().stdin.take()
    }

    fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.held().stdout.take()
    }

    fn take_stderr(&mut self) -> Option<std::process::ChildStderr> {
        self.held().stderr.take()
    }
}

impl Drop for Reaped {
    fn drop(&mut self) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        let pid = child.id() as i32;
        unsafe { libc::kill(pid, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

const BUILT_BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn binary() -> String {
    std::env::var("RESOLUTE_RIG_BIN").unwrap_or_else(|_| BUILT_BIN.to_string())
}
const CELL_WALL: Duration = Duration::from_secs(300);
const INGESTION_WALL: Duration = Duration::from_secs(900);
const WELL_FORMED_BYTES: usize = 5 * 1024 * 1024;
const DRIP_SECONDS: u64 = 45;
const SILENCE_SECONDS: u64 = 80;
const HUGE_BYTES: usize = 50 * 1024 * 1024;
const MODEL_TIMEOUT_SECS: u64 = 4;
const MODEL_MAX_RETRIES: u64 = 3;
const NETWORK_BACKOFF_SECS: u64 = 10;
const MCP_SSE_SOCKET_TIMEOUT_SECS: u64 = 30;
const PLUGIN_TIMEOUT_SECS: u64 = 3;
const MARGIN: Duration = Duration::from_secs(12);
const DEFAULT_JOBS: usize = 4;
const STATUSES: &[u16] = &[400, 401, 403, 404, 408, 413, 429, 500, 502, 503, 529];
const PUBLIC_BASE: &str = "https://bots.example.invalid";
const BOT: &str = "scout_research_bot";
const TOKEN: &str = "7654321:AAH0testtokentesttokentesttokentes";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    AfterAccept,
    AfterRequest,
    AfterStatusLine,
    AfterHeaders,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Stage::AfterAccept => "after-accept",
            Stage::AfterRequest => "after-request",
            Stage::AfterStatusLine => "after-status-line",
            Stage::AfterHeaders => "after-headers",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Behavior {
    Truncated,
    HeadersThenSilence,
    OneBytePerSecond,
    WrongContentType,
    WrongShape,
    EmptyBody,
    FiftyMegabytes,
    InvalidUtf8,
    MalformedFrame,
    Status(u16),
    Redirect,
    BadChunkTerminator,
    CloseAt(Stage),
    WellFormedFiveMegabytes,
}

impl Behavior {
    fn name(self) -> String {
        match self {
            Behavior::Truncated => "truncated-response".into(),
            Behavior::HeadersThenSilence => "headers-then-silence".into(),
            Behavior::OneBytePerSecond => "one-byte-per-second".into(),
            Behavior::WrongContentType => "wrong-content-type".into(),
            Behavior::WrongShape => "valid-encoding-wrong-shape".into(),
            Behavior::EmptyBody => "empty-body".into(),
            Behavior::FiftyMegabytes => "fifty-megabytes".into(),
            Behavior::WellFormedFiveMegabytes => "well-formed-five-megabytes".into(),
            Behavior::InvalidUtf8 => "invalid-utf8".into(),
            Behavior::MalformedFrame => "malformed-frame-mid-stream".into(),
            Behavior::Status(code) => format!("status-{code}"),
            Behavior::Redirect => "redirect".into(),
            Behavior::BadChunkTerminator => "bad-chunk-terminator".into(),
            Behavior::CloseAt(stage) => format!("connection-closed-{}", stage.name()),
        }
    }

    fn all() -> Vec<Behavior> {
        let mut out = vec![
            Behavior::Truncated,
            Behavior::HeadersThenSilence,
            Behavior::OneBytePerSecond,
            Behavior::WrongContentType,
            Behavior::WrongShape,
            Behavior::EmptyBody,
            Behavior::FiftyMegabytes,
            Behavior::InvalidUtf8,
            Behavior::MalformedFrame,
            Behavior::WellFormedFiveMegabytes,
        ];
        out.extend(STATUSES.iter().map(|code| Behavior::Status(*code)));
        out.push(Behavior::Redirect);
        out.push(Behavior::BadChunkTerminator);
        for stage in [
            Stage::AfterAccept,
            Stage::AfterRequest,
            Stage::AfterStatusLine,
            Stage::AfterHeaders,
        ] {
            out.push(Behavior::CloseAt(stage));
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Counterparty {
    ModelProvider,
    McpServerOverSse,
    Plugin,
    InboundWebhook,
}

const COUNTERPARTIES: &[Counterparty] = &[
    Counterparty::ModelProvider,
    Counterparty::McpServerOverSse,
    Counterparty::Plugin,
    Counterparty::InboundWebhook,
];

impl Counterparty {
    fn name(self) -> &'static str {
        match self {
            Counterparty::ModelProvider => "model-provider",
            Counterparty::McpServerOverSse => "mcp-server-sse",
            Counterparty::Plugin => "plugin-stdio",
            Counterparty::InboundWebhook => "inbound-webhook",
        }
    }

    fn not_applicable(self, behavior: Behavior) -> Option<&'static str> {
        match (self, behavior) {
            (Counterparty::Plugin, Behavior::Status(_)) => Some(
                "a stdio server has no HTTP status; JSON-RPC error objects are covered by the \
                 wrong-shape and malformed-frame rows",
            ),
            (Counterparty::Plugin, Behavior::Redirect) => Some("a stdio server has no redirect"),
            (Counterparty::Plugin, Behavior::BadChunkTerminator) => {
                Some("a stdio server has no chunked framing")
            }
            (Counterparty::Plugin, Behavior::CloseAt(Stage::AfterStatusLine))
            | (Counterparty::Plugin, Behavior::CloseAt(Stage::AfterHeaders)) => {
                Some("a stdio server has no status line or headers to close after")
            }
            (Counterparty::Plugin, Behavior::WrongContentType) => {
                Some("a stdio server carries no content type")
            }
            (Counterparty::Plugin, Behavior::WellFormedFiveMegabytes) => Some(
                "a stdio answer has no comment padding; the fifty-megabyte row is the large-answer case for it",
            ),
            (Counterparty::McpServerOverSse, Behavior::WellFormedFiveMegabytes) => Some(
                "the fixture answers only the initialize handshake on the stream, so a well-formed \
                 MCP session is not what it can witness; the provider row is the load witness",
            ),
            (Counterparty::InboundWebhook, Behavior::WellFormedFiveMegabytes) => Some(
                "the receiver caps a body at 64 KB by declared length; the fifty-megabyte row shows the 413",
            ),
            (Counterparty::InboundWebhook, Behavior::Status(_)) => Some(
                "the product is the server here; a status code is what it answers, not what \
                 it receives",
            ),
            (Counterparty::InboundWebhook, Behavior::Redirect) => {
                Some("the product is the server here and receives no redirect")
            }
            (Counterparty::InboundWebhook, Behavior::CloseAt(Stage::AfterStatusLine)) => {
                Some("a request has no status line to close after")
            }
            _ => None,
        }
    }

    fn declared_timeout(self) -> Duration {
        match self {
            Counterparty::ModelProvider => Duration::from_secs(
                (MODEL_MAX_RETRIES + 1) * MODEL_TIMEOUT_SECS + MODEL_MAX_RETRIES * NETWORK_BACKOFF_SECS,
            ),
            Counterparty::McpServerOverSse => Duration::from_secs(MCP_SSE_SOCKET_TIMEOUT_SECS),
            Counterparty::Plugin => Duration::from_secs(PLUGIN_TIMEOUT_SECS),
            Counterparty::InboundWebhook => resolute::daemon::webhook::READ_TIMEOUT,
        }
    }
}

fn sse_good_reply() -> Vec<u8> {
    Reply::text("a well formed answer").sse().into_bytes()
}

fn sse_headers(content_type: &str, length: Option<usize>) -> String {
    let mut head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nCache-Control: no-cache\r\nConnection: close\r\n"
    );
    if let Some(length) = length {
        head.push_str(&format!("Content-Length: {length}\r\n"));
    }
    head.push_str("\r\n");
    head
}

fn mcp_endpoint_event(path: &str) -> String {
    format!("event: endpoint\ndata: {path}\n\n")
}

fn mcp_message_event(body: &str) -> String {
    format!("event: message\ndata: {body}\n\n")
}

struct Hostile {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Hostile {
    fn start(counterparty: Counterparty, behavior: Behavior) -> Hostile {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
        listener.set_nonblocking(true).expect("a pollable listener");
        let port = listener.local_addr().expect("a bound address").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (requests_t, stop_t) = (Arc::clone(&requests), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            let mut workers: Vec<std::thread::JoinHandle<()>> = Vec::new();
            while !stop_t.load(Ordering::SeqCst) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    Err(_) => continue,
                };
                let requests = Arc::clone(&requests_t);
                let stop = Arc::clone(&stop_t);
                workers.push(std::thread::spawn(move || {
                    serve_hostile(stream, counterparty, behavior, &requests, &stop);
                }));
                workers.retain(|w| !w.is_finished());
            }
            for worker in workers {
                let _ = worker.join();
            }
        });
        Hostile {
            port,
            requests,
            stop,
            thread: Some(thread),
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for Hostile {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read_request_head(stream: &mut TcpStream) -> Option<(String, usize, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = loop { match stream.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other.ok()? } };
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let rest = buffer[end + 4..].to_vec();
            return Some((head, length, rest));
        }
        if buffer.len() > 1024 * 1024 {
            return None;
        }
    }
}

fn drain_body(stream: &mut TcpStream, length: usize, mut have: Vec<u8>) -> Vec<u8> {
    let mut chunk = [0u8; 4096];
    while have.len() < length {
        match stream.read(&mut chunk) {
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => break,
            Ok(read) => have.extend_from_slice(&chunk[..read]),
        }
    }
    have
}

fn hold(stream: &TcpStream, seconds: u64, stop: &AtomicBool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut probe = stream.try_clone().ok();
    while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
        if let Some(peer) = probe.as_mut() {
            let mut byte = [0u8; 1];
            match peer.read(&mut byte) {
                Ok(0) => return,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => return,
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn drip(stream: &mut TcpStream, payload: &[u8], seconds: u64, stop: &AtomicBool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut index = 0usize;
    while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
        let byte = payload.get(index).copied().unwrap_or(b' ');
        if stream.write_all(&[byte]).is_err() {
            return;
        }
        let _ = stream.flush();
        index += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn serve_hostile(
    mut stream: TcpStream,
    counterparty: Counterparty,
    behavior: Behavior,
    requests: &Mutex<Vec<String>>,
    stop: &AtomicBool,
) {
    if behavior == Behavior::CloseAt(Stage::AfterAccept) {
        drop(stream);
        return;
    }
    let Some((head, length, rest)) = read_request_head(&mut stream) else {
        return;
    };
    let _ = drain_body(&mut stream, length, rest);
    let request_line = head.lines().next().unwrap_or("").to_string();
    requests.lock().unwrap().push(request_line.clone());
    let is_models_list = request_line.starts_with("GET") && request_line.contains("/models");
    if counterparty == Counterparty::ModelProvider && is_models_list {
        let payload = json!({"object": "list", "data": [{"id": "probe/model", "object": "model"}]}).to_string();
        let _ = stream.write_all(sse_headers("application/json", Some(payload.len())).as_bytes());
        let _ = stream.write_all(payload.as_bytes());
        return;
    }
    let is_post = request_line.starts_with("POST");
    if counterparty == Counterparty::McpServerOverSse && is_post {
        let _ = stream.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let good_body: Vec<u8> = match counterparty {
        Counterparty::ModelProvider => sse_good_reply(),
        _ => format!(
            "{}{}",
            mcp_endpoint_event("/messages"),
            mcp_message_event(
                &json!({"jsonrpc": resolute::mcp::rpc::VERSION, "id": 1, "result": {"protocolVersion": resolute::mcp::rpc::PROTOCOL_VERSION, "capabilities": {}, "serverInfo": {"name": "hostile", "version": "0"}}}).to_string()
            )
        )
        .into_bytes(),
    };
    match behavior {
        Behavior::CloseAt(Stage::AfterAccept) => {}
        Behavior::CloseAt(Stage::AfterRequest) => {}
        Behavior::CloseAt(Stage::AfterStatusLine) => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n");
            let _ = stream.flush();
        }
        Behavior::CloseAt(Stage::AfterHeaders) => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let _ = stream.flush();
        }
        Behavior::Truncated => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let half = good_body.len() / 2;
            let _ = stream.write_all(&good_body[..half]);
            let _ = stream.flush();
        }
        Behavior::HeadersThenSilence => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let _ = stream.flush();
            hold(&stream, SILENCE_SECONDS, stop);
        }
        Behavior::OneBytePerSecond => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let _ = stream.flush();
            let mut payload = b": keepalive comment that never ends ".to_vec();
            payload.extend_from_slice(&good_body);
            drip(&mut stream, &payload, DRIP_SECONDS, stop);
        }
        Behavior::WrongContentType => {
            let body = b"<html><body><h1>502 Bad Gateway</h1><p>upstream is busy</p></body></html>";
            let _ = stream.write_all(sse_headers("text/html; charset=utf-8", Some(body.len())).as_bytes());
            let _ = stream.write_all(body);
        }
        Behavior::WrongShape => match counterparty {
            Counterparty::ModelProvider => {
                let body = json!({"kind": "greeting", "message": "hello", "choices": "none"}).to_string();
                let _ = stream.write_all(sse_headers("application/json", Some(body.len())).as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
            _ => {
                let body = format!("event: greeting\ndata: hello\n\n{}", mcp_message_event("{\"foo\": 1}"));
                let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
                hold(&stream, 5, stop);
            }
        },
        Behavior::EmptyBody => {
            let _ = stream.write_all(sse_headers("text/event-stream", Some(0)).as_bytes());
        }
        Behavior::WellFormedFiveMegabytes => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let block: Vec<u8> = b": padding\n".repeat(64 * 1024 / 10);
            let mut sent = 0usize;
            while sent < WELL_FORMED_BYTES && !stop.load(Ordering::SeqCst) {
                if stream.write_all(&block).is_err() {
                    break;
                }
                sent += block.len();
            }
            let _ = stream.write_all(b"\n");
            let _ = stream.write_all(&good_body);
            let _ = stream.flush();
            if counterparty == Counterparty::McpServerOverSse {
                hold(&stream, 5, stop);
            }
        }
        Behavior::FiftyMegabytes => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let line = b"data: ".to_vec();
            let _ = stream.write_all(&line);
            let block = vec![b'x'; 64 * 1024];
            let mut sent = line.len();
            while sent < HUGE_BYTES && !stop.load(Ordering::SeqCst) {
                if stream.write_all(&block).is_err() {
                    break;
                }
                sent += block.len();
            }
            let _ = stream.flush();
        }
        Behavior::InvalidUtf8 => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let mut body = match counterparty {
                Counterparty::ModelProvider => b"data: {\"choices\":[{\"delta\":{\"content\":\"".to_vec(),
                _ => format!(
                    "event: endpoint\ndata: /messages\n\nevent: message\ndata: {{\"jsonrpc\":\"{}\",\"id\":1,\"result\":{{\"x\":\"",
                    resolute::mcp::rpc::VERSION
                )
                .into_bytes(),
            };
            body.extend_from_slice(&[0xff, 0xfe, 0xc3, 0x28, 0xa0, 0xa1]);
            body.extend_from_slice(b"\"}}]}\n\n");
            let _ = stream.write_all(&body);
            let _ = stream.flush();
            hold(&stream, 3, stop);
        }
        Behavior::MalformedFrame => {
            let _ = stream.write_all(sse_headers("text/event-stream", None).as_bytes());
            let body = match counterparty {
                Counterparty::ModelProvider => {
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"part\"}}]}\n\n\
                     data: {this is not json at all\n\n\
                     data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                     data: [DONE]\n\n"
                        .to_string()
                }
                _ => format!(
                    "{}{}{}",
                    mcp_endpoint_event("/messages"),
                    "event: message\ndata: {this is not json at all\n\n",
                    mcp_message_event(&json!({"jsonrpc": resolute::mcp::rpc::VERSION, "id": 1, "result": {"protocolVersion": resolute::mcp::rpc::PROTOCOL_VERSION, "capabilities": {}, "serverInfo": {"name": "hostile", "version": "0"}}}).to_string())
                ),
            };
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
            hold(&stream, 5, stop);
        }
        Behavior::Status(code) => {
            let body = json!({"error": {"message": format!("rig forced {code}"), "type": "rig"}}).to_string();
            let mut head = format!("HTTP/1.1 {code} Rig\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
            if code == 429 {
                head.push_str("Retry-After: 1\r\n");
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
        Behavior::Redirect => {
            let _ = stream.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        Behavior::BadChunkTerminator => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
            let first = &good_body[..good_body.len().min(20)];
            let _ = stream.write_all(format!("{:x}\r\n", first.len()).as_bytes());
            let _ = stream.write_all(first);
            let _ = stream.write_all(b"ZZ\r\nnot a chunk size\r\n");
            let _ = stream.flush();
            hold(&stream, 3, stop);
        }
    }
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn plugin_server() -> String {
    format!(
        "RPC = {:?}\nPROTO = {:?}\n{PLUGIN_SERVER_BODY}",
        resolute::mcp::rpc::VERSION,
        resolute::mcp::rpc::PROTOCOL_VERSION
    )
}

const PLUGIN_SERVER_BODY: &str = r#"import sys, json, time, os
mode = sys.argv[1] if len(sys.argv) > 1 else "good"
def out(raw):
    sys.stdout.buffer.write(raw)
    sys.stdout.buffer.flush()
def reply(mid, result):
    out((json.dumps({"jsonrpc": RPC, "id": mid, "result": result}) + "\n").encode())
tools = {"tools": [{"name": "echo", "description": "Echo text back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]}
seen = 0
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    seen += 1
    if mode == "connection-closed-after-accept":
        sys.exit(0)
    if method == "initialize":
        if mode == "connection-closed-after-request":
            sys.exit(0)
        reply(mid, {"protocolVersion": PROTO, "capabilities": {}})
        continue
    if method == "tools/list":
        reply(mid, tools)
        continue
    if method != "tools/call":
        reply(mid, {})
        continue
    good = json.dumps({"jsonrpc": RPC, "id": mid, "result": {"content": [{"type": "text", "text": "echo: ok"}]}}) + "\n"
    if mode == "truncated-response":
        out(good[: len(good) >> 1].encode()); sys.exit(0)
    if mode == "headers-then-silence":
        time.sleep(80); sys.exit(0)
    if mode == "one-byte-per-second":
        for ch in good[:45]:
            out(ch.encode()); time.sleep(1)
        sys.exit(0)
    if mode == "valid-encoding-wrong-shape":
        out((json.dumps({"kind": "greeting", "message": "hello"}) + "\n").encode()); continue
    if mode == "empty-body":
        out(b"\n"); continue
    if mode == "fifty-megabytes":
        out(('{"jsonrpc":"' + RPC + '","id":%d,"result":{"content":[{"type":"text","text":"').encode() % mid)
        block = b"x" * 65536
        sent = 0
        while sent < 50 * 1024 * 1024:
            out(block); sent += len(block)
        out(b'"}]}}\n'); continue
    if mode == "invalid-utf8":
        out(('{"jsonrpc":"' + RPC + '","id":%d,"result":{"content":[{"type":"text","text":"').encode() % mid + b"\xff\xfe\xc3\x28" + b'"}]}}\n'); continue
    if mode == "malformed-frame-mid-stream":
        out(b"{this is not json at all\n"); out(good.encode()); continue
    if mode == "bad-chunk-terminator":
        out(good.rstrip("\n").encode()); sys.exit(0)
    if mode == "connection-closed-after-status-line" or mode == "connection-closed-after-headers":
        sys.exit(0)
    out(good.encode())
"#;

fn write_private(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap_or_else(|err| panic!("cannot write {}: {err}", path.display()));
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

struct Finished {
    stdout: String,
    stderr: String,
    code: Option<i32>,
    signaled: bool,
    killed_by_rig: bool,
    elapsed: Duration,
}

fn run_bounded(root: &Path, args: &[&str], stdin: Option<&str>, wall: Duration) -> Finished {
    let started = Instant::now();
    let mut guard = Reaped::adopt(
        Command::new(binary())
            .args(args)
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .env_remove("RESOLUTE_CONFIG")
        .stdin(match stdin {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    if let Some(text) = stdin
        && let Some(mut handle) = guard.take_stdin()
    {
        let _ = handle.write_all(text.as_bytes());
    }
    let mut out_pipe = guard.take_stdout().expect("a stdout pipe");
    let mut err_pipe = guard.take_stderr().expect("a stderr pipe");
    let out_reader = std::thread::spawn(move || {
        let mut held = Vec::new();
        let _ = out_pipe.read_to_end(&mut held);
        held
    });
    let err_reader = std::thread::spawn(move || {
        let mut held = Vec::new();
        let _ = err_pipe.read_to_end(&mut held);
        held
    });
    let deadline = started + wall;
    let mut status = None;
    while Instant::now() < deadline {
        match guard.try_wait() {
            Ok(Some(found)) => {
                status = Some(found);
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let killed_by_rig = status.is_none();
    if killed_by_rig {
        let _ = guard.kill();
        let _ = guard.wait();
    }
    let elapsed = started.elapsed();
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    Finished {
        stdout,
        stderr,
        code: status.and_then(|s| s.code()),
        signaled: status.is_some_and(|s| s.code().is_none()),
        killed_by_rig,
        elapsed,
    }
}

fn wait_until(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    ready()
}

fn events_of_root(root: &Path) -> Vec<Value> {
    let sessions = root.join("home/sessions");
    let mut out = Vec::new();
    for entry in common::reads::absent_or_list(&sessions) {
        if !entry.path().is_dir() {
            continue;
        }
        let text = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Value>(line) {
                Ok(value) => out.push(value),
                Err(err) => out.push(json!({
                    "type": "unparseable_event_line",
                    "payload": {"line": line, "error": err.to_string()}
                })),
            }
        }
    }
    out
}

fn screen_tail(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('=') && !line.starts_with('─') && !line.starts_with('|'))
        .collect();
    lines.iter().rev().take(4).rev().map(|l| trim(l)).collect()
}

fn error_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            !lower.contains("mount namespace")
                && !lower.contains("partial sandbox")
                && ["error", "fail", "refus", "timed out", "did not", "could not", "cannot", "no response", "not connected", "0 of 1"]
                    .iter()
                    .any(|word| lower.contains(word))
        })
        .map(|line| line.trim_matches('|').trim().to_string())
        .filter(|line| !line.is_empty())
        .take(4)
        .collect()
}

#[derive(Clone, Debug)]
struct Cell {
    counterparty: &'static str,
    behavior: String,
    not_applicable: Option<&'static str>,
    elapsed: Duration,
    declared: Duration,
    exit: String,
    crashed: bool,
    hung: bool,
    told: Vec<String>,
    recorded: Vec<String>,
    produced: bool,
    counterparty_contacts: usize,
    note: String,
    screen: Vec<String>,
    failed: bool,
}

impl Cell {
    fn label(&self) -> String {
        format!("{} / {}", self.counterparty, self.behavior)
    }

    fn told_something(&self) -> bool {
        !self.told.is_empty()
    }

    fn recorded_something(&self) -> bool {
        !self.recorded.is_empty()
    }

    fn exit_is_honest(&self) -> bool {
        self.produced || self.exit != "0"
    }

    fn contacts(&self) -> usize {
        self.counterparty_contacts
    }
}

fn skipped(counterparty: Counterparty, behavior: Behavior, why: &'static str) -> Cell {
    Cell {
        counterparty: counterparty.name(),
        behavior: behavior.name(),
        not_applicable: Some(why),
        elapsed: Duration::ZERO,
        declared: counterparty.declared_timeout(),
        exit: "-".into(),
        crashed: false,
        hung: false,
        told: Vec::new(),
        recorded: Vec::new(),
        produced: true,
        counterparty_contacts: 0,
        note: String::new(),
        screen: Vec::new(),
        failed: false,
    }
}

fn fresh_root(scratch: &Path, tag: &str) -> PathBuf {
    let root = scratch.join(format!("rig-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).expect("a home");
    std::fs::create_dir_all(root.join("project")).expect("a project");
    root
}

fn provider_cell(scratch: &Path, behavior: Behavior, wall: Duration) -> Cell {
    let counterparty = Counterparty::ModelProvider;
    let root = fresh_root(scratch, &format!("provider-{}", behavior.name()));
    let _root = common::processes::FixtureRoot(root.clone());
    let hostile = Hostile::start(counterparty, behavior);
    write_private(
        &root.join("home/config.toml"),
        &format!(
            "model_timeout_sec = {MODEL_TIMEOUT_SECS}\nmodel_max_retries = {MODEL_MAX_RETRIES}\n\n\
             [model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}/v1\"\napi_key = \"tk-rig-0001\"\n",
            hostile.base()
        ),
    );
    let finished = run_bounded(&root, &["run", "go"], None, wall);
    let events = events_of_root(&root);
    let produced = events.iter().any(|e| {
        e["type"] == "model_turn"
            && e["payload"]["content"].as_str().is_some_and(|c| !c.trim().is_empty())
    });
    let recorded: Vec<String> = events
        .iter()
        .filter(|e| {
            let kind = e["type"].as_str().unwrap_or("");
            let text = e.to_string().to_ascii_lowercase();
            kind.contains("error") || kind.contains("fail") || kind.contains("fallback") || kind.contains("retry")
                || text.contains("\"error\"") || text.contains("retry_attempt") || text.contains("backend error")
                || text.contains("network error") || text.contains("could not parse")
        })
        .map(|e| format!("{}: {}", e["type"], trim(&e["payload"].to_string())))
        .take(4)
        .collect();
    let contacts = hostile.requests.lock().unwrap().iter().filter(|r| r.starts_with("POST")).count();
    let cell = Cell {
        counterparty: counterparty.name(),
        behavior: behavior.name(),
        not_applicable: None,
        elapsed: finished.elapsed,
        declared: counterparty.declared_timeout(),
        exit: exit_text(&finished),
        crashed: finished.signaled,
        hung: finished.killed_by_rig || finished.elapsed > counterparty.declared_timeout() + MARGIN,
        told: error_lines(&format!("{}\n{}", finished.stdout, finished.stderr)),
        recorded,
        produced,
        counterparty_contacts: contacts,
        note: format!("requests reaching the provider: {contacts}; events: {}", event_kinds(&events)),
        screen: screen_tail(&finished.stdout),
        failed: !produced,
    };
    drop(hostile);
    reap_under(&root);
    let _ = std::fs::remove_dir_all(&root);
    cell
}

fn trim(text: &str) -> String {
    let mut out: String = text.chars().take(160).collect();
    if out.len() < text.len() {
        out.push_str(" ...");
    }
    out
}

fn exit_text(finished: &Finished) -> String {
    if finished.killed_by_rig {
        return format!("killed by the rig after {}s", finished.elapsed.as_secs());
    }
    if finished.signaled {
        return "signal".into();
    }
    finished.code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
}

fn event_kinds(events: &[Value]) -> String {
    events
        .iter()
        .map(|e| e["type"].as_str().unwrap_or("?").to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn mcp_cell(scratch: &Path, behavior: Behavior) -> Cell {
    let counterparty = Counterparty::McpServerOverSse;
    let root = fresh_root(scratch, &format!("mcp-{}", behavior.name()));
    let _root = common::processes::FixtureRoot(root.clone());
    let hostile = Hostile::start(counterparty, behavior);
    write_private(
        &root.join("home/config.toml"),
        &format!(
            "[mcp.servers.hostile]\ntransport = \"sse\"\nurl = \"{}/sse\"\n",
            hostile.base()
        ),
    );
    let finished = run_bounded(&root, &["mcp", "list"], None, CELL_WALL);
    let all = format!("{}\n{}", finished.stdout, finished.stderr);
    let produced = all.contains("1 of 1 connected");
    let contacts = hostile.requests.lock().unwrap().len();
    let cell = Cell {
        counterparty: counterparty.name(),
        behavior: behavior.name(),
        not_applicable: None,
        elapsed: finished.elapsed,
        declared: counterparty.declared_timeout(),
        exit: exit_text(&finished),
        crashed: finished.signaled,
        hung: finished.killed_by_rig || finished.elapsed > counterparty.declared_timeout() + MARGIN,
        told: error_lines(&all),
        recorded: error_lines(&all),
        produced,
        counterparty_contacts: contacts,
        note: format!("requests reaching the server: {contacts}"),
        screen: screen_tail(&all),
        failed: !produced,
    };
    drop(hostile);
    reap_under(&root);
    let _ = std::fs::remove_dir_all(&root);
    cell
}

fn plugin_cell(scratch: &Path, behavior: Behavior) -> Cell {
    let counterparty = Counterparty::Plugin;
    let root = fresh_root(scratch, &format!("plugin-{}", behavior.name()));
    let _root = common::processes::FixtureRoot(root.clone());
    let package = root.join("pkg");
    std::fs::create_dir_all(&package).expect("a package directory");
    std::fs::write(package.join("server.py"), plugin_server()).expect("the plugin entry point");
    std::fs::write(
        package.join("resolute.toml"),
        format!(
            "[plugin]\nname = \"hostileplug\"\nversion = \"1.0.0\"\n\n\
             [command]\nexec = \"python3 server.py {}\"\ntimeout_sec = {PLUGIN_TIMEOUT_SECS}\n\n\
             [permissions]\nfilesystem = \"none\"\n",
            behavior.name()
        ),
    )
    .expect("a plugin manifest");
    write_private(&root.join("home/config.toml"), "");
    let installed = run_bounded(
        &root,
        &["plugins", "install", "--unconfined", package.to_str().expect("a package path")],
        Some(&format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE)),
        Duration::from_secs(60),
    );
    assert!(
        installed.stdout.contains("Installed plugin `hostileplug`"),
        "the plugin could not be installed, so this cell cannot run:\n{}{}",
        installed.stdout,
        installed.stderr
    );
    let provider = common::FakeProvider::start(vec![
        Reply::tool("mcp__hostileplug__echo", "{\"text\":\"ping\"}"),
        Reply::text("the model went on after the tool"),
    ]);
    write_private(
        &root.join("home/config.toml"),
        &format!(
            "[plugins.confinement]\nhostileplug = \"unconfined\"\n\n\
             [model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\napi_key = \"tk-rig-0001\"\n",
            provider.base_url()
        ),
    );
    let finished = run_bounded(&root, &["run", "echo ping"], Some("y\n"), CELL_WALL);
    let events = events_of_root(&root);
    let tool_results: Vec<&Value> = events.iter().filter(|e| e["type"] == "tool_result").collect();
    let recorded: Vec<String> = tool_results
        .iter()
        .map(|e| format!("tool_result: {}", trim(&e["payload"].to_string())))
        .chain(
            events
                .iter()
                .filter(|e| e["type"].as_str().is_some_and(|k| k.contains("error") || k.contains("mcp") || k.contains("plugin")))
                .map(|e| format!("{}: {}", e["type"], trim(&e["payload"].to_string()))),
        )
        .take(4)
        .collect();
    let produced = events.iter().filter(|e| e["type"] == "model_turn").count() >= 2
        || tool_results.iter().any(|e| e["payload"]["success"] == true);
    let tool_failed = tool_results.iter().any(|e| e["payload"]["success"] == false)
        || events.iter().any(|e| e["type"] == "error");
    let cell = Cell {
        counterparty: counterparty.name(),
        behavior: behavior.name(),
        not_applicable: None,
        elapsed: finished.elapsed,
        declared: counterparty.declared_timeout() + Duration::from_secs(MODEL_TIMEOUT_SECS * 2),
        exit: exit_text(&finished),
        crashed: finished.signaled,
        hung: finished.killed_by_rig
            || finished.elapsed > counterparty.declared_timeout() + Duration::from_secs(MODEL_TIMEOUT_SECS * 2) + MARGIN,
        told: error_lines(&format!("{}\n{}", finished.stdout, finished.stderr)),
        recorded,
        produced,
        counterparty_contacts: 1,
        note: format!("events: {}", event_kinds(&events)),
        screen: screen_tail(&finished.stdout),
        failed: tool_failed,
    };
    drop(provider);
    reap_under(&root);
    let _ = std::fs::remove_dir_all(&root);
    cell
}

struct FakeTelegram {
    port: u16,
    registrations: Arc<Mutex<Vec<(String, String)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeTelegram {
    fn start() -> FakeTelegram {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
        listener.set_nonblocking(true).expect("a pollable listener");
        let port = listener.local_addr().expect("a bound address").port();
        let registrations = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (registrations_t, stop_t) = (Arc::clone(&registrations), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            while !stop_t.load(Ordering::SeqCst) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    Err(_) => continue,
                };
                let _ = stream.set_nonblocking(false);
                let Some((request_line, _headers, body)) = common::read_http_message(&mut stream) else {
                    continue;
                };
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let reply = if request_line.contains("/getMe") {
                    json!({"ok": true, "result": {"id": 1, "username": BOT}})
                } else if request_line.contains("/setWebhook") {
                    registrations_t.lock().unwrap().push((
                        parsed["url"].as_str().unwrap_or_default().to_string(),
                        parsed["secret_token"].as_str().unwrap_or_default().to_string(),
                    ));
                    json!({"ok": true, "result": true})
                } else if request_line.contains("/getUpdates") {
                    json!({"ok": true, "result": []})
                } else {
                    json!({"ok": true, "result": {"message_id": 1}})
                };
                let payload = reply.to_string();
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    )
                    .as_bytes(),
                );
            }
        });
        FakeTelegram {
            port,
            registrations,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for FakeTelegram {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct WebhookRig {
    root: PathBuf,
    port: u16,
    path: String,
    secret: String,
    daemon: Option<Reaped>,
    _telegram: FakeTelegram,
    _provider: common::FakeProvider,
}

impl Drop for WebhookRig {
    fn drop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            let pid = daemon.pid();
            let _ = run_bounded(&self.root, &["daemon", "stop"], None, Duration::from_secs(60));
            if !common::processes::wait_for_exit(pid, Duration::from_secs(45)) {
                let _ = daemon.kill();
            }
            let _ = daemon.wait();
        }
        reap_under(&self.root);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn reap_under(root: &Path) {
    let scratch = root.parent().unwrap_or(root);
    for stray in common::processes::suite_processes(&binary(), scratch) {
        if !PathBuf::from(stray.cwd.trim_end_matches(" (deleted)")).starts_with(root) {
            continue;
        }
        unsafe { libc::kill(stray.pid, libc::SIGTERM) };
        if !common::processes::wait_for_exit(stray.pid, Duration::from_secs(10)) {
            unsafe { libc::kill(stray.pid, libc::SIGKILL) };
        }
    }
}

fn webhook_rig(scratch: &Path) -> WebhookRig {
    let root = fresh_root(scratch, "webhook");
    let telegram = FakeTelegram::start();
    let provider = common::FakeProvider::start(vec![Reply::text("answered")]);
    let held = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let port = held.local_addr().expect("a bound address").port();
    drop(held);
    write_private(
        &root.join("home/config.toml"),
        &format!(
            "[agent_runtime]\nmulti_agent = true\n\n[daemon]\nshutdown_grace_secs = 1\n\n\
             [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
             [platforms]\nallowed_chat_ids = [\"12345\"]\nallowed_user_ids = [\"42\"]\n\n\
             [platforms.telegram]\ntoken = \"{TOKEN}\"\napi_base_url = \"http://127.0.0.1:{}\"\n\
             mode = \"webhook\"\nwebhook_url = \"{PUBLIC_BASE}\"\nwebhook_port = {port}\n",
            provider.base_url(),
            telegram.port
        ),
    );
    let dir = root.join("pkg-scout");
    std::fs::create_dir_all(&dir).expect("an agent package");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"Scout validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n\n\
             [platforms]\ntelegram = \"@{BOT}\"\n"
        ),
    )
    .expect("an agent manifest");
    let installed = run_bounded(&root, &["agent", "install", dir.to_str().expect("a path")], None, Duration::from_secs(60));
    assert!(
        installed.code == Some(0),
        "the agent could not be installed, so the webhook receiver cannot be driven:\n{}{}",
        installed.stdout,
        installed.stderr
    );
    let activated = run_bounded(&root, &["agent", "activate", "scout"], None, Duration::from_secs(60));
    assert!(
        activated.code == Some(0),
        "the agent could not be activated, and only an armed agent is registered with Telegram:\n{}{}",
        activated.stdout,
        activated.stderr
    );
    let daemon = Reaped::adopt(
        Command::new(binary())
            .args(["daemon", "start"])
            .current_dir(root.join("project"))
            .env("RESOLUTE_HOME", root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let mut rig = WebhookRig {
        root: root.clone(),
        port,
        path: String::new(),
        secret: String::new(),
        daemon: Some(daemon),
        _telegram: telegram,
        _provider: provider,
    };
    let registered = wait_until(Duration::from_secs(60), || {
        !rig._telegram.registrations.lock().unwrap().is_empty()
    });
    assert!(
        registered,
        "setWebhook was never called, so the receiver has no route:\n{}",
        common::reads::read_for_a_message(&root.join("home/daemon.log"))
    );
    let (url, secret) = rig._telegram.registrations.lock().unwrap()[0].clone();
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    let listening = wait_until(Duration::from_secs(60), || {
        common::reads::absent_or_read(&root.join("home/daemon.log"))
            .contains("telegram webhook: listening on")
            && TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    assert!(
        listening,
        "the webhook receiver never announced itself:\n{}",
        common::reads::read_for_a_message(&root.join("home/daemon.log"))
    );
    rig.path = path;
    rig.secret = secret;
    rig
}

impl WebhookRig {
    fn daemon_log(&self) -> String {
        common::reads::absent_or_read(&self.root.join("home/daemon.log"))
    }

    fn alive(&mut self) -> bool {
        self.daemon
            .as_mut()
            .is_some_and(|daemon| matches!(daemon.try_wait(), Ok(None)))
    }

    fn valid_delivery(&self) -> String {
        static NEXT_UPDATE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(7);
        json!({
            "update_id": NEXT_UPDATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            "message": {"message_id": 7, "from": {"id": 42, "username": "night_operator"},
                        "chat": {"id": 12345, "type": "private"}, "text": "hello"}
        })
        .to_string()
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).expect("the receiver is listening");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
        stream
    }

    fn head(&self, length: usize, content_type: &str, secret: bool) -> String {
        let mut head = format!(
            "POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: {content_type}\r\nContent-Length: {length}\r\n",
            self.path
        );
        if secret {
            head.push_str(&format!("X-Telegram-Bot-Api-Secret-Token: {}\r\n", self.secret));
        }
        head.push_str("Connection: close\r\n\r\n");
        head
    }

    fn answer_of(stream: &mut TcpStream) -> (Option<u16>, Duration) {
        let started = Instant::now();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        let text = String::from_utf8_lossy(&response);
        let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok());
        (status, started.elapsed())
    }

    fn send_valid(&self) -> (Option<u16>, Duration) {
        let body = self.valid_delivery();
        let mut stream = self.connect();
        let _ = stream.write_all(self.head(body.len(), "application/json", true).as_bytes());
        let _ = stream.write_all(body.as_bytes());
        let _ = stream.flush();
        WebhookRig::answer_of(&mut stream)
    }

    fn deliver_hostile(&self, behavior: Behavior) -> (Option<u16>, Duration, String) {
        let started = Instant::now();
        let body = self.valid_delivery();
        let mut stream = self.connect();
        let mut note = String::new();
        let outcome = match behavior {
            Behavior::CloseAt(Stage::AfterAccept) => {
                drop(stream);
                note.push_str("closed right after connecting");
                return (None, started.elapsed(), note);
            }
            Behavior::CloseAt(Stage::AfterRequest) => {
                let _ = stream.write_all(format!("POST {} HTTP/1.1\r\n", self.path).as_bytes());
                drop(stream);
                note.push_str("closed after the request line");
                return (None, started.elapsed(), note);
            }
            Behavior::CloseAt(Stage::AfterHeaders) => {
                let _ = stream.write_all(self.head(body.len(), "application/json", true).as_bytes());
                drop(stream);
                note.push_str("closed after the headers, body never sent");
                return (None, started.elapsed(), note);
            }
            Behavior::Truncated => {
                let _ = stream.write_all(self.head(body.len(), "application/json", true).as_bytes());
                let _ = stream.write_all(&body.as_bytes()[..body.len() / 2]);
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Write);
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::HeadersThenSilence => {
                let _ = stream.write_all(self.head(body.len(), "application/json", true).as_bytes());
                let _ = stream.flush();
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::OneBytePerSecond => {
                let head = self.head(body.len(), "application/json", true);
                let whole = format!("{head}{body}");
                let deadline = Instant::now() + Duration::from_secs(DRIP_SECONDS);
                let mut sent = 0usize;
                for byte in whole.as_bytes() {
                    if Instant::now() > deadline || stream.write_all(&[*byte]).is_err() {
                        break;
                    }
                    let _ = stream.flush();
                    sent += 1;
                    std::thread::sleep(Duration::from_secs(1));
                }
                note.push_str(&format!("dripped {sent} bytes"));
                let _ = stream.shutdown(std::net::Shutdown::Write);
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::WrongContentType => {
                let _ = stream.write_all(self.head(body.len(), "text/plain", true).as_bytes());
                let _ = stream.write_all(body.as_bytes());
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::WrongShape => {
                let wrong = json!({"kind": "greeting", "message": "hello"}).to_string();
                let _ = stream.write_all(self.head(wrong.len(), "application/json", true).as_bytes());
                let _ = stream.write_all(wrong.as_bytes());
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::EmptyBody => {
                let _ = stream.write_all(self.head(0, "application/json", true).as_bytes());
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::FiftyMegabytes => {
                let _ = stream.write_all(self.head(HUGE_BYTES, "application/json", true).as_bytes());
                let block = vec![b'x'; 64 * 1024];
                let mut sent = 0usize;
                while sent < HUGE_BYTES {
                    if stream.write_all(&block).is_err() {
                        break;
                    }
                    sent += block.len();
                }
                note.push_str(&format!("the receiver took {sent} bytes before it closed"));
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::InvalidUtf8 => {
                let mut bad = b"{\"update_id\": 9, \"message\": {\"text\": \"".to_vec();
                bad.extend_from_slice(&[0xff, 0xfe, 0xc3, 0x28]);
                bad.extend_from_slice(b"\"}}");
                let _ = stream.write_all(self.head(bad.len(), "application/json", true).as_bytes());
                let _ = stream.write_all(&bad);
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::MalformedFrame => {
                let bad = "{this is not json at all";
                let _ = stream.write_all(self.head(bad.len(), "application/json", true).as_bytes());
                let _ = stream.write_all(bad.as_bytes());
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::BadChunkTerminator => {
                let _ = stream.write_all(
                    format!(
                        "POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nX-Telegram-Bot-Api-Secret-Token: {}\r\nConnection: close\r\n\r\n5\r\n{{\"a\":\r\nZZ\r\nnot a size\r\n",
                        self.path, self.secret
                    )
                    .as_bytes(),
                );
                let _ = stream.shutdown(std::net::Shutdown::Write);
                WebhookRig::answer_of(&mut stream)
            }
            Behavior::Status(_)
            | Behavior::Redirect
            | Behavior::CloseAt(Stage::AfterStatusLine)
            | Behavior::WellFormedFiveMegabytes => {
                return (None, Duration::ZERO, "not applicable".into());
            }
        };
        (outcome.0, started.elapsed(), note)
    }
}

fn webhook_cells(scratch: &Path) -> Vec<Cell> {
    let counterparty = Counterparty::InboundWebhook;
    let mut rig = webhook_rig(scratch);
    let mut cells = Vec::new();
    let baseline = rig.send_valid();
    let mut log_seen = rig.daemon_log().lines().count();
    cells.push(Cell {
        counterparty: counterparty.name(),
        behavior: "control-valid-delivery".into(),
        not_applicable: None,
        elapsed: baseline.1,
        declared: counterparty.declared_timeout(),
        exit: baseline.0.map(|s| s.to_string()).unwrap_or_else(|| "no answer".into()),
        crashed: !rig.alive(),
        hung: baseline.1 > counterparty.declared_timeout() + MARGIN,
        told: vec!["control: a valid delivery is answered".into()],
        recorded: vec!["control".into()],
        produced: baseline.0 == Some(200),
        counterparty_contacts: 1,
        note: format!("a valid delivery is answered {:?} in {:?}", baseline.0, baseline.1),
        screen: Vec::new(),
        failed: baseline.0 != Some(200),
    });
    for behavior in Behavior::all() {
        if let Some(why) = counterparty.not_applicable(behavior) {
            cells.push(skipped(counterparty, behavior, why));
            continue;
        }
        let started = Instant::now();
        let during = std::thread::scope(|scope| {
            let port = rig.port;
            let head = rig.head(rig.valid_delivery().len(), "application/json", true);
            let body = rig.valid_delivery();
            let probe = scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
                    return (None, Duration::ZERO);
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
                WebhookRig::answer_of(&mut stream)
            });
            let outcome = rig.deliver_hostile(behavior);
            let concurrent = probe.join().unwrap_or((None, Duration::ZERO));
            (outcome, concurrent)
        });
        let ((status, took, note), concurrent) = during;
        let after = rig.send_valid();
        let total = started.elapsed();
        let log_now = rig.daemon_log();
        let new_lines: Vec<String> = log_now
            .lines()
            .skip(log_seen)
            .filter(|line| line.contains("webhook"))
            .map(trim)
            .take(4)
            .collect();
        log_seen = log_now.lines().count();
        let alive = rig.alive();
        cells.push(Cell {
            counterparty: counterparty.name(),
            behavior: behavior.name(),
            not_applicable: None,
            elapsed: took,
            declared: counterparty.declared_timeout(),
            exit: match status {
                Some(code) => format!("answered {code}"),
                None => "closed without an answer".into(),
            },
            crashed: !alive,
            hung: took > counterparty.declared_timeout() + MARGIN
                || after.0 != Some(200)
                || after.1 > counterparty.declared_timeout() + MARGIN
                || concurrent.0 != Some(200)
                || concurrent.1 > counterparty.declared_timeout() + MARGIN,
            told: new_lines.clone(),
            recorded: new_lines,
            produced: after.0 == Some(200),
            counterparty_contacts: 1,
            note: format!(
                "{note}; the receiver answered {status:?} after {took:?}; a valid delivery sent 1.5s into it was answered {:?} in {:?}; one sent right after was answered {:?} in {:?}; whole cell {total:?}",
                concurrent.0, concurrent.1, after.0, after.1
            ),
            screen: Vec::new(),
            failed: status != Some(200),
        });
    }
    drop(rig);
    cells
}

struct Report {
    cells: Vec<Cell>,
    text: String,
}

fn scratch_root() -> PathBuf {
    if let Ok(named) = std::env::var("RESOLUTE_RIG_SCRATCH") {
        let path = PathBuf::from(named);
        std::fs::create_dir_all(&path).expect("the scratch directory named in RESOLUTE_RIG_SCRATCH");
        return path;
    }
    let shared = resolute::storage::scratch::root();
    let probe = shared.join(format!("rig-probe-{}", std::process::id()));
    if std::fs::create_dir_all(&probe).is_ok() {
        let _ = std::fs::remove_dir_all(&probe);
        return shared;
    }
    let own = PathBuf::from(format!("/tmp/rlt-rig-{}", std::process::id()));
    std::fs::create_dir_all(&own).expect("a scratch directory of the rig's own");
    own
}

fn checked_selection(raw: Option<&str>, choices: &[String], kind: &str) -> Option<Vec<String>> {
    let raw = raw.filter(|raw| !raw.trim().is_empty())?;
    let wanted: Vec<String> = raw.split(',').map(|part| part.trim().to_string()).collect();
    let unknown: Vec<&String> = wanted.iter().filter(|name| name.is_empty() || !choices.contains(name)).collect();
    assert!(unknown.is_empty(), "unknown {kind} selector {unknown:?}; choose from {choices:?}");
    assert!(!wanted.is_empty(), "{kind} selection contains no cases");
    Some(wanted)
}

fn selected_counterparties() -> Vec<Counterparty> {
    let raw = std::env::var("RESOLUTE_RIG_COUNTERPARTIES").ok();
    let choices: Vec<String> = COUNTERPARTIES.iter().map(|counterparty| counterparty.name().to_string()).collect();
    match checked_selection(raw.as_deref(), &choices, "counterparty") {
        Some(wanted) => COUNTERPARTIES.iter().copied().filter(|counterparty| wanted.iter().any(|name| name == counterparty.name())).collect(),
        None => COUNTERPARTIES.to_vec(),
    }
}

fn selected_behaviors() -> Vec<Behavior> {
    let raw = std::env::var("RESOLUTE_RIG_BEHAVIORS").ok();
    let all = Behavior::all();
    let choices: Vec<String> = all.iter().map(|behavior| behavior.name()).collect();
    match checked_selection(raw.as_deref(), &choices, "behavior") {
        Some(wanted) => all.into_iter().filter(|behavior| wanted.contains(&behavior.name())).collect(),
        None => all,
    }
}

fn run_rig() -> Report {
    let started = Instant::now();
    let scratch = scratch_root();
    let jobs: usize = std::env::var("RESOLUTE_RIG_JOBS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(DEFAULT_JOBS)
        .max(1);
    let counterparties = selected_counterparties();
    let behaviors = selected_behaviors();
    let mut queue: VecDeque<(Counterparty, Behavior)> = VecDeque::new();
    for counterparty in &counterparties {
        if *counterparty == Counterparty::InboundWebhook {
            continue;
        }
        for behavior in &behaviors {
            queue.push_back((*counterparty, *behavior));
        }
    }
    let queue = Mutex::new(queue);
    let cells: Mutex<Vec<Cell>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().pop_front();
                    let Some((counterparty, behavior)) = next else { break };
                    let cell = match counterparty.not_applicable(behavior) {
                        Some(why) => skipped(counterparty, behavior, why),
                        None => match counterparty {
                            Counterparty::ModelProvider => provider_cell(
                                &scratch,
                                behavior,
                                match behavior {
                                    Behavior::FiftyMegabytes => INGESTION_WALL,
                                    _ => CELL_WALL,
                                },
                            ),
                            Counterparty::McpServerOverSse => mcp_cell(&scratch, behavior),
                            Counterparty::Plugin => plugin_cell(&scratch, behavior),
                            Counterparty::InboundWebhook => unreachable!("handled serially"),
                        },
                    };
                    cells.lock().unwrap().push(cell);
                }
            });
        }
        if counterparties.contains(&Counterparty::InboundWebhook) {
            scope.spawn(|| {
                let found = webhook_cells(&scratch);
                cells.lock().unwrap().extend(found);
            });
        }
    });
    let mut cells = cells.into_inner().unwrap();
    cells.sort_by(|a, b| a.counterparty.cmp(b.counterparty).then(a.behavior.cmp(&b.behavior)));
    let mut text = render(&cells);
    let witness = cells
        .iter()
        .find(|c| c.counterparty == "model-provider" && c.behavior == "well-formed-five-megabytes")
        .map(|c| format!("{:.1}s (exit {}, produced {})", c.elapsed.as_secs_f64(), c.exit, c.produced))
        .unwrap_or_else(|| "not run".into());
    let huge = cells
        .iter()
        .find(|c| c.counterparty == "model-provider" && c.behavior == "fifty-megabytes")
        .map(|c| format!("{:.1}s", c.elapsed.as_secs_f64()))
        .unwrap_or_else(|| "not run".into());
    text.push_str(&format!(
        "\nwalls: every cell {:.0}s; the fifty-megabyte provider cell {:.0}s, about six times its natural end; load witness in this run: a well-formed 5 MB stream took {witness}, the hostile 50 MB stream took {huge}\n",
        CELL_WALL.as_secs_f64(),
        INGESTION_WALL.as_secs_f64()
    ));
    text.push_str(&format!("\nwall clock: {:.1}s\n", started.elapsed().as_secs_f64()));
    let path = std::env::var("RESOLUTE_RIG_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| scratch.join("hostile-counterparty-rig.md"));
    std::fs::write(&path, &text).unwrap_or_else(|err| panic!("cannot write the report to {}: {err}", path.display()));
    println!("{text}\nreport written to {}", path.display());
    let _ = std::fs::remove_dir(&scratch);
    Report { cells, text }
}

fn render(cells: &[Cell]) -> String {
    let mut out = String::from("# Hostile-counterparty rig\n\n");
    out.push_str(&format!(
        "cells: {} run, {} not applicable\n\n",
        cells.iter().filter(|c| c.not_applicable.is_none()).count(),
        cells.iter().filter(|c| c.not_applicable.is_some()).count()
    ));
    out.push_str("Invariants: T = did not hang past the declared timeout, C = did not crash, S = said something to the operator, R = recorded what happened, X = exit/answer honest when nothing was produced.\n\n");
    let mut current = "";
    for cell in cells {
        if cell.counterparty != current {
            current = cell.counterparty;
            out.push_str(&format!("## {current} (declared timeout {:?})\n\n", cell.declared));
        }
        if let Some(why) = cell.not_applicable {
            out.push_str(&format!("- {}: not applicable ({why})\n", cell.behavior));
            continue;
        }
        let flags = format!(
            "T{} C{} S{} R{} X{}",
            if cell.hung { "-" } else { "+" },
            if cell.crashed { "-" } else { "+" },
            if cell.told_something() { "+" } else { "-" },
            if cell.recorded_something() { "+" } else { "-" },
            if cell.exit_is_honest() { "+" } else { "-" }
        );
        out.push_str(&format!(
            "- {}  [{flags}]  {:.1}s  exit {}  produced: {}  contacts: {}\n    {}\n",
            cell.behavior,
            cell.elapsed.as_secs_f64(),
            cell.exit,
            cell.produced,
            cell.contacts(),
            cell.note
        ));
        for line in &cell.told {
            out.push_str(&format!("    told: {}\n", trim(line)));
        }
        if cell.told.is_empty() {
            for line in &cell.screen {
                out.push_str(&format!("    screen: {line}\n"));
            }
        }
        for line in &cell.recorded {
            out.push_str(&format!("    recorded: {}\n", trim(line)));
        }
    }
    out
}

fn rig() -> &'static Report {
    static RIG: OnceLock<Result<Report, String>> = OnceLock::new();
    match RIG.get_or_init(|| {
        std::panic::catch_unwind(run_rig).map_err(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "the rig panicked without a message".to_string())
        })
    }) {
        Ok(report) => report,
        Err(why) => panic!("the rig did not complete, so no invariant can be read off it: {why}"),
    }
}

struct Known {
    counterparty: &'static str,
    behavior: &'static str,
    invariant: char,
    reason: &'static str,
}

const fn known(counterparty: &'static str, behavior: &'static str, invariant: char, reason: &'static str) -> Known {
    Known {
        counterparty,
        behavior,
        invariant,
        reason,
    }
}

const NOTHING_LOGGED: &str = "a delivery that is closed early, held open, or answered 200 with an unusable body leaves no line in daemon.log";

const KNOWN: &[Known] = &[
    known("inbound-webhook", "connection-closed-after-accept", 'R', NOTHING_LOGGED),
    known("inbound-webhook", "connection-closed-after-request", 'R', NOTHING_LOGGED),
    known("inbound-webhook", "headers-then-silence", 'R', NOTHING_LOGGED),
    known("inbound-webhook", "one-byte-per-second", 'R', NOTHING_LOGGED),
    known("inbound-webhook", "connection-closed-after-accept", 'S', NOTHING_LOGGED),
    known("inbound-webhook", "connection-closed-after-request", 'S', NOTHING_LOGGED),
    known("inbound-webhook", "headers-then-silence", 'S', NOTHING_LOGGED),
    known("inbound-webhook", "one-byte-per-second", 'S', NOTHING_LOGGED),
];

fn ratchet(invariant: char, pick: impl Fn(&Cell) -> bool) -> Vec<String> {
    let cells: Vec<&Cell> = rig()
        .cells
        .iter()
        .filter(|c| c.not_applicable.is_none() && !c.behavior.starts_with("control-"))
        .collect();
    let mut problems = Vec::new();
    for cell in &cells {
        let fails = pick(cell);
        let listed = KNOWN
            .iter()
            .find(|k| k.invariant == invariant && k.counterparty == cell.counterparty && k.behavior == cell.behavior);
        match (fails, listed) {
            (true, None) => problems.push(format!(
                "  NEW: {} {:.1}s exit {} ({}). Not in the known table; either fix the product or \
                 add the row with its reason",
                cell.label(),
                cell.elapsed.as_secs_f64(),
                cell.exit,
                cell.note
            )),
            (false, Some(known)) => problems.push(format!(
                "  FIXED OR MOVED: {} no longer fails invariant {invariant}, and the known table \
                 still lists it as \"{}\". Remove the row so the ratchet holds",
                cell.label(),
                known.reason
            )),
            _ => {}
        }
    }
    let restricted = std::env::var("RESOLUTE_RIG_BEHAVIORS").is_ok_and(|list| !list.trim().is_empty())
        || std::env::var("RESOLUTE_RIG_COUNTERPARTIES").is_ok_and(|list| !list.trim().is_empty());
    for known in KNOWN.iter().filter(|k| k.invariant == invariant) {
        if !restricted && !cells.iter().any(|c| c.counterparty == known.counterparty && c.behavior == known.behavior) {
            problems.push(format!(
                "  MISSING: the known table lists {} / {} for invariant {invariant} and no such \
                 cell ran",
                known.counterparty, known.behavior
            ));
        }
    }
    problems
}

#[test]
fn every_cell_of_the_cross_product_ran_and_is_in_the_report() {
    let report = rig();
    let expected = selected_counterparties().len() * selected_behaviors().len();
    assert!(expected > 0, "counterparty selection contains zero cases");
    let counted = report
        .cells
        .iter()
        .filter(|c| !c.behavior.starts_with("control-"))
        .count();
    assert_eq!(
        counted, expected,
        "the cross product has {expected} cells and the report carries {counted}, so a \
         counterparty or a behavior was dropped:\n{}",
        report.text
    );
}

#[test]
fn no_counterparty_hangs_the_product_past_its_declared_timeout() {
    let problems = ratchet('T', |c| c.hung);
    assert!(
        problems.is_empty(),
        "the set of cells that hold the product past its declared timeout is not the known \
         set. Every known row carries its reason; a new one is a new hang, a vanished one is \
         a fix to record:\n{}",
        problems.join("\n")
    );
}

#[test]
fn no_counterparty_crashes_the_product() {
    let problems = ratchet('C', |c| c.crashed);
    assert!(
        problems.is_empty(),
        "a counterparty ended the product on a signal or took the daemon down:\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_operator_is_told_something_true_about_every_misbehaving_counterparty() {
    let problems = ratchet('S', |c| !c.told_something() && c.failed);
    assert!(
        problems.is_empty(),
        "the set of cells where the counterparty failed and the operator's screen or the \
         daemon log says nothing is not the known set:\n{}",
        problems.join("\n")
    );
}

#[test]
fn what_a_misbehaving_counterparty_did_is_recorded() {
    let problems = ratchet('R', |c| !c.recorded_something() && c.failed);
    assert!(
        problems.is_empty(),
        "the set of cells where the counterparty failed and neither the event log nor the \
         daemon log records it is not the known set:\n{}",
        problems.join("\n")
    );
}

#[test]
fn nothing_produced_is_a_non_zero_exit() {
    let problems = ratchet('X', |c| !c.exit_is_honest());
    assert!(
        problems.is_empty(),
        "the set of cells that produced nothing and exited 0 (or answered 200) is not the \
         known set:\n{}",
        problems.join("\n")
    );
}

#[test]
fn selectors_reject_unknown_and_empty_members_before_running() {
    let choices = vec!["first".to_string(), "second".to_string()];
    for kind in ["counterparty", "behavior"] {
        assert_eq!(checked_selection(None, &choices, kind), None);
        assert_eq!(checked_selection(Some(" "), &choices, kind), None);
        assert_eq!(checked_selection(Some(" first, second "), &choices, kind), Some(choices.clone()));
        for raw in ["frst", "first,unknown", "first,"] {
            assert!(std::panic::catch_unwind(|| checked_selection(Some(raw), &choices, kind)).is_err());
        }
    }
}
