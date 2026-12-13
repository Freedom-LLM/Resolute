use resolute::{
    mcp::{admission::Source, provider::{Provider, Settings}, rpc, server::ClientTrust, tokens::Store, Transport},
    storage::{perms::Policy, Layout},
};
use serde_json::json;
use std::{io::{Read, Write}, sync::Arc, time::{Duration, Instant}};

#[test]
fn full_network_slots_are_refused_before_reading_a_handshake() {
    let root = resolute::storage::scratch::root().join(format!("full-place-refusal-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let layout = Layout::at(&root);
    let (_, token) = Store::load(resolute::mcp::tokens::store_path(&layout))
        .generate(ClientTrust::Monitor, vec![], vec![], Policy::default()).unwrap();
    let bound = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = bound.local_addr().unwrap().port();
    drop(bound);
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        layout,
        Settings { slots: 1, websocket_port: port, ..Settings::default() },
    ));
    let holder = provider.admit_source(Transport::WebSocket, Source::Network("10.43.0.1".parse().unwrap())).unwrap();
    let request = rpc::parse(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"token": token},
    }).to_string()).unwrap();
    assert!(provider.handle(&holder, &request).unwrap().value().get("result").is_some());
    provider.disconnect(&holder);
    assert_eq!(provider.status()["admission"]["reservations"].as_array().unwrap().len(), 1);
    let server = resolute::mcp::net::serve_websocket(provider.clone()).unwrap();
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
    let started = Instant::now();
    let mut bytes = [0u8; 4096];
    let early = socket.read(&mut bytes);
    let early_text = early.as_ref().ok()
        .map(|count| String::from_utf8_lossy(&bytes[..*count]).to_string()).unwrap_or_default();
    eprintln!("before opening bytes: elapsed={:?}, result={early:?}, reply={early_text:?}", started.elapsed());
    let _ = socket.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut late = String::new();
    let _ = socket.read_to_string(&mut late);
    drop(socket);
    provider.disconnect_everyone("fixture complete");
    drop(server);
    std::fs::remove_dir_all(root).unwrap();
    assert!(early_text.contains("403") || early_text.contains("503"), "full places were refused only after opening bytes: {late}");
}
