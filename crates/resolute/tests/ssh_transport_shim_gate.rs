use base64::Engine;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn read_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 5];
    stream.read_exact(&mut head).unwrap();
    let length = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
    assert!(length <= 1024 * 1024);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (head[0], body)
}

fn frame(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut frame = vec![tag];
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(body);
    frame
}

fn exchange(reply: &[u8]) -> std::process::Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let arguments = ["-p", "2222", "ops@private.example", "printf remote-output"];
    let token = "disposable-ssh-capability";
    let mut child = Command::new(
        std::env::var_os("RESOLUTE_TEST_EXECUTABLE")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_resolute").into()),
    )
    .arg("__ssh")
    .args(arguments)
    .env(
        "RESOLUTE_CONNECT_MATERIAL",
        serde_json::json!({
            "port":listener.local_addr().unwrap().port(),
            "authority":"private.example:2222", "token":token,
        })
        .to_string(),
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"client-input")
        .unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    let mut accepted = None;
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
            Err(why) => panic!("the SSH shim control could not accept: {why}"),
        }
    }
    let Some(mut stream) = accepted else {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "the SSH shim never reached the listening door: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
        assert!(head.len() < 32768);
    }
    let head = String::from_utf8(head).unwrap();
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&arguments).unwrap());
    let credential = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
    assert_eq!(
        head,
        format!(
            "CONNECT private.example:2222 HTTP/1.1\r\nHost: private.example:2222\r\nProxy-Authorization: Basic {credential}\r\nResolute-SSH: {encoded}\r\n\r\n"
        )
    );
    stream
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .unwrap();
    let mut input = Vec::new();
    loop {
        let (tag, body) = read_frame(&mut stream);
        match tag {
            0 => input.extend_from_slice(&body),
            1 => {
                assert!(body.is_empty());
                break;
            }
            _ => panic!("the shim sent an invalid input frame"),
        }
    }
    assert_eq!(input, b"client-input");
    stream.write_all(reply).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the SSH shim did not stop after its response");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains(token));
    output
}

#[test]
fn the_ssh_shim_preserves_each_output_stream_and_the_remote_exit_status() {
    let mut reply = frame(2, b"remote-output");
    reply.extend(frame(3, b"remote-error"));
    reply.extend(frame(4, &7i32.to_be_bytes()));
    let output = exchange(&reply);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"remote-output");
    assert_eq!(output.stderr, b"remote-error");
    eprintln!(
        "measured authenticated SSH shim argv, framed stdin/EOF, independent stdout/stderr and exit status"
    );
}

#[test]
fn a_missing_or_malformed_transport_exit_is_never_successful() {
    for reply in [
        Vec::new(),
        frame(4, &[0]),
        frame(9, b"unexpected"),
        vec![2, 255, 255, 255, 255],
    ] {
        let output = exchange(&reply);
        assert!(!output.status.success());
    }
    eprintln!(
        "measured missing, truncated, unknown and oversized response failures without reporting successful SSH execution"
    );
}
