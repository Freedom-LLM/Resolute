mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, Shutdown};
use std::time::{Duration, Instant};
use resolute::security::bridge::{Open, TUNNEL_OPEN, tunnel, Outbound};
use resolute::security::egress::Allowlist;

fn bounded_stream(stream: TcpStream) -> TcpStream {
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    stream
}

fn accept_within(listener: &TcpListener, duration: Duration) -> std::io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + duration;
    let result = loop {
        match listener.accept() {
            Ok((stream, _)) => break Ok(stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    break Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("no upstream connection reached {} before the accept deadline", listener.local_addr()?)));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => break Err(error),
        }
    };
    listener.set_nonblocking(false)?;
    let stream = result?;
    stream.set_nonblocking(false)?;
    Ok(bounded_stream(stream))
}

fn upstream_connection(listener: &TcpListener, client: &TcpStream) -> TcpStream {
    accept_within(listener, Duration::from_secs(5)).unwrap_or_else(|error| {
        client.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let mut reply = [0; 1024];
        let diagnostic = match client.peek(&mut reply) {
            Ok(0) => "the proxy closed the client connection".to_string(),
            Ok(count) => format!("proxy reply: {}", String::from_utf8_lossy(&reply[..count])),
            Err(cause) => format!("no readable proxy reply: {cause}"),
        };
        panic!("upstream accept failed: {error}; {diagnostic}")
    })
}

#[test]
fn an_upstream_accept_without_a_connection_has_a_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (done, ended) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = accept_within(&listener, Duration::from_millis(150));
        let _ = done.send((listener, result));
    });
    let (listener, result) = ended.recv_timeout(Duration::from_secs(1)).expect("a missing upstream connection outlived its accept deadline");
    worker.join().unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(error.to_string().contains("no upstream connection reached"));
    let address = listener.local_addr().unwrap();
    let mut client = bounded_stream(TcpStream::connect(address).unwrap());
    let mut accepted = accept_within(&listener, Duration::from_secs(1)).unwrap();
    client.write_all(b"ready").unwrap();
    let mut received = [0; 5];
    accepted.read_exact(&mut received).unwrap();
    assert_eq!(&received, b"ready", "the control failed: a real connection was not accepted after the timeout");
}

fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = bounded_stream(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
    (client, accept_within(&listener, Duration::from_secs(5)).unwrap())
}

#[test]
fn a_client_reset_releases_a_tunnel_to_a_silent_upstream() {
    let (client, bridge) = pair();
    let (upstream, origin) = pair();
    let (done, ended) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || { let _ = done.send(tunnel(bridge, upstream, true, Outbound::Everything)); });
    let linger = libc::linger { l_onoff: 1, l_linger: 0 };
    use std::os::fd::AsRawFd;
    // SAFETY: a live socket descriptor and an option with its actual size.
    assert_eq!(unsafe { libc::setsockopt(client.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, std::ptr::addr_of!(linger).cast(), std::mem::size_of_val(&linger) as libc::socklen_t) }, 0);
    drop(client);
    let released = ended.recv_timeout(Duration::from_secs(2)).is_ok();
    origin.shutdown(Shutdown::Both).unwrap();
    worker.join().unwrap();
    eprintln!("reset_client_silent_upstream_released={released}");
    assert!(released, "the silent upstream kept the tunnel open after its client reset");
}

#[test]
fn stopping_the_door_releases_its_silent_tunnel_and_joins_its_workers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let door_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let door_address = door_listener.local_addr().unwrap();
    let door = resolute::security::bridge::Door::adopt_listener(door_listener, Allowlist::parse(&[address.to_string()]).unwrap()).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&stop);
    let (done, ended) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || { door.serve_until(&flag); done.send(()).unwrap(); });
    let mut client = bounded_stream(TcpStream::connect(door_address).unwrap());
    client.write_all(format!("CONNECT {address} HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
    let mut origin = upstream_connection(&listener, &client);
    let mut ready = [0; TUNNEL_OPEN.len()];
    client.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, TUNNEL_OPEN);
    origin.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut byte = [0];
    let read = origin.read(&mut byte);
    let released = matches!(read, Ok(0)) || matches!(&read, Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset);
    let joined = ended.recv_timeout(Duration::from_secs(2)).is_ok();
    origin.shutdown(Shutdown::Both).unwrap();
    client.shutdown(Shutdown::Both).unwrap();
    worker.join().unwrap();
    eprintln!("stopped_door_silent_upstream_released={released} workers_joined={joined}");
    assert!(released, "the door stopped accepting but left its silent upstream connected");
    assert!(joined, "the stopped door did not join its connection workers");
}

#[test]
fn a_live_half_closed_client_can_receive_a_delayed_response() {
    let (mut client, bridge) = pair();
    let (upstream, mut origin) = pair();
    let worker = std::thread::spawn(move || tunnel(bridge, upstream, true, Outbound::Everything));
    client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    client.write_all(b"request").unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let responder = std::thread::spawn(move || {
        let mut request = Vec::new();
        origin.read_to_end(&mut request).unwrap();
        assert_eq!(request, b"request");
        std::thread::sleep(Duration::from_millis(2500));
        origin.write_all(b"response").unwrap();
        origin.shutdown(Shutdown::Both).unwrap();
    });
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    responder.join().unwrap();
    worker.join().unwrap().unwrap();
    eprintln!("live_half_closed_client_delayed_response={}", response == b"response");
    assert_eq!(response, b"response");
}

#[test]
fn an_upstream_close_releases_the_outbound_join_with_a_live_client() {
    let (client, bridge) = pair();
    let (upstream, origin) = pair();
    let (done, ended) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || { let _ = done.send(tunnel(bridge, upstream, true, Outbound::Everything)); });
    origin.shutdown(Shutdown::Both).unwrap();
    let released = ended.recv_timeout(Duration::from_secs(2)).is_ok();
    client.shutdown(Shutdown::Both).unwrap();
    worker.join().unwrap();
    eprintln!("closed_upstream_live_client_join_released={released}");
    assert!(released, "the outbound join kept the tunnel open after its upstream closed");
}

#[test]
fn a_reset_http_client_releases_a_silent_response() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let door = Open::on_listener(TcpListener::bind("127.0.0.1:0").unwrap(), Allowlist::parse(&[address.to_string()]).unwrap()).unwrap();
    let mut client = bounded_stream(TcpStream::connect(door.door_url().trim_start_matches("http://")).unwrap());
    client.write_all(format!("GET http://{address}/ HTTP/1.1\r\nHost: {}\r\n\r\n", address.ip()).as_bytes()).unwrap();
    let mut origin = upstream_connection(&listener, &client);
    origin.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        origin.read_exact(&mut byte).unwrap();
        head.extend_from_slice(&byte);
    }
    let linger = libc::linger { l_onoff: 1, l_linger: 0 };
    use std::os::fd::AsRawFd;
    // SAFETY: a live socket descriptor and an option with its actual size.
    assert_eq!(unsafe { libc::setsockopt(client.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, std::ptr::addr_of!(linger).cast(), std::mem::size_of_val(&linger) as libc::socklen_t) }, 0);
    drop(client);
    let mut byte = [0];
    let read = origin.read(&mut byte);
    let released = matches!(read, Ok(0)) || matches!(&read, Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset);
    origin.shutdown(Shutdown::Both).unwrap();
    drop(door);
    eprintln!("reset_http_client_silent_response_released={released}");
    assert!(released, "a silent HTTP response stayed connected after its client reset");
}

#[test]
fn a_reset_connection_does_not_cancel_another_live_download() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let door = Open::on_listener(TcpListener::bind("127.0.0.1:0").unwrap(), Allowlist::parse(&[address.to_string()]).unwrap()).unwrap();
    let connect = || {
        let mut client = bounded_stream(TcpStream::connect(door.door_url().trim_start_matches("http://")).unwrap());
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client.write_all(format!("CONNECT {address} HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
        let origin = upstream_connection(&listener, &client);
        let mut ready = [0; TUNNEL_OPEN.len()];
        client.read_exact(&mut ready).unwrap();
        assert_eq!(&ready, TUNNEL_OPEN);
        (client, origin)
    };
    let (first, mut first_origin) = connect();
    let (mut second, mut second_origin) = connect();
    let linger = libc::linger { l_onoff: 1, l_linger: 0 };
    use std::os::fd::AsRawFd;
    // SAFETY: a live socket descriptor and an option with its actual size.
    assert_eq!(unsafe { libc::setsockopt(first.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, std::ptr::addr_of!(linger).cast(), std::mem::size_of_val(&linger) as libc::socklen_t) }, 0);
    drop(first);
    first_origin.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut byte = [0];
    let first_read = first_origin.read(&mut byte);
    let first_released = matches!(first_read, Ok(0)) || matches!(&first_read, Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset);
    std::thread::sleep(Duration::from_millis(2500));
    let wrote = second_origin.write_all(b"live");
    let mut response = [0; 4];
    let read = second.read_exact(&mut response);
    first_origin.shutdown(Shutdown::Both).unwrap();
    second_origin.shutdown(Shutdown::Both).unwrap();
    second.shutdown(Shutdown::Both).unwrap();
    drop(door);
    eprintln!("reset_connection_released={first_released} other_live_download_preserved={}", wrote.is_ok() && read.is_ok() && response == *b"live");
    assert!(first_released, "the reset connection was retained");
    wrote.unwrap();
    read.unwrap();
    assert_eq!(&response, b"live");
}
