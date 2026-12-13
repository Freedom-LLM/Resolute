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
            "resolute-mcpws-{tag}-{}-{}",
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
                 [mcp_server]\nenabled = true\ntransports = [\"websocket\"]\n\
                 websocket_port = {port}\n"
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

    fn run_with_stdin(&self, home: &std::path::Path, args: &[&str], stdin: &str) -> (String, bool) {
        let held = Owned::adopt(
            Command::new(BIN)
                .args(args)
                .current_dir(self.project())
                .env("RESOLUTE_HOME", home)
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = held.typed_output(stdin).expect("the binary did not finish");
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            out.status.success(),
        )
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
            "after {}s the serving daemon {} announced the WebSocket transport on {}, \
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
                "[mcp.servers.overws]\ntransport = \"websocket\"\n\
                 url = \"ws://127.0.0.1:{}\"\n{credential}",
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
fn gate_a_websocket_server_connects_and_its_tools_arrive() {
    let mut rig = Rig::new("ok");
    rig.start_server();
    let token = rig.token();
    rig.write_client_config(Some(&token));

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    let row = listed
        .lines()
        .find(|l| l.contains("overws"))
        .unwrap_or_else(|| panic!("the websocket server is not named at all: {listed}"));
    assert!(
        !row.contains("is not built in this release"),
        "the websocket transport is refused: {listed}"
    );
    assert!(
        listed.contains("1 of 1 connected"),
        "the websocket server did not connect: {listed}"
    );
    assert!(
        listed.contains("session_start") || listed.contains("session.start"),
        "the tool list never arrived over the socket: {listed}"
    );
}

#[test]
fn control_a_websocket_server_with_no_credential_is_refused_as_an_auth_failure() {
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
fn gate_a_websocket_block_with_no_url_names_the_missing_key() {
    let rig = Rig::new("nourl");
    std::fs::write(
        rig.client_home().join("config.toml"),
        "[mcp.servers.nowhere]\ntransport = \"websocket\"\n",
    )
    .unwrap();
    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("`url`"),
        "the missing key is not named: {listed}"
    );
}

#[test]
fn gate_the_configured_credential_is_never_printed() {
    let mut rig = Rig::new("redact");
    rig.start_server();
    let token = rig.token();
    rig.write_client_config(Some(&token));

    let listed = rig.client_mcp_list();
    assert!(
        !listed.contains(&token),
        "the credential was printed on an operator surface"
    );
    assert!(
        listed.contains("overws"),
        "nothing was printed, so the assertion above proved nothing: {listed}"
    );

    let (shown, _, _) = rig.run(&rig.client_home(), &["config", "show"]);
    assert!(
        !shown.contains(&token),
        "`config show` printed the credential"
    );
}

#[test]
fn gate_a_401_is_retried_exactly_once_and_then_marked_needs_auth() {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&attempts);
    let requests: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_requests = Arc::clone(&requests);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let halt = Arc::clone(&stop);

    let server = std::thread::spawn(move || {
        for incoming in listener.incoming() {
            if halt.load(Ordering::SeqCst) {
                return;
            }
            let Ok(mut stream) = incoming else { return };
            counted.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 2048];
            if let Ok(read) = stream.read(&mut buf) {
                seen_requests
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..read]).into_owned());
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.flush();
        }
    });

    let rig = Rig::new("retry");
    std::fs::write(
        rig.client_home().join("config.toml"),
        format!(
            "[mcp.servers.refusing]\ntransport = \"websocket\"\n\
             url = \"ws://127.0.0.1:{port}\"\nauth_token = \"stale-token\"\n"
        ),
    )
    .unwrap();

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");

    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "a 401 is retried ONCE; the client knocked {} times:\n{listed}",
        attempts.load(Ordering::SeqCst)
    );
    assert!(
        listed.contains("needs-auth"),
        "the server is not marked `needs-auth`:\n{listed}"
    );
    assert!(
        listed.contains("resolute mcp auth refusing"),
        "the operator is not pointed at the command the rule names:\n{listed}"
    );

    let sent = requests.lock().unwrap().clone();
    assert!(!sent.is_empty(), "the listener recorded no request at all");
    let first = sent[0].to_ascii_lowercase();
    assert!(
        first.contains("authorization: bearer stale-token"),
        "the credential was not sent in an Authorization header:\n{}",
        sent[0]
    );

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(("127.0.0.1", port));
    let _ = server.join();
}

#[test]
fn gate_a_tool_call_round_trips_over_the_socket() {
    let mut rig = Rig::new("call");
    rig.start_server();
    let token = rig.token();

    let mut server = resolute::mcp::stdio::Server::connect_websocket(
        "overws",
        &format!("ws://127.0.0.1:{}", rig.port),
        Some(&token),
        None,
    )
    .expect("the websocket connection did not open");

    let answer = server
        .call_by(
            "tool.list",
            &serde_json::Map::new(),
            &resolute::mcp::stdio::Bounds::default(),
            None,
            None,
        )
        .expect("the tool call did not come back over the socket");

    let rendered = answer.to_string();
    println!("--- tools/call tool.list ---\n{rendered}");
    assert!(
        rendered.contains("Bash"),
        "the answer carries no tool surface, so nothing came back from the \
         server: {rendered}"
    );

    let again = server
        .call_by(
            "tool.list",
            &serde_json::Map::new(),
            &resolute::mcp::stdio::Bounds::default(),
            None,
            None,
        )
        .expect("a second call on the same socket did not come back");
    assert!(again.to_string().contains("Bash"));
}

#[test]
fn gate_a_credential_stored_by_mcp_auth_is_the_one_the_connection_carries() {
    let mut rig = Rig::new("journey");
    rig.start_server();
    let token = rig.token();

    rig.write_client_config(None);
    let refused = rig.client_mcp_list();
    assert!(
        refused.contains("0 of 1 connected"),
        "the fixture starts connected, so the journey below proves nothing:\n{refused}"
    );

    let (said, ok) = rig.run_with_stdin(
        &rig.client_home(),
        &["mcp", "auth", "overws"],
        &format!("{token}\n"),
    );
    assert!(ok, "`mcp auth` failed:\n{said}");
    assert!(
        !said.contains(&token),
        "the credential was echoed back:\n{said}"
    );

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        listed.contains("1 of 1 connected"),
        "the stored credential never reached the connection:\n{listed}"
    );
    let config = std::fs::read_to_string(rig.client_home().join("config.toml")).unwrap();
    assert!(config.contains("secrets:"), "{config}");
    assert!(!config.contains(&token), "config.toml holds the credential");
}

#[test]
fn gate_a_credential_inside_the_url_is_not_printed_on_an_operator_surface() {
    let rig = Rig::new("urlcreds");
    std::fs::write(
        rig.client_home().join("config.toml"),
        "[mcp.servers.proxied]\ntransport = \"websocket\"\n\
         url = \"wss://user:hunter2xyzzy@mcp.example.invalid/socket\"\n",
    )
    .unwrap();

    for args in [vec!["mcp", "list"], vec!["mcp", "status", "proxied"]] {
        let (stdout, stderr, _) = rig.run(&rig.client_home(), &args);
        let said = format!("{stdout}{stderr}");
        println!("--- resolute {} ---\n{said}", args.join(" "));
        assert!(
            !said.contains("hunter2xyzzy"),
            "`resolute {}` printed the credential from the url:\n{said}",
            args.join(" ")
        );
        assert!(
            said.contains("proxied"),
            "nothing was printed, so the assertion above proved nothing:\n{said}"
        );
        assert!(
            said.contains("mcp.example.invalid"),
            "the endpoint is unrecognizable, which is worse than the leak:\n{said}"
        );
    }
}

#[test]
fn gate_a_credential_in_a_malformed_url_is_not_quoted_back() {
    let rig = Rig::new("urlerr");
    std::fs::write(
        rig.client_home().join("config.toml"),
        "[mcp.servers.broken]\ntransport = \"sse\"\n\
         url = \"user:hunter2xyzzy@mcp.example.invalid/sse\"\n",
    )
    .unwrap();

    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    assert!(
        !listed.contains("hunter2xyzzy"),
        "the parse failure quoted the credential back:\n{listed}"
    );
    assert!(listed.contains("broken"), "{listed}");
    assert!(
        listed.contains("scheme") || listed.contains("http://"),
        "the operator is not told what is wrong with the url:\n{listed}"
    );
}

#[test]
fn gate_a_ws_port_answering_is_not_proof_that_this_daemon_took_it() {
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
fn gate_a_ws_announcement_alone_is_not_proof_that_the_port_answers() {
    let mut rig = Rig::new("announced");
    rig.port = 0;
    std::fs::write(
        &rig.noise,
        "[info] MCP server listening for WebSocket on 127.0.0.1:0 ready\n",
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
fn gate_a_ws_capture_file_that_cannot_be_read_is_not_a_daemon_that_said_nothing() {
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

fn token_endpoint(answer: String) -> (u16, std::sync::mpsc::Receiver<String>) {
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
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (port, asked)
}

#[test]
fn gate_a_refused_websocket_access_token_is_refreshed_once_and_kept() {
    let mut rig = Rig::new("oauth");
    rig.start_server();
    let token = rig.token();
    let (token_port, asked) = token_endpoint(format!(
        "{{\"access_token\":\"{token}\",\"refresh_token\":\"refresh-two\"}}"
    ));
    std::fs::write(
        rig.client_home().join("config.toml"),
        format!(
            "[mcp.servers.overws]\ntransport = \"websocket\"\n\
             url = \"ws://127.0.0.1:{}\"\nauth_token = \"stale-access-token\"\n\
             oauth_token_url = \"http://127.0.0.1:{token_port}/token\"\n\
             oauth_client_id = \"resolute-gate\"\nrefresh_token = \"refresh-one\"\n",
            rig.port
        ),
    )
    .unwrap();
    let listed = rig.client_mcp_list();
    println!("--- resolute mcp list ---\n{listed}");
    let request = asked
        .recv_timeout(Duration::from_secs(5))
        .expect("the token endpoint was never asked");
    assert!(request.contains("refresh_token=refresh-one"), "{request}");
    assert!(
        listed.contains("1 of 1 connected"),
        "the websocket server did not connect after the token was refreshed: {listed}"
    );
    let secrets = reads::must_read(&rig.client_home().join("secrets.toml"));
    assert!(
        secrets.contains(&token) && secrets.contains("refresh-two"),
        "the refreshed tokens were not kept"
    );
}
