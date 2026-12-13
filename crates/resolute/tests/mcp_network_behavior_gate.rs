use std::sync::Arc;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use resolute::mcp::provider::{Provider, Settings};

#[path = "common/ports.rs"]
mod ports;

#[test]
fn the_owner_protocol_accepts_network_administration() {
    for action in ["list", "release", "unblock", "enable", "disable", "add_interface", "remove_interface", "add_range", "remove_range"] {
        let message = serde_json::json!({"type":"mcp.network","action":action,"value":""}).to_string();
        assert!(resolute::daemon::protocol::ClientMessage::parse(&message).is_ok(), "the owner protocol has no {action} control");
    }
}

#[test]
fn one_address_cannot_hold_two_pending_event_streams() {
    let root = resolute::storage::scratch::root().join(format!("mcp-pending-address-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut held = ports::Held::take(1);
    let port = held.port(); held.release();
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings { sse_port: port, unauthenticated_secs: 1, ..Settings::default() },
    ));
    let server = resolute::mcp::net::serve_sse(Arc::clone(&provider)).unwrap();
    let open = || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        socket.write_all(b"GET /sse HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new(); reader.read_line(&mut line).unwrap();
        (line, reader)
    };
    let (first, kept) = open();
    assert!(first.contains("200"), "control: {first}");
    let (second, mut extra) = open();
    let mut explanation = String::new();
    if second.contains("503") { let _ = extra.read_to_string(&mut explanation); }
    drop(extra); drop(kept);
    provider.disconnect_everyone("The fixture has finished.");
    drop(server);
    std::thread::sleep(Duration::from_millis(300));
    std::fs::remove_dir_all(root).unwrap();
    assert!(second.contains("503"), "a second pending stream from one address was admitted: {second}");
    assert!(explanation.contains("gateway") && explanation.contains("The manual explains") && explanation.contains("\"MCP network access and client places\""), "the duplicate-address refusal did not explain a gateway or name its recovery procedure: {explanation}");
}

#[test]
fn wrong_loopback_bearers_do_not_block_the_next_connection_after_restart() {
    let root = resolute::storage::scratch::root().join(format!("mcp-bearer-ban-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut held = ports::Held::take(1);
    let port = held.port(); held.release();
    let make = || Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings { sse_port: port, ..Settings::default() },
    ));
    let request = |bad: bool| {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let request = if bad { "GET /sse HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer wrong\r\n\r\n" } else { "GET /sse HTTP/1.1\r\nHost: localhost\r\n\r\n" };
        socket.write_all(request.as_bytes()).unwrap();
        let mut line = String::new(); BufReader::new(socket).read_line(&mut line).unwrap(); line
    };
    let provider = make();
    let server = resolute::mcp::net::serve_sse(Arc::clone(&provider)).unwrap();
    for _ in 0..3 { assert!(request(true).contains("401")); }
    drop(server); drop(provider);
    std::thread::sleep(Duration::from_millis(300));
    let restarted = make();
    let server = resolute::mcp::net::serve_sse(Arc::clone(&restarted)).unwrap();
    let reopened = request(false);
    restarted.disconnect_everyone("The fixture has finished.");
    drop(server);
    std::thread::sleep(Duration::from_millis(300));
    std::fs::remove_dir_all(root).unwrap();
    assert!(reopened.contains("200"), "wrong loopback bearer tokens prevented a new connection after restart: {reopened}");
}

#[test]
fn loopback_authentication_timeouts_leave_the_next_connection_available() {
    let root = resolute::storage::scratch::root().join(format!("mcp-timeout-ban-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut held = ports::Held::take(1);
    let port = held.port(); held.release();
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings { sse_port: port, unauthenticated_secs: 1, ..Settings::default() },
    ));
    let server = resolute::mcp::net::serve_sse(Arc::clone(&provider)).unwrap();
    let open = || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        socket.write_all(b"GET /sse HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new(); reader.read_line(&mut line).unwrap();
        (line, reader)
    };
    for _ in 0..3 {
        let (status, mut reader) = open(); assert!(status.contains("200"), "control: {status}");
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) != 0 { line.clear(); }
    }
    let (reopened, extra) = open(); drop(extra);
    provider.disconnect_everyone("The fixture has finished.");
    drop(server);
    std::thread::sleep(Duration::from_millis(300));
    std::fs::remove_dir_all(root).unwrap();
    assert!(reopened.contains("200"), "loopback authentication timeouts prevented a new connection: {reopened}");
}

#[test]
fn a_pending_local_client_cannot_hold_a_writer_open_after_ending_its_input() {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    let root = resolute::storage::scratch::root().join(format!("mcp-held-writer-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("mcp.sock");
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings { unix_socket: path.clone(), unauthenticated_secs: 1, ..Settings::default() },
    ));
    let server = resolute::mcp::listen::serve_unix(Arc::clone(&provider), resolute::storage::perms::Policy::default()).unwrap();
    let mut client = UnixStream::connect(&path).unwrap();
    let buffer: libc::c_int = 4096;
    // SAFETY: the live socket and the correctly sized integer remain valid for setsockopt.
    unsafe { libc::setsockopt(client.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, std::ptr::from_ref(&buffer).cast(), std::mem::size_of_val(&buffer) as libc::socklen_t); }
    client.set_write_timeout(Some(Duration::from_millis(250))).unwrap();
    let request = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"session.list\"}\n".repeat(20000);
    let _ = client.write_all(request.as_bytes());
    let _ = client.shutdown(std::net::Shutdown::Write);
    let mut descriptor = libc::pollfd { fd: client.as_raw_fd(), events: libc::POLLRDHUP, revents: 0 };
    // SAFETY: poll borrows one live pollfd for the duration of this call.
    let answered = unsafe { libc::poll(&mut descriptor, 1, 2000) };
    let ended = answered > 0 && descriptor.revents & libc::POLLRDHUP != 0;
    drop(client);
    provider.disconnect_everyone("The fixture has finished.");
    drop(server);
    std::thread::sleep(Duration::from_millis(300));
    std::fs::remove_dir_all(root).unwrap();
    assert!(ended, "a client that ended its input without authenticating held the blocked writer open");
}
