use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use resolute::security::bridge::{Open, TUNNEL_OPEN};
use resolute::security::egress::Allowlist;

const BODY: &str = "REACHED-THE-ORIGIN";

const ROUNDS: usize = 1_000;

struct Origin {
    port: u16,
    reached: Arc<AtomicUsize>,
}

fn origin() -> Origin {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind origin");
    let port = listener.local_addr().expect("origin addr").port();
    let reached = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reached);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            counter.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                BODY.len(),
                BODY
            );
            let _ = stream.flush();
        }
    });
    Origin { port, reached }
}

fn door_for(port: u16) -> (Open, String) {
    let allowlist = Allowlist::parse(&[format!("127.0.0.1:{port}")]).expect("allowlist");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind door");
    let door = Open::on_listener(listener, allowlist).expect("open door");
    let address = door.door_url().trim_start_matches("http://").to_string();
    (door, address)
}

fn read_to_end(stream: &mut std::net::TcpStream) -> std::io::Result<Vec<u8>> {
    let mut got = Vec::new();
    let mut buffer = [0u8; 65_535];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Ok(got),
            Ok(n) => got.extend_from_slice(&buffer[..n]),
            Err(err) => return Err(err),
        }
    }
}

#[test]
fn gate_a_proxied_response_is_never_truncated() {
    let origin = origin();
    let (_door, address) = door_for(origin.port);

    let mut short = Vec::new();
    for round in 0..ROUNDS {
        let mut client = std::net::TcpStream::connect(&address).expect("dial the door");
        client
            .write_all(
                format!(
                    "GET http://127.0.0.1:{}/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                    origin.port
                )
                .as_bytes(),
            )
            .expect("send the request");
        let got = read_to_end(&mut client).unwrap_or_default();
        let text = String::from_utf8_lossy(&got).into_owned();
        if !text.contains(BODY) {
            short.push(format!("round {round}: {} bytes: {text:?}", got.len()));
        }
    }

    assert!(
        short.is_empty(),
        "{} of {ROUNDS} proxied responses were short. The door delivered part of \
         a page and closed cleanly, so the tool cannot tell it from a whole one:\n{}",
        short.len(),
        short.join("\n")
    );
    assert_eq!(
        origin.reached.load(Ordering::SeqCst),
        ROUNDS,
        "the origin was not reached once per round, so the bodies above did not \
         all come from it"
    );
}

#[test]
fn control_the_origin_still_resets_when_its_request_arrives_in_two_writes() {
    let origin = origin();
    let mut truncated = 0usize;
    for _ in 0..ROUNDS {
        let Ok(mut direct) = std::net::TcpStream::connect(("127.0.0.1", origin.port)) else {
            continue;
        };
        if direct
            .write_all(format!("GET http://127.0.0.1:{}/ HTTP/1.1\r\n", origin.port).as_bytes())
            .is_err()
        {
            continue;
        }
        let _ = direct.write_all(b"Host: 127.0.0.1\r\n\r\n");
        match read_to_end(&mut direct) {
            Ok(got) if String::from_utf8_lossy(&got).contains(BODY) => {}
            _ => truncated += 1,
        }
    }
    assert!(
        truncated > 0,
        "the fixture never produced a reset in {ROUNDS} tries, so \
         `gate_a_proxied_response_is_never_truncated` is not being asked the \
         question it was written for"
    );
}

#[test]
fn gate_a_connect_tunnel_carries_only_the_clients_own_bytes() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind origin");
    let port = listener.local_addr().expect("addr").port();
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut buffer = [0u8; 4_096];
        let n = stream.read(&mut buffer).unwrap_or(0);
        let _ = tx.send(buffer[..n].to_vec());
    });

    let allowlist = Allowlist::parse(&[format!("127.0.0.1:{port}")]).expect("allowlist");
    let door_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind door");
    let door = Open::on_listener(door_listener, allowlist).expect("open door");
    let address = door.door_url().trim_start_matches("http://").to_string();

    let mut client = std::net::TcpStream::connect(&address).expect("dial the door");
    client
        .write_all(
            format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")
                .as_bytes(),
        )
        .expect("send CONNECT");
    let mut opened = vec![0u8; TUNNEL_OPEN.len()];
    client.read_exact(&mut opened).expect("read the 200");
    assert_eq!(opened, TUNNEL_OPEN, "the door did not open the tunnel");

    const HELLO: &[u8] = b"\x16\x03\x01HELLO";
    client.write_all(HELLO).expect("send the hello");

    let first = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the origin saw nothing at all");
    assert_eq!(
        first,
        HELLO.to_vec(),
        "the origin's first tunnel bytes were not the client's own. A CONNECT \
         head is addressed to the proxy and the origin is behind a TLS \
         handshake, so anything of it that reaches the far end corrupts every \
         HTTPS call the door carries. Got: {:?}",
        String::from_utf8_lossy(&first)
    );
}

#[test]
fn gate_the_internal_door_verb_refuses_to_run_by_hand() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("__egress-door")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the binary");
    assert!(
        !output.status.success(),
        "the internal door verb reported success with no listener to serve"
    );
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        said.contains("internal plumbing") && said.contains("listening socket"),
        "it refused without saying why, so an operator who found the name in \
         `ps` learns nothing. It said: {said:?}"
    );
    assert!(
        !said.contains("usage: resolute run"),
        "the verb is not routed at all - this is the usage wall, not the door \
         refusing. {said:?}"
    );
}
