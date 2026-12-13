#[path = "common/terminal.rs"]
mod operator_terminal;

use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "common/ports.rs"]
mod ports;
#[path = "common/processes.rs"]
mod process_guard;
#[path = "common/reads.rs"]
mod reads;
use ports::Held;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const LISTEN_BUDGET: Duration = Duration::from_secs(30);

struct Rig {
    root: PathBuf,
    port: u16,
    reserved: Held,
    noise: PathBuf,
    daemon: Option<Owned>,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let reserved = Held::take(1);
        let port = reserved.port();
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-mcpsse-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("server-home")).unwrap();
        std::fs::create_dir_all(root.join("client-home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("server-home/config.toml"),
            format!(
                "[daemon]\nshutdown_grace_secs = 1\n\n\
                 [mcp_server]\nenabled = true\ntransports = [\"sse\"]\n\
                 sse_port = {port}\n"
            ),
        )
        .unwrap();
        Rig {
            noise: root.join("server.err"),
            root,
            port,
            reserved,
            daemon: None,
        }
    }

    fn server_home(&self) -> PathBuf {
        self.root.join("server-home")
    }

    fn client_home(&self) -> PathBuf {
        self.root.join("client-home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn run(&self, home: &std::path::Path, args: &[&str]) -> (String, String, bool) {
        self.run_with_input(home, args, Stdio::null())
    }

    fn run_at_terminal(&self, home: &std::path::Path, args: &[&str]) -> (String, String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.run_with_input(home, args, Stdio::from(follower))
    }

    fn run_with_input(&self, home: &std::path::Path, args: &[&str], stdin: Stdio) -> (String, String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", home)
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

    fn start_server(&mut self) {
        let spoken = std::fs::File::create(&self.noise)
            .expect("the capture file for the serving daemon's error stream is unwritable");
        self.reserved.release();
        self.daemon = Some(Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.server_home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(spoken))
                .spawn()
                .expect("the serving daemon did not start"),
        ));
        wait_until(
            || self.server_home().join("resolute.sock").exists(),
            "the serving daemon's socket",
        );
        if let Err(why) = self.listening(LISTEN_BUDGET) {
            panic!("{why}");
        }
    }

    fn listening(&self, budget: Duration) -> Result<(), String> {
        let deadline = Instant::now() + budget;
        let answers = || TcpStream::connect(("127.0.0.1", self.port)).is_ok();
        while Instant::now() < deadline {
            if ports::announced_on(&self.noise, self.port)? && answers() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let announced = ports::announced_on(&self.noise, self.port)?;
        let said = ports::read_noise(&self.noise)?;
        Err(format!(
            "after {}s the serving daemon {} announced the SSE transport on {}, \
             {} answers on it, and it said: {}",
            budget.as_secs(),
            match announced {
                true => "has",
                false => "has not",
            },
            self.port,
            match answers() {
                true => "something",
                false => "nothing",
            },
            match said.trim() {
                "" => "nothing",
                words => words,
            }
        ))
    }

    fn token(&self) -> String {
        let (stdout, stderr, ok) =
            self.run_at_terminal(&self.server_home(), &["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {stderr}");
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {stdout:?}"))
            .to_string()
    }

    fn write_client_config(&self, auth: Option<&str>) {
        let credential = match auth {
            Some(token) => format!("auth_token = \"{token}\"\n"),
            None => String::new(),
        };
        std::fs::write(
            self.client_home().join("config.toml"),
            format!(
                "[mcp.servers.oversse]\ntransport = \"sse\"\n\
                 url = \"http://127.0.0.1:{}/sse\"\n{credential}",
                self.port
            ),
        )
        .unwrap();
    }

    fn client_mcp_list(&self) -> String {
        let (stdout, stderr, _) = self.run(&self.client_home(), &["mcp", "list"]);
        format!("{stdout}{stderr}")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        drop(self.daemon.take());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn gate_an_sse_server_connects_and_its_tools_arrive() {
    let mut rig = Rig::new("ok");
    rig.start_server();
    let token = rig.token();
    rig.write_client_config(Some(&token));

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    let row = listed
        .lines()
        .find(|l| l.contains("oversse"))
        .unwrap_or_else(|| panic!("the sse server is not named at all: {listed}"));
    assert!(
        !row.contains("is not built in this release"),
        "the sse transport is still refused: {listed}"
    );
    assert!(
        listed.contains("1 of 1 connected"),
        "the sse server did not connect: {listed}"
    );
    assert!(
        listed.contains("session_start") || listed.contains("session.start"),
        "the tool list never arrived over the stream: {listed}"
    );
}

#[test]
fn control_an_sse_server_with_no_credential_is_refused_as_an_auth_failure() {
    let mut rig = Rig::new("noauth");
    rig.start_server();
    rig.write_client_config(None);

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("0 of 1 connected"),
        "a server that refused the credential was reported as connected: {listed}"
    );
    let lower = listed.to_lowercase();
    assert!(
        lower.contains("auth") || lower.contains("credential") || lower.contains("unauthorized"),
        "an auth failure is not named as one: {listed}"
    );
}

#[test]
fn control_an_https_url_negotiates_tls_and_does_not_fall_back_to_plaintext() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let recorded = std::sync::Arc::clone(&seen);
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            if let Ok(read) = stream.read(&mut buf) {
                recorded.lock().unwrap().extend_from_slice(&buf[..read]);
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
        }
    });

    let rig = Rig::new("tls");
    std::fs::write(
        rig.client_home().join("config.toml"),
        format!(
            "[mcp.servers.secured]\ntransport = \"sse\"\n\
             url = \"https://127.0.0.1:{port}/sse\"\nauth_token = \"tkn-must-not-be-sent\"\n"
        ),
    )
    .unwrap();

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("0 of 1 connected"),
        "a plaintext server answered an https URL and was accepted: {listed}"
    );
    let _ = server.join();

    let bytes = seen.lock().unwrap().clone();
    assert!(
        !bytes.is_empty(),
        "the listener recorded nothing, so this control proved nothing"
    );
    assert!(
        bytes[0] == 0x16,
        "the client sent something that is not a TLS handshake to an https URL: {:?}",
        String::from_utf8_lossy(&bytes[..bytes.len().min(64)])
    );
    assert!(
        !String::from_utf8_lossy(&bytes).contains("tkn-must-not-be-sent"),
        "the bearer token was sent in the clear to an https URL"
    );
}

#[test]
fn gate_a_tool_call_round_trips_across_the_post_and_the_stream() {
    let mut rig = Rig::new("call");
    rig.start_server();
    let token = rig.token();

    let mut server = resolute::mcp::stdio::Server::connect_sse(
        "oversse",
        &format!("http://127.0.0.1:{}/sse", rig.port),
        Some(&token),
        None,
    )
    .expect("the SSE stream did not open");

    let call = |server: &mut resolute::mcp::stdio::Server| {
        server
            .call_by(
                "tool.list",
                &serde_json::Map::new(),
                &resolute::mcp::stdio::Bounds::default(),
                None,
                None,
            )
            .map(|answer| answer.to_string())
    };

    let answer = call(&mut server).expect("the POSTed call never came back on the stream");
    println!("--- tools/call tool.list ---\n{answer}");
    assert!(
        answer.contains("Bash"),
        "nothing came back from the server: {answer}"
    );

    let again = call(&mut server).expect("a second POST did not come back on the stream");
    assert!(again.contains("Bash"));
}

#[test]
fn gate_the_credential_is_sent_in_an_authorization_header_on_the_stream() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            if let Ok(read) = stream.read(&mut buf) {
                recorded
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..read]).into_owned());
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
        }
    });

    let _ = resolute::mcp::stdio::Server::connect_sse(
        "headers",
        &format!("http://127.0.0.1:{port}/sse"),
        Some("tkn-on-the-wire-4417"),
        None,
    );
    let _ = server.join();

    let sent = seen.lock().unwrap().clone();
    assert!(!sent.is_empty(), "the listener recorded no request at all");
    let request = sent[0].clone();
    println!("--- the GET as sent ---\n{request}");
    let lower = request.to_ascii_lowercase();
    assert!(
        lower.contains("authorization: bearer tkn-on-the-wire-4417"),
        "the credential was not sent in an Authorization header:\n{request}"
    );
    assert!(request.starts_with("GET /sse HTTP/1.1"), "{request}");
    assert!(
        lower.contains("accept: text/event-stream"),
        "the request does not ask for a stream:\n{request}"
    );
}

#[test]
fn gate_a_sse_port_answering_is_not_proof_that_this_daemon_took_it() {
    let rig = Rig::new("held");
    std::fs::write(&rig.noise, "").unwrap();

    let refused = rig.listening(Duration::from_secs(3)).expect_err(
        "a connection to a port this test is listening on was taken as proof that a \
         daemon nobody started had bound it",
    );
    assert!(
        refused.contains("has not announced"),
        "the refusal does not say the announcement is missing, so a stranger holding \
         the port is indistinguishable from the daemon having taken it: {refused}"
    );
    assert!(
        refused.contains("something answers on it"),
        "the refusal does not say something answers, so it cannot be told from a port \
         with nothing on it at all: {refused}"
    );
}

#[test]
fn gate_a_sse_announcement_alone_is_not_proof_that_the_port_answers() {
    let mut rig = Rig::new("announced");
    rig.port = 0;
    std::fs::write(
        &rig.noise,
        "[info] MCP server listening for SSE/HTTP on 127.0.0.1:0 ready\n",
    )
    .unwrap();

    let refused = rig.listening(Duration::from_secs(3)).expect_err(
        "an announcement standing in the log was taken as proof while nothing was \
         listening on the port it names",
    );
    assert!(
        refused.contains("has announced"),
        "the refusal does not say the announcement is there, so it cannot be told from \
         one that was never written: {refused}"
    );
    assert!(
        refused.contains("nothing answers on it"),
        "the refusal does not say nothing answers, so the wait may be taking the \
         announcement alone as proof: {refused}"
    );
}

#[test]
fn gate_a_sse_capture_file_that_cannot_be_read_is_not_a_daemon_that_said_nothing() {
    let mut rig = Rig::new("unreadable");
    rig.port = 0;
    std::fs::create_dir_all(&rig.noise).unwrap();

    let refused = rig
        .listening(Duration::from_secs(3))
        .expect_err("a capture file that cannot be read was taken as proof of something");
    assert!(
        refused.contains("cannot be read"),
        "the refusal does not say the capture file could not be read: {refused}"
    );
    assert!(
        !refused.contains("has not announced"),
        "a capture file that could not be read is reported as a daemon that announced \
         nothing, so a failed read is being told as a successful empty one: {refused}"
    );
}

fn token_endpoint(status: &'static str, answer: String) -> (u16, std::sync::mpsc::Receiver<String>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (heard, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            let _ = heard.send(String::from_utf8_lossy(&body).into_owned());
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (port, asked)
}

fn write_oauth_client_config(rig: &Rig, token_port: u16) {
    std::fs::write(
        rig.client_home().join("config.toml"),
        format!(
            "[mcp.servers.oversse]\ntransport = \"sse\"\n\
             url = \"http://127.0.0.1:{}/sse\"\nauth_token = \"stale-access-token\"\n\
             oauth_token_url = \"http://127.0.0.1:{token_port}/token\"\n\
             oauth_client_id = \"resolute-gate\"\nrefresh_token = \"refresh-one\"\n",
            rig.port
        ),
    )
    .unwrap();
}

#[test]
fn gate_a_refused_access_token_is_refreshed_once_and_the_new_tokens_are_kept() {
    let mut rig = Rig::new("oauth");
    rig.start_server();
    let token = rig.token();
    let (token_port, asked) = token_endpoint(
        "200 OK",
        format!("{{\"access_token\":\"{token}\",\"refresh_token\":\"refresh-two\",\"token_type\":\"bearer\"}}"),
    );
    write_oauth_client_config(&rig, token_port);

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    let request = asked
        .recv_timeout(Duration::from_secs(5))
        .expect("the token endpoint was never asked");
    assert!(
        request.contains("grant_type=refresh_token") && request.contains("refresh_token=refresh-one"),
        "the refresh request did not carry the stored refresh token: {request}"
    );
    assert!(
        listed.contains("1 of 1 connected"),
        "the server did not connect after the token was refreshed: {listed}"
    );
    let secrets = reads::must_read(&rig.client_home().join("secrets.toml"));
    assert!(
        secrets.contains(&token) && secrets.contains("refresh-two"),
        "the refreshed tokens were not kept for the next connection"
    );
    let config = reads::must_read(&rig.client_home().join("config.toml"));
    assert!(
        config.contains("secrets:mcp.oversse.auth_token") && !config.contains(&token),
        "the refreshed access token was written into config.toml itself: {config}"
    );
}

#[test]
fn control_a_refresh_the_token_endpoint_refuses_leaves_the_server_needing_auth() {
    let mut rig = Rig::new("oauthrefused");
    rig.start_server();
    let (token_port, _asked) = token_endpoint("400 Bad Request", "{\"error\":\"invalid_grant\"}".to_string());
    write_oauth_client_config(&rig, token_port);
    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("0 of 1 connected"),
        "a server whose refresh was refused was reported as connected: {listed}"
    );
    assert!(
        listed.contains("refreshing it failed") && listed.contains("resolute mcp auth oversse"),
        "the operator was not told the refresh failed and how to fix it: {listed}"
    );
}

#[test]
fn a_client_authenticates_and_opens_another_stream_after_closed_probes_under_load() {
    for turn in 0..6 {
        let mut rig = Rig::new(&format!("probe-load-{turn}"));
        rig.start_server();
        let first_token = rig.token();
        let second_token = rig.token();
        for _ in 0..8 {
            let probe = TcpStream::connect(("127.0.0.1", rig.port)).unwrap();
            probe.shutdown(std::net::Shutdown::Both).unwrap();
        }
        let url = format!("http://127.0.0.1:{}/sse", rig.port);
        let mut first = resolute::mcp::stdio::Server::connect_sse("first", &url, Some(&first_token), None).expect("the client was refused after the closed readiness probes");
        let mut second = resolute::mcp::stdio::Server::connect_sse("second", &url, Some(&second_token), None).expect("the second stream was refused immediately after the first authenticated");
        for server in [&mut first, &mut second] {
            let answer = server.call_by("tool.list", &serde_json::Map::new(), &resolute::mcp::stdio::Bounds::default(), None, None).unwrap();
            assert!(answer.to_string().contains("Bash"), "the authenticated stream lost its tool replies: {answer}");
        }
    }
}
