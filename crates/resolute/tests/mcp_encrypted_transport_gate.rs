#[path = "common/device_proof.rs"]
mod device_proof;
#[path = "common/enforcement.rs"]
mod enforcement;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use resolute::mcp::{Transport, provider::{Provider, Settings}, server::ClientTrust, tokens::Store};
use serde_json::{Value, json};

struct Fixture {
    root: PathBuf,
    provider: Arc<Provider>,
    server: Option<resolute::mcp::listen::Server>,
    port: u16,
    secret: String,
}

impl Fixture {
    fn new(transport: Transport) -> Option<Self> {
        let free = Command::new("/bin/df").args(["-B1", "--output=avail", "--", "/tmp"]).env("LC_ALL", "C").output().ok().filter(|output| output.status.success()).and_then(|output| String::from_utf8(output.stdout).ok()).and_then(|output| output.split_whitespace().next_back().and_then(|value| value.parse::<u64>().ok()));
        if !free.is_some_and(|bytes| bytes >= 21 * 1024 * 1024 * 1024 / 2) {
            enforcement::stood_down("encrypted transport scratch space", Some("the operator must free at least 10.5 GiB on /tmp before running the encrypted transport fixtures"), "cargo test --test mcp_encrypted_transport_gate -- --nocapture on a host with 10.5 GiB free scratch");
            return None;
        }
        let root = resolute::storage::scratch::root().join(format!("mcp-encrypted-{}", resolute::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            vec!["req", "-x509", "-newkey", "ed25519", "-noenc", "-keyout", "identity.pem", "-out", "certificate.pem", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE", "-addext", "extendedKeyUsage=serverAuth", "-days", "1"],
            vec!["x509", "-in", "certificate.pem", "-outform", "DER", "-out", "certificate.der"],
            vec!["pkcs8", "-topk8", "-nocrypt", "-in", "identity.pem", "-outform", "DER", "-out", "identity.der"],
        ] {
            let output = Command::new("openssl").args(args).current_dir(&root).stdin(Stdio::null()).output().unwrap();
            assert!(output.status.success(), "certificate fixture failed: {}", String::from_utf8_lossy(&output.stderr));
        }
        std::fs::set_permissions(root.join("identity.der"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let config = format!("[mcp_server]\ntransports = [{}]\nsse_port = {port}\nwebsocket_port = {port}\ncertificate_file = {}\nidentity_file = {}\n", json!(transport.as_str()), json!(root.join("certificate.der").to_string_lossy()), json!(root.join("identity.der").to_string_lossy()));
        std::fs::write(root.join("config.toml"), config).unwrap();
        let layout = resolute::storage::Layout::at(&root);
        let (_, secret) = Store::load(resolute::mcp::tokens::store_path(&layout)).generate(ClientTrust::Monitor, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
        let config = resolute::config::load_for_the_daemon(&root).unwrap();
        let settings = Settings::from_config(&config, &layout);
        let provider = Arc::new(Provider::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), layout, settings));
        let server = match transport {
            Transport::SseHttp => resolute::mcp::net::serve_sse(Arc::clone(&provider)),
            Transport::WebSocket => resolute::mcp::net::serve_websocket(Arc::clone(&provider)),
            _ => unreachable!(),
        }.unwrap();
        Some(Self { root, provider, server: Some(server), port, secret })
    }
    fn no_clients_within(&self, within: Duration) -> bool {
        let deadline = std::time::Instant::now() + within;
        loop {
            if self.provider.client_rows().is_empty() { return true; }
            if std::time::Instant::now() >= deadline { return false; }
            std::thread::yield_now();
        }
    }

    fn client(&self) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
        self.client_from(std::net::Ipv4Addr::LOCALHOST)
    }
    fn client_from(&self, source: std::net::Ipv4Addr) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(rustls_pki_types::CertificateDer::from(std::fs::read(self.root.join("certificate.der")).unwrap())).unwrap();
        let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into()).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
        let connection = rustls::ClientConnection::new(Arc::new(config), rustls_pki_types::ServerName::try_from("localhost").unwrap()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let stream = runtime.block_on(async {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind((source, 0).into()).unwrap();
            socket.connect((std::net::Ipv4Addr::LOCALHOST, self.port).into()).await.unwrap().into_std().unwrap()
        });
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
        rustls::StreamOwned::new(connection, stream)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.provider.disconnect_everyone("The fixture has finished.");
        self.server.take();
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}

fn line(stream: &mut impl Read) -> String {
    let mut bytes = Vec::new();
    for _ in 0..65536 {
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        if byte[0] == b'\n' { return String::from_utf8(bytes).unwrap(); }
    }
    panic!("the peer sent a line beyond the fixture limit");
}

#[test]
fn encrypted_event_streams_and_their_posts_authenticate_without_a_plain_writer() {
    let Some(fixture) = Fixture::new(Transport::SseHttp) else { return; };
    let mut events = fixture.client();
    events.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    events.flush().unwrap();
    let endpoint = loop {
        let value = line(&mut events);
        if let Some(endpoint) = value.strip_prefix("data: /message?") { break format!("/message?{}", endpoint.trim()); }
    };
    let body = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":fixture.secret}}).to_string();
    let mut post = fixture.client();
    write!(post, "POST {endpoint} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    post.flush().unwrap();
    assert!(line(&mut post).contains("202"));
    loop {
        let value = line(&mut events);
        if let Some(data) = value.strip_prefix("data: {") {
            let answer: Value = serde_json::from_str(&format!("{{{data}")).unwrap();
            if answer["id"] == 1 { assert!(answer.get("result").is_some(), "{answer}"); break; }
        }
    }
}

#[test]
fn encrypted_websocket_authentication_reaches_the_encrypted_writer() {
    let Some(fixture) = Fixture::new(Transport::WebSocket) else { return; };
    let (mut socket, _) = tungstenite::client(format!("wss://localhost:{}/", fixture.port), fixture.client()).unwrap();
    socket.send(tungstenite::Message::Text(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":fixture.secret}}).to_string().into())).unwrap();
    let answer: Value = serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
    assert!(answer.get("result").is_some(), "{answer}");
}

#[test]
fn a_plain_post_cannot_drive_an_encrypted_event_stream() {
    let Some(fixture) = Fixture::new(Transport::SseHttp) else { return; };
    let mut events = fixture.client();
    events.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    events.flush().unwrap();
    let endpoint = loop {
        let value = line(&mut events);
        if let Some(endpoint) = value.strip_prefix("data: /message?") { break format!("/message?{}", endpoint.trim()); }
    };
    let body = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":fixture.secret}}).to_string();
    let mut plain = TcpStream::connect(("127.0.0.1", fixture.port)).unwrap();
    plain.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    write!(plain, "POST {endpoint} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    assert!(line(&mut plain).contains("403"), "a plaintext POST drove a TLS-established event stream");
    let mut explanation = String::new();
    plain.read_to_string(&mut explanation).unwrap();
    assert!(explanation.contains("The manual explains"));
    let mut encrypted = fixture.client();
    write!(encrypted, "POST {endpoint} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    encrypted.flush().unwrap();
    assert!(line(&mut encrypted).contains("202"), "the legitimate encrypted POST was withdrawn too");
}

#[test]
fn a_pending_encrypted_endpoint_refuses_before_transport_negotiation() {
    let Some(fixture) = Fixture::new(Transport::WebSocket) else { return; };
    let (_first, _) = tungstenite::client(format!("wss://localhost:{}/", fixture.port), fixture.client()).unwrap();
    let refused = TcpStream::connect(("127.0.0.1", fixture.port)).unwrap();
    refused.set_read_timeout(Some(Duration::from_millis(900))).unwrap();
    let started = std::time::Instant::now();
    let mut reply = String::new();
    refused.take(4096).read_to_string(&mut reply).expect("the pending source waited for encryption negotiation");
    assert!(reply.starts_with("HTTP/1.1 403"), "{reply}");
    assert!(reply.contains("The manual explains") && reply.contains("pending"), "{reply}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_device_proof_from_another_tls_channel_is_refused_and_its_own_channel_works() {
    let Some(fixture) = Fixture::new(Transport::WebSocket) else { return; };
    let layout = resolute::storage::Layout::at(&fixture.root);
    let store = Store::load(resolute::mcp::tokens::store_path(&layout));
    let id = store.verify(&fixture.secret).unwrap().id.clone();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{id} {public}")).unwrap();
    let mut other = fixture.client_from(std::net::Ipv4Addr::new(127, 0, 0, 2));
    while other.conn.is_handshaking() { other.conn.complete_io(&mut other.sock).unwrap(); }
    let other_binding: String = other.conn.export_keying_material([0u8;32], b"EXPORTER-Resolute-MCP-device-proof", None).unwrap().iter().map(|byte| format!("{byte:02x}")).collect();
    drop(other);
    assert!(fixture.no_clients_within(Duration::from_secs(4)), "the server still holds the earlier TLS channel: {:?}", fixture.provider.client_rows());
    let other = other_binding;
    let (mut socket, _) = tungstenite::client(format!("wss://localhost:{}/", fixture.port), fixture.client()).unwrap();
    let own: String = socket.get_ref().conn.export_keying_material([0u8;32], b"EXPORTER-Resolute-MCP-device-proof", None).unwrap().iter().map(|byte| format!("{byte:02x}")).collect();
    assert_ne!(own, other, "the fixture did not establish distinct TLS sessions");
    let ask = |socket: &mut tungstenite::WebSocket<rustls::StreamOwned<rustls::ClientConnection,TcpStream>>, params: Value| {
        socket.send(tungstenite::Message::Text(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":params}).to_string().into())).unwrap();
        serde_json::from_str::<Value>(socket.read().unwrap().to_text().unwrap()).unwrap()
    };
    let challenged = ask(&mut socket, json!({"token":fixture.secret}));
    let challenge = &challenged["result"]["device_challenge"];
    assert_eq!(challenge["channel_binding_type"], "tls-exporter");
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, &own).as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let refused = ask(&mut socket, json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature,"channel_binding":other}));
    assert!(refused.get("error").is_some(), "a proof relayed from a different TLS session authenticated: {refused}");
    let fresh = ask(&mut socket, json!({"token":fixture.secret}));
    let challenge = &fresh["result"]["device_challenge"];
    assert!(challenge.get("signed_bytes").is_none());
    assert!(challenge.get("channel_binding").is_none());
    assert_eq!(challenge["proof_version"], 2);
    let relayed = device_proof::message(challenge, &other);
    let signature: String = ed25519_dalek::Signer::sign(&signing, relayed.as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let refused = ask(&mut socket, json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature,"channel_binding":own}));
    assert!(refused.get("error").is_some(), "rewriting the unsigned field made another channel's signed proof valid: {refused}");
    let fresh = ask(&mut socket, json!({"token":fixture.secret}));
    let challenge = &fresh["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, &own).as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let accepted = ask(&mut socket, json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature,"channel_binding":own}));
    assert!(accepted["result"]["trust"] == "monitor", "its own TLS channel did not authenticate: {accepted}");
}

#[test]
fn a_loopback_alias_holds_the_same_pending_account_until_its_tls_client_leaves() {
    let Some(fixture) = Fixture::new(Transport::WebSocket) else { return; };
    let mut earlier = fixture.client_from(std::net::Ipv4Addr::new(127, 0, 0, 2));
    while earlier.conn.is_handshaking() { earlier.conn.complete_io(&mut earlier.sock).unwrap(); }
    let clients = fixture.provider.client_rows();
    assert_eq!(clients.len(), 1);
    assert!(clients[0]["source_address"].as_str().is_some_and(|source| source.starts_with("account:")), "the loopback control was not identified by its account: {clients:?}");
    assert!(!fixture.no_clients_within(Duration::ZERO), "the observable-state wait reported release while the TLS client was live");
    let refused = TcpStream::connect(("127.0.0.1", fixture.port)).unwrap();
    refused.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let mut reply = String::new();
    refused.take(4096).read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 403") && reply.contains("pending"), "the second alias did not meet the pending account refusal: {reply}");
    let mut blocked = fixture.client();
    let why = blocked.conn.complete_io(&mut blocked.sock).unwrap_err();
    assert!(format!("{why:?}").contains("InvalidContentType"), "the pending plaintext refusal did not reproduce the TLS error: {why:?}");
    drop(blocked);
    drop(earlier);
    assert!(fixture.no_clients_within(Duration::from_secs(4)), "the server did not release its dropped TLS client: {:?}", fixture.provider.client_rows());
    let (mut socket, _) = tungstenite::client(format!("wss://localhost:{}/", fixture.port), fixture.client()).unwrap();
    socket.send(tungstenite::Message::Text(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":fixture.secret}}).to_string().into())).unwrap();
    let accepted: Value = serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(accepted["result"]["trust"], "monitor", "the released account did not authenticate: {accepted}");
}
