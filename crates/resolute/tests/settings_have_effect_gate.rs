#[path = "common/reads.rs"]
mod reads;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
use std::time::Duration;
use resolute::daemon::{dashboard, log::DaemonLog, webhook};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = resolute::storage::scratch::root().join(format!("settings-effect-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&path).expect("create isolated fixture");
        Self(path)
    }
    fn config(&self, text: &str) -> Result<resolute::config::Config, resolute::config::LoadError> {
        std::fs::write(self.0.join("config.toml"), text).expect("write operator configuration");
        resolute::config::load(&resolute::config::load::Paths {
            user_dir: self.0.clone(), system_dir: self.0.join("system"), project_dir: self.0.join("project"),
        })
    }
    fn log(&self) -> Arc<DaemonLog> {
        Arc::new(DaemonLog::open(&self.0.join("daemon.log"), false).expect("open daemon log"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) { std::fs::remove_dir_all(&self.0).expect("remove isolated fixture"); }
}

fn request(port: u16, raw: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to actual listener");
    stream.set_read_timeout(Some(Duration::from_secs(3))).expect("bound read duration");
    stream.write_all(raw.as_bytes()).expect("send raw request");
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte).expect("read complete response headers");
        bytes.push(byte[0]);
        assert!(bytes.len() <= 16384, "response headers exceeded limit");
    }
    let mut response = String::from_utf8(bytes).expect("response headers are UTF-8");
    if !raw.starts_with("HEAD ") {
        let length = response.lines().find_map(|line| line.strip_prefix("Content-Length: ")).expect("response length").parse::<usize>().expect("numeric response length");
        let mut body = vec![0; length];
        stream.read_exact(&mut body).expect("read complete response body");
        response.push_str(&String::from_utf8(body).expect("response body is UTF-8"));
    }
    println!("REQUEST {raw:?}\nRESPONSE {response:?}");
    response
}

#[test]
fn a_configured_busy_dashboard_port_is_refused_without_fallback() {
    let held = TcpListener::bind(("127.0.0.1", 0)).expect("hold an operator port");
    let port = held.local_addr().expect("held address").port();
    let refusal = dashboard::bind_ascending("127.0.0.1", Some(port)).expect_err("a configured occupied port must refuse");
    println!("REFUSAL {refusal}");
    assert!(refusal.contains("dashboard.port") && refusal.contains(&port.to_string()));
    assert!(refusal.contains("change `dashboard.port`"));
    let fixture = Fixture::new();
    let config = fixture.config("[dashboard]\nport = 0\n").expect("load explicit kernel port selection");
    assert_eq!(dashboard::settings_from(Some(&config)).remembered_port, Some(0));
}

#[test]
fn wildcard_hosts_require_the_same_explicit_authorization_for_every_shape() {
    let fixture = Fixture::new();
    let server = dashboard::serve_where(&dashboard::Reachable::at("0.0.0.0", "desk.example,203.0.113.40"), Some(0), fixture.log(), None).expect("serve wildcard listener");
    for host in ["foreign.example", "FOREIGN.EXAMPLE", "foreign.example.", "198.51.100.23", "198.51.100.23:1776", "198.51.100.23.", "[2001:db8::1]", "[2001:db8::1]:1776", "[::ffff:198.51.100.23]", "3325256727", "0306.063.0144.027", "foreign.example,localhost", "foreign.example localhost", "localhost\r\nHost: foreign.example", "foreign.example\r\nHost: localhost", "[::1]:garbage"] {
        let response = request(server.port, &format!("HEAD / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"));
        assert!(response.starts_with("HTTP/1.1 403") || response.starts_with("HTTP/1.1 400"), "{host}: {response}");
    }
    for host in ["localhost", "LOCALHOST", "127.0.0.1", "[::1]", "desk.example", "DESK.EXAMPLE", "203.0.113.40:1776"] {
        let response = request(server.port, &format!("HEAD / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"));
        assert!(response.starts_with("HTTP/1.1 200"), "{host}: {response}");
    }
}

#[test]
fn the_daemon_limits_are_accepted_and_carried_into_the_settings_it_runs_under() {
    let fixture = Fixture::new();
    let config = fixture
        .config("[daemon]\nmax_concurrent_tool_executions = 3\ntotal_memory_budget_mb = 1024\n")
        .expect("both limits are settings the daemon enforces");
    let settings = resolute::daemon::DaemonSettings::from_config(&config, &fixture.0);
    assert_eq!(settings.max_concurrent_tool_executions, 3);
    assert_eq!(settings.total_memory_budget_mb, 1024);
    assert_eq!(settings.sessions_that_fit(), 2, "1024 / 512 is two sessions");
}

#[test]
fn the_configured_global_mcp_budget_limits_requests_across_clients() {
    use resolute::mcp::{provider::{Provider, Settings}, rpc, Transport};
    let fixture = Fixture::new();
    let config = fixture.config("[mcp_server]\nrate_limit_global = 2\nrate_limit_per_client = 100\n").expect("load nondefault limit");
    let layout = resolute::storage::Layout::at(&fixture.0);
    let settings = Settings::from_config(&config, &layout);
    let provider = Provider::new(resolute::daemon::registry::Registry::new(fixture.0.join("home"), resolute::daemon::perm::Broker::new()), layout, settings);
    let clients = [provider.connect(Transport::Stdio), provider.connect(Transport::Stdio)];
    for n in 0..3 {
        let raw = format!("{{\"jsonrpc\":\"{}\",\"id\":{n},\"method\":\"ping\"}}", rpc::VERSION);
        let response = provider.handle(&clients[n % 2], &rpc::parse(&raw).expect("parse request")).expect("answer request").line();
        println!("REQUEST {raw}\nRESPONSE {response}");
        assert_eq!(response.contains("global rate limit"), n == 2, "{response}");
    }
}

#[test]
fn webhook_empty_lists_deny_and_only_explicit_proxies_can_supply_the_source() {
    let fixture = Fixture::new();
    for (allowed, trusted, forwarded, expected) in [
        ("[]", "[]", "", 403),
        ("[\"203.0.113.7\"]", "[]", "X-Forwarded-For: 203.0.113.7\r\n", 403),
        ("[\"203.0.113.7\"]", "[\"127.0.0.1\"]", "X-Forwarded-For: 203.0.113.7\r\n", 404),
        ("[\"203.0.113.7\"]", "[\"127.0.0.1\"]", "X-Forwarded-For: 203.0.113.7, 198.51.100.4\r\n", 403),
        ("[\"203.0.113.7\"]", "[\"127.0.0.1\"]", "", 403),
        ("[]", "[\"127.0.0.1\"]", "X-Forwarded-For: 203.0.113.7\r\n", 403),
    ] {
        let config = fixture.config(&format!("[platforms.telegram]\nmode = \"webhook\"\nwebhook_port = 12345\nwebhook_bind = \"127.0.0.1\"\nwebhook_url = \"https://example.test\"\nwebhook_secret = \"test-secret\"\nwebhook_allowed_ips = {allowed}\nwebhook_trusted_proxies = {trusted}\n")).expect("load webhook policy");
        let layout = resolute::storage::Layout::at(&fixture.0);
        let mut settings = webhook::Settings::from_config(Some(&config), &layout).expect("parse webhook policy");
        settings.port = 0;
        let receiver = webhook::serve(&settings, Vec::new(), layout, fixture.log()).expect("start actual webhook receiver");
        println!("POLICY allowed={allowed} trusted={trusted}");
        let response = request(receiver.local_addr.port(), &format!("POST /missing HTTP/1.1\r\nHost: localhost\r\n{forwarded}Content-Length: 0\r\n\r\n"));
        assert!(response.starts_with(&format!("HTTP/1.1 {expected}")), "{response}");
    }
}
