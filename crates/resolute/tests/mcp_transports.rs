#[path = "common/terminal.rs"]
mod operator_terminal;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "common/ports.rs"]
mod ports;
#[path = "common/processes.rs"]
mod process_guard;
use ports::{Held, announced_both, announced_on};
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
    reserved: std::cell::RefCell<Held>,
    sse_port: std::cell::Cell<u16>,
    ws_port: std::cell::Cell<u16>,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let reserved = Held::take(2);
        let (sse_port, ws_port) = (reserved.ports()[0], reserved.ports()[1]);
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-mcpnet-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n\n\
             [mcp_server]\nenabled = true\n\
             transports = [\"unix\", \"sse\", \"websocket\"]\n\
             sse_port = 0\nwebsocket_port = 0\n\
             allowed_origins = [\"https://app.example.com\"]\n",
        )
        .unwrap();
        let fixture = Fixture {
            root,
            reserved: std::cell::RefCell::new(reserved),
            sse_port: std::cell::Cell::new(sse_port),
            ws_port: std::cell::Cell::new(ws_port),
        };
        fixture.write_ports();
        fixture
    }

    fn write_ports(&self) {
        let config = self.home().join("config.toml");
        let body = std::fs::read_to_string(&config).expect("the config is unreadable");
        let mut out = String::with_capacity(body.len());
        let mut rewritten: Vec<&str> = Vec::new();
        for line in body.lines() {
            if line.starts_with("sse_port = ") {
                out.push_str(&format!("sse_port = {}", self.sse_port.get()));
                rewritten.push("sse_port");
            } else if line.starts_with("websocket_port = ") {
                out.push_str(&format!("websocket_port = {}", self.ws_port.get()));
                rewritten.push("websocket_port");
            } else {
                out.push_str(line);
            }
            out.push('\n');
        }
        rewritten.sort_unstable();
        assert_eq!(
            rewritten,
            ["sse_port", "websocket_port"],
            "the config carries {rewritten:?} of the two port lines this fixture rewrites, \
             so the daemon would be started on ports it was never given:\n{body}"
        );
        std::fs::write(&config, out).expect("the config is unwritable");
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn cli(&self, args: &[&str]) -> (String, String, bool) {
        self.cli_with_stdin(args, std::process::Stdio::null())
    }

    fn cli_at_terminal(&self, args: &[&str]) -> (String, String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.cli_with_stdin(args, std::process::Stdio::from(follower))
    }

    fn cli_with_stdin(&self, args: &[&str], stdin: std::process::Stdio) -> (String, String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin)
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            out.status.success(),
        )
    }

    fn attempt(&self, attempt: usize, budget: Duration) -> Result<Owned, String> {
        let socket = self.home().join("resolute.sock");
        if attempt > 0 {
            let fresh = Held::take(2);
            self.sse_port.set(fresh.ports()[0]);
            self.ws_port.set(fresh.ports()[1]);
            *self.reserved.borrow_mut() = fresh;
            self.write_ports();
        }
        let _ = std::fs::remove_file(&socket);
        assert!(
            !socket.exists(),
            "a socket at {} could not be removed, and this start would read it as a \
             daemon that had already come up",
            socket.display()
        );
        let noise = self.root.join(format!("daemon-{attempt}.err"));
        let spoken = std::fs::File::create(&noise)
            .expect("the capture file for the daemon's error stream is unwritable");
        self.reserved.borrow_mut().release();
        let daemon = Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(spoken))
                .spawn()
                .expect("the daemon did not start"),
        );
        let deadline = Instant::now() + budget;
        let up = reached_by(deadline, || socket.exists());
        let mut listening = Ok(false);
        while up && Instant::now() < deadline {
            listening =
                announced_both(&noise, self.sse_port.get(), self.ws_port.get()).map(|announced| {
                    announced && tcp_open(self.sse_port.get()) && tcp_open(self.ws_port.get())
                });
            match listening {
                Ok(false) => std::thread::sleep(Duration::from_millis(100)),
                _ => break,
            }
        }
        if listening == Ok(true) {
            return Ok(daemon);
        }
        daemon.kill_hard();
        let asked = format!(
            "asked for {} and {}",
            self.sse_port.get(),
            self.ws_port.get()
        );
        if let Err(why) = listening {
            return Err(format!("{asked}, and {why}"));
        }
        Err(format!(
            "{asked}, the socket {}, and the daemon said: {}",
            match up {
                true => "appeared",
                false => "never appeared",
            },
            match ports::read_noise(&noise) {
                Ok(words) => match words.trim() {
                    "" => "nothing".to_string(),
                    said => said.to_string(),
                },
                Err(why) => why,
            }
        ))
    }

    fn start_daemon(&self) -> Owned {
        let mut said = Vec::new();
        for attempt in 0..PORT_ATTEMPTS {
            match self.attempt(attempt, ATTEMPT_BUDGET) {
                Ok(daemon) => return daemon,
                Err(why) => said.push(why),
            }
        }
        panic!(
            "no daemon this test started listened on the ports it was given, across {} \
             sets of them:\n  {}",
            said.len(),
            said.join("\n  ")
        );
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn token(&self) -> String {
        let (stdout, stderr, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {stderr}");
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {stdout:?}"))
            .to_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const PORT_ATTEMPTS: usize = 4;
const ATTEMPT_BUDGET: Duration = Duration::from_secs(30);

fn reached_by<F: Fn() -> bool>(deadline: Instant, predicate: F) -> bool {
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    predicate()
}

fn tcp_open(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

fn initialize(token: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"token": token, "client": "transport-test"}
    })
    .to_string()
}

fn websocket(port: u16, origin: Option<&str>) -> Result<tungstenite::WebSocket<TcpStream>, String> {
    let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("connect: {e}"))?;
    let mut request = tungstenite::http::Request::builder()
        .uri(format!("ws://127.0.0.1:{port}/"))
        .header("Host", format!("127.0.0.1:{port}"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        );
    if let Some(origin) = origin {
        request = request.header("Origin", origin);
    }
    let request = request.body(()).map_err(|e| format!("request: {e}"))?;
    let (socket, _response) =
        tungstenite::client::client(request, stream).map_err(|e| format!("handshake: {e}"))?;
    Ok(socket)
}

#[test]
fn gate_an_announcement_counts_only_for_the_address_and_port_it_names() {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-mcpnet-announce-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let noise = root.join("said.err");
    std::fs::write(
        &noise,
        "[info] MCP server listening for SSE/HTTP on 127.0.0.1:40000 ready\n\
         [info] MCP server listening for WebSocket on 127.0.0.2:40001 ready\n\
         [info] MCP server listening for SSE/HTTP on port 40002 ready\n\
         [info] telegram webhook: listening on 127.0.0.1:40003\n\
         [info] MCP server listening for WebSocket on 127.0.0.1:40004 ready\n\
         [info] MCP server listening for SSE/HTTP on 127.0.0.1:400060 and \
         127.0.0.1:40006 ready\n",
    )
    .unwrap();

    assert!(
        announced_on(&noise, 40000).expect("the fixture log is readable"),
        "a port the daemon announced on the loopback address is not counted"
    );
    assert!(
        !announced_on(&noise, 4000).expect("the fixture log is readable"),
        "40000 was read as an announcement for 4000, so a port whose digits sit inside \
         another's counts as announced"
    );
    assert!(
        !announced_on(&noise, 40002).expect("the fixture log is readable"),
        "a port named with no address at all is counted as announced"
    );
    assert!(
        !announced_on(&noise, 40001).expect("the fixture log is readable"),
        "an announcement on a different address is counted for this one"
    );
    assert!(
        !announced_on(&noise, 40003).expect("the fixture log is readable"),
        "a line that is not this server's own announcement is counted for the port it \
         names"
    );
    assert!(
        announced_both(&noise, 40000, 40004).expect("the fixture log is readable"),
        "a pair whose ports the daemon both announced is not counted as taken"
    );
    assert!(
        !announced_both(&noise, 40000, 40005).expect("the fixture log is readable"),
        "a pair counts as taken while the second of its ports was never announced"
    );
    assert!(
        !announced_both(&noise, 40005, 40000).expect("the fixture log is readable"),
        "a pair counts as taken while the first of its ports was never announced"
    );
    assert!(
        announced_on(&noise, 40006).expect("the fixture log is readable"),
        "a port named twice on one line is not counted, because only the first place \
         its digits appear is read"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn gate_a_transport_port_answering_is_not_proof_that_this_daemon_took_it() {
    let fixture = Fixture::new("mcpnetheld");
    let holding = Held::take(2);
    fixture.sse_port.set(holding.ports()[0]);
    fixture.ws_port.set(holding.ports()[1]);
    fixture.write_ports();

    let refused = fixture.attempt(0, ATTEMPT_BUDGET).err().expect(
        "a connection to ports this test is listening on was taken as proof that \
                 the daemon had bound them",
    );
    assert!(
        refused.contains("the socket appeared"),
        "the daemon did not reach its socket inside the budget, so nothing here is \
         evidence about the announcement: {refused}"
    );
    assert!(
        refused.contains(&format!(
            "cannot bind the SSE/HTTP transport on port {}",
            holding.ports()[0]
        )),
        "the refusal does not carry the daemon's own words about the port it could not \
         take, so the fixture's own preamble is the only thing naming it: {refused}"
    );
    assert!(
        refused.contains("in use"),
        "the refusal does not carry what the daemon said about the ports it could not \
         take, so a transport that never bound is indistinguishable from one that was \
         merely slow: {refused}"
    );
    drop(holding);
}

#[test]
fn gate_a_second_attempt_starts_the_daemon_on_the_pair_it_reserved_for_it() {
    let fixture = Fixture::new("mcpnetretry");
    let holding = Held::take(2);
    fixture.sse_port.set(holding.ports()[0]);
    fixture.ws_port.set(holding.ports()[1]);
    fixture.write_ports();

    let refused = fixture
        .attempt(0, ATTEMPT_BUDGET)
        .err()
        .expect("a daemon came up on a pair of ports this test never let go of");
    assert!(
        refused.contains("the socket appeared"),
        "the first attempt's daemon never reached its socket inside its budget, so its \
         refusal is not evidence that the pair it was given was held against it: \
         {refused}"
    );
    assert!(
        refused.contains(&format!(
            "cannot bind the SSE/HTTP transport on port {}",
            holding.ports()[0]
        )),
        "the first attempt's refusal does not carry the daemon's own words about the \
         port it could not take, so it may have failed for a reason this gate does not \
         test: {refused}"
    );

    let daemon = fixture.attempt(1, ATTEMPT_BUDGET).unwrap_or_else(|why| {
        panic!(
            "a second attempt did not come up on a pair of its \
                                      own while the first pair is still held: {why}"
        )
    });
    fixture.stop_daemon(daemon);
    drop(holding);
}

#[test]
fn gate_a_start_whose_first_pair_is_held_retries_onto_one_it_can_take() {
    let fixture = Fixture::new("mcpnetstart");
    let holding = Held::take(2);
    fixture.sse_port.set(holding.ports()[0]);
    fixture.ws_port.set(holding.ports()[1]);
    fixture.write_ports();

    let daemon = fixture.start_daemon();
    assert!(
        fixture.root.join("daemon-0.err").exists(),
        "the start never made a first attempt on the pair it was given, so nothing here \
         is evidence that it retried onto another"
    );
    assert!(
        !holding.ports().contains(&fixture.sse_port.get()),
        "the start came up on {}, which is a port this test never let go of",
        fixture.sse_port.get()
    );
    fixture.stop_daemon(daemon);
    drop(holding);
}

#[test]
fn gate_a_start_given_no_time_reports_that_the_socket_never_appeared() {
    let fixture = Fixture::new("mcpnetnotime");
    let refused = fixture
        .attempt(0, Duration::ZERO)
        .err()
        .expect("a daemon reached its socket and both its ports with no time to do it");
    assert!(
        refused.contains("the socket never appeared"),
        "a start given no time to reach its socket is not reported as one that never \
         reached it: {refused}"
    );
}

#[test]
#[should_panic(expected = "of the two port lines this fixture rewrites")]
fn gate_a_config_missing_a_port_line_is_refused_rather_than_written() {
    let fixture = Fixture::new("mcpnetnokey");
    let config = fixture.home().join("config.toml");
    let body = std::fs::read_to_string(&config).expect("the config is unreadable");
    let without: String = body
        .lines()
        .filter(|line| !line.starts_with("websocket_port = "))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&config, without).expect("the config is unwritable");
    fixture.write_ports();
}

#[test]
fn gate_a_fixture_hands_the_daemon_the_pair_it_reserved() {
    let fixture = Fixture::new("mcpnetconfig");
    let body = std::fs::read_to_string(fixture.home().join("config.toml"))
        .expect("the config is unreadable");
    let names = |key: &str, port: u16| body.lines().any(|line| line == format!("{key} = {port}"));
    assert_eq!(
        fixture.reserved.borrow().ports(),
        [fixture.sse_port.get(), fixture.ws_port.get()],
        "the fixture recorded a pair it is not the one holding, so what it writes into \
         the config is a pair nothing reserved"
    );
    assert!(
        names("sse_port", fixture.sse_port.get()) && names("websocket_port", fixture.ws_port.get()),
        "the config does not name the pair this fixture is holding, so it still carries \
         the placeholder, which is not a port the daemon can bind, and the ports the \
         test waits for would be ports nobody is listening on:\n{body}"
    );
}

#[test]
fn a_websocket_client_speaks_json_rpc_in_text_frames() {
    let fixture = Fixture::new("ws");
    let token = fixture.token();
    let daemon = fixture.start_daemon();

    let mut socket = websocket(fixture.ws_port.get(), Some("https://app.example.com"))
        .expect("the handshake did not complete");

    socket
        .send(tungstenite::Message::Text(initialize(&token).into()))
        .expect("send");
    let reply = socket.read().expect("read");
    let text = match reply {
        tungstenite::Message::Text(text) => text.to_string(),
        other => panic!("expected a text frame, got {other:?}"),
    };
    let value: Value = serde_json::from_str(&text).expect("valid JSON-RPC");
    assert_eq!(value["jsonrpc"], json!("2.0"));
    assert_eq!(value["id"], json!(1));
    assert!(
        value.get("error").is_none(),
        "initialize was refused: {value}"
    );

    socket
        .send(tungstenite::Message::Text(
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})
                .to_string()
                .into(),
        ))
        .expect("send");
    let listed = match socket.read().expect("read") {
        tungstenite::Message::Text(text) => serde_json::from_str::<Value>(&text).expect("JSON"),
        other => panic!("expected a text frame, got {other:?}"),
    };
    assert_eq!(listed["id"], json!(2));
    assert!(
        listed["result"]["tools"]
            .as_array()
            .is_some_and(|t| !t.is_empty()),
        "no tools came back: {listed}"
    );

    let _ = socket.close(None);
    fixture.stop_daemon(daemon);
}

#[test]
fn a_websocket_request_over_the_rate_limit_is_answered_under_its_own_id() {
    let fixture = Fixture::new("ws-rate");
    let config = fixture.home().join("config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("rate_limit_per_client = 1\n");
    std::fs::write(&config, text).unwrap();
    let token = fixture.token();
    let daemon = fixture.start_daemon();
    let mut socket = websocket(fixture.ws_port.get(), Some("https://app.example.com")).expect("the handshake did not complete");
    socket.send(tungstenite::Message::Text(initialize(&token).into())).expect("send");
    let _ = socket.read().expect("read");
    for id in 2..=8 {
        socket.send(tungstenite::Message::Text(json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}).to_string().into())).expect("send");
    }
    let mut answers = Vec::new();
    while answers.len() < 7 {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => answers.push(serde_json::from_str::<Value>(&text).expect("JSON")),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = socket.close(None);
    fixture.stop_daemon(daemon);
    let limited: Vec<&Value> = answers.iter().filter(|answer| answer["error"]["code"] == json!(-32001)).collect();
    assert!(!limited.is_empty(), "the control failed: seven requests in a burst against a limit of one a second were all served: {answers:?}");
    assert!(limited.iter().all(|answer| answer["id"].as_i64().is_some_and(|id| (2..=8).contains(&id))), "a request refused for the rate limit was answered under no id, so its caller waits forever: {limited:?}");
}

#[test]
fn a_websocket_from_an_unlisted_origin_never_gets_a_connection() {
    let fixture = Fixture::new("ws-origin");
    let daemon = fixture.start_daemon();

    let refused = websocket(fixture.ws_port.get(), Some("https://evil.example"));
    assert!(refused.is_err(), "an unlisted origin completed a handshake");

    let allowed = websocket(fixture.ws_port.get(), None);
    assert!(
        allowed.is_ok(),
        "a non-browser client was refused: {allowed:?}"
    );

    fixture.stop_daemon(daemon);
}

fn open_sse(port: u16, origin: Option<&str>) -> (BufReader<TcpStream>, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut request =
        format!("GET /sse HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n");
    if let Some(origin) = origin {
        request.push_str(&format!("Origin: {origin}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).expect("write");
    stream.flush().expect("flush");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("timeout");

    let mut reader = BufReader::new(stream);
    let endpoint;
    let mut saw_event_stream = false;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).expect("read");
        assert!(read > 0, "the stream closed before naming an endpoint");
        if line.to_ascii_lowercase().contains("text/event-stream") {
            saw_event_stream = true;
        }
        if let Some(rest) = line.strip_prefix("data: ")
            && rest.trim().starts_with('/')
        {
            endpoint = rest.trim().to_string();
            break;
        }
    }
    assert!(saw_event_stream, "the response was not an event stream");
    (reader, endpoint)
}

#[test]
fn an_sse_client_posts_its_request_and_reads_the_answer_off_the_stream() {
    let fixture = Fixture::new("sse");
    let token = fixture.token();
    let daemon = fixture.start_daemon();

    let (mut reader, endpoint) = open_sse(fixture.sse_port.get(), Some("https://app.example.com"));
    assert!(
        endpoint.contains("sessionId="),
        "the endpoint carries no session id: {endpoint}"
    );

    let body = initialize(&token);
    let mut post = TcpStream::connect(("127.0.0.1", fixture.sse_port.get())).expect("connect");
    let request = format!(
        "POST {endpoint} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
         Origin: https://app.example.com\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        fixture.sse_port.get(),
        body.len()
    );
    post.write_all(request.as_bytes()).expect("write");
    post.flush().expect("flush");
    let mut reply = String::new();
    post.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let _ = post.read_to_string(&mut reply);
    assert!(
        reply.starts_with("HTTP/1.1 202"),
        "the POST was not accepted: {reply}"
    );

    let mut answer = None;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if let Some(rest) = line.strip_prefix("data: ")
            && rest.trim().starts_with('{')
            && let Ok(value) = serde_json::from_str::<Value>(rest.trim())
        {
            answer = Some(value);
            break;
        }
    }
    let answer = answer.expect("no JSON-RPC answer arrived on the event stream");
    assert_eq!(answer["id"], json!(1));
    assert!(
        answer.get("error").is_none(),
        "initialize refused: {answer}"
    );

    fixture.stop_daemon(daemon);
}

#[test]
fn an_sse_request_from_an_unlisted_origin_is_forbidden() {
    let fixture = Fixture::new("sse-origin");
    let daemon = fixture.start_daemon();

    let mut stream = TcpStream::connect(("127.0.0.1", fixture.sse_port.get())).expect("connect");
    let request = format!(
        "GET /sse HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\n\r\n",
        fixture.sse_port.get()
    );
    stream.write_all(request.as_bytes()).expect("write");
    stream.flush().expect("flush");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
    assert!(reply.contains("allowed_origins"), "{reply}");

    fixture.stop_daemon(daemon);
}

#[test]
fn a_post_to_a_stream_that_is_not_open_is_told_so_rather_than_dropped() {
    let fixture = Fixture::new("sse-nostream");
    let daemon = fixture.start_daemon();

    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string();
    let mut post = TcpStream::connect(("127.0.0.1", fixture.sse_port.get())).expect("connect");
    let request = format!(
        "POST /message?sessionId=sse_9999 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
         Content-Length: {}\r\n\r\n{body}",
        fixture.sse_port.get(),
        body.len()
    );
    post.write_all(request.as_bytes()).expect("write");
    post.flush().expect("flush");
    post.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reply = String::new();
    let _ = post.read_to_string(&mut reply);
    assert!(reply.starts_with("HTTP/1.1 404"), "{reply}");

    fixture.stop_daemon(daemon);
}

#[test]
fn the_status_command_reports_every_transport_that_is_actually_listening() {
    let fixture = Fixture::new("status");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["mcp", "server", "status"]);
    assert!(ok, "{stderr}");
    let text = stdout.to_ascii_lowercase();
    assert!(text.contains("unix"), "{stdout}");
    assert!(text.contains("sse"), "{stdout}");
    assert!(text.contains("websocket"), "{stdout}");

    fixture.stop_daemon(daemon);
}
