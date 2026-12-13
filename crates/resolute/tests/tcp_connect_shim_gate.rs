use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn exchange(arguments: &[&str], authority: &str, expect_connect: bool) -> std::process::Output {
    exchange_with_family(arguments, authority, expect_connect, None)
}

fn exchange_with_family(arguments: &[&str], authority: &str, expect_connect: bool, family: Option<&str>) -> std::process::Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut command = Command::new(
        std::env::var_os("RESOLUTE_TEST_EXECUTABLE")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_resolute").into()),
    );
    command.arg("__tcp")
    .args(arguments)
    .env(
        "RESOLUTE_CONNECT_MATERIAL",
        serde_json::json!({"port":port,"authority":authority,"token":"disposable-tcp-capability"})
            .to_string(),
    )
    .env_remove("RESOLUTE_TCP_FAMILY")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    if let Some(family) = family { command.env("RESOLUTE_TCP_FAMILY", family); }
    let mut child = command.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(b"approved-bytes");
    let until = Instant::now() + Duration::from_secs(4);
    let mut accepted: Option<TcpStream> = None;
    while Instant::now() < until {
        match listener.accept() {
            Ok((stream, _)) => {
                accepted = Some(stream);
                break;
            }
            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
                if child.try_wait().unwrap().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(why) => panic!("the TCP control listener failed: {why}"),
        }
    }
    let reached = accepted.is_some();
    if let Some(mut stream) = accepted {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
            assert!(head.len() < 32768);
        }
        let head = String::from_utf8(head).unwrap();
        assert!(head.starts_with(&format!(
            "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Basic "
        )));
        assert!(!head.contains("Resolute-SSH:"));
        stream.write_all(b"HTTP/1.1 200 Connected\r\n\r\n").unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        if !arguments.contains(&"-z") {
            assert_eq!(bytes, b"approved-bytes");
            stream.write_all(&bytes).unwrap();
        }
    }
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the TCP shim did not terminate");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(
        reached,
        expect_connect,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("disposable-tcp-capability"));
    output
}
#[test]
fn a_plain_tcp_client_uses_the_approved_authenticated_door_and_preserves_bytes() {
    for (arguments, authority) in [
        (vec!["private.example", "9000"], "private.example:9000"),
        (vec!["PRIVATE.EXAMPLE", "09000"], "private.example:9000"),
        (vec!["-6", "fd00::2", "9000"], "[fd00::2]:9000"),
    ] {
        let output = exchange(&arguments, authority, true);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"approved-bytes");
    }
    let output = exchange(
        &["-z", "private.example", "9000"],
        "private.example:9000",
        true,
    );
    assert!(output.status.success());
    eprintln!(
        "measured raw TCP stdio, authenticated literal authority, IPv6 and connect-only probes"
    );
}
#[test]
fn listening_udp_and_second_destinations_never_reach_the_door() {
    for arguments in [
        vec!["-l", "private.example", "9000"],
        vec!["-u", "private.example", "9000"],
        vec!["other.example", "9000"],
        vec!["private.example", "9001"],
        vec!["-w", "0", "private.example", "9000"],
    ] {
        let output = exchange(&arguments, "private.example:9000", false);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("operator"));
    }
    eprintln!(
        "measured listener, UDP, invalid timeout and second-destination refusal before dialing"
    );
}

#[test]
fn approved_peer_family_controls_dns_authorities_before_dialing() {
    for (family, matching, mismatched) in [("4", "-4", "-6"), ("6", "-6", "-4")] {
        let output = exchange_with_family(&[matching, "private.example", "9000"], "private.example:9000", true, Some(family));
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.stdout, b"approved-bytes");
        let output = exchange_with_family(&[mismatched, "private.example", "9000"], "private.example:9000", false, Some(family));
        assert!(!output.status.success());
    }
    eprintln!("measured approved IPv4 and IPv6 peers behind DNS authorities and mismatched-family refusal before dialing");
}
