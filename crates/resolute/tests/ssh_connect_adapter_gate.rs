use base64::Engine;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn adapter_reply(response: &[u8], input: &[u8]) -> (std::process::Output, Vec<u8>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let token = "disposable-connect-capability";
    let material =
        serde_json::json!({"port":port,"authority":"private.example:2222","token":token})
            .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("__connect")
        .env("RESOLUTE_CONNECT_MATERIAL", material)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    let mut connected = None;
    while Instant::now() < until {
        match listener.accept() {
            Ok((stream, _)) => {
                connected = Some(stream);
                break;
            }
            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
                if child.try_wait().unwrap().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(why) => panic!("the loopback control failed: {why}"),
        }
    }
    let Some(mut stream) = connected else {
        let output = child.wait_with_output().unwrap();
        panic!(
            "the house CONNECT adapter never connected: {}",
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
    let credential = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
    assert_eq!(
        String::from_utf8(head).unwrap(),
        format!(
            "CONNECT private.example:2222 HTTP/1.1\r\nHost: private.example:2222\r\nProxy-Authorization: Basic {credential}\r\n\r\n"
        )
    );
    stream.write_all(response).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut sent = Vec::new();
    let _ = stream.read_to_end(&mut sent);
    drop(stream);
    let output = child.wait_with_output().unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains(token));
    (output, sent)
}

#[test]
fn a_house_connect_adapter_authenticates_and_preserves_the_tunnel_bytes() {
    let (output, sent) = adapter_reply(
        b"HTTP/1.1 200 Connection established\r\n\r\nremote-banner",
        b"client-banner",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"remote-banner");
    assert_eq!(sent, b"client-banner");
}

#[test]
fn a_refused_or_incomplete_connect_never_sends_client_bytes() {
    for response in [
        b"HTTP/1.1 403 Forbidden\r\n\r\n".as_slice(),
        b"HTTP/1.1 200 Connection established\r\n".as_slice(),
        b"HTTP/1.1 2000 Invalid\r\n\r\n".as_slice(),
    ] {
        let (output, sent) = adapter_reply(response, b"private-client-input");
        assert!(!output.status.success());
        assert!(
            sent.is_empty(),
            "input was sent before a valid complete CONNECT response"
        );
        assert!(output.stdout.is_empty());
    }
}

fn observed_material(authority: &str) -> (std::process::Output, Vec<u8>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let material = serde_json::json!({
        "port": listener.local_addr().unwrap().port(),
        "authority": authority,
        "token": "disposable-connect-capability",
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("__connect")
        .env("RESOLUTE_CONNECT_MATERIAL", material.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    let mut received = Vec::new();
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                while !received.ends_with(b"\r\n\r\n")
                    && received.len() < 32768
                    && Instant::now() < until
                {
                    let mut byte = [0];
                    match stream.read(&mut byte) {
                        Ok(0) => break,
                        Ok(_) => received.push(byte[0]),
                        Err(why)
                            if matches!(
                                why.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            break;
                        }
                        Err(why) => panic!(
                            "the material observer could not read its accepted connection: {why}"
                        ),
                    }
                }
                let _ = stream.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n");
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => (),
            Err(why) => panic!("the material observer could not accept a connection: {why}"),
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the material observer exceeded its deadline");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    (child.wait_with_output().unwrap(), received)
}

#[test]
fn connect_material_cannot_inject_a_second_request() {
    let (control, received) = observed_material("private.example:22");
    assert!(
        control.status.success(),
        "{}",
        String::from_utf8_lossy(&control.stderr)
    );
    assert!(
        received.starts_with(b"CONNECT private.example:22 HTTP/1.1\r\n"),
        "the listening control did not observe the clean CONNECT request"
    );
    let (output, received) = observed_material("private.example:22\r\nInjected: value");
    assert!(
        received.is_empty(),
        "invalid authority reached the listening door: {}",
        String::from_utf8_lossy(&received)
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("The approved CONNECT material is missing or invalid."),
        "the authority was refused for the wrong reason: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    eprintln!(
        "measured a listening clean-authority control and zero emitted bytes for CRLF-injected material with the explicit validation refusal"
    );
}

#[path = "common/enforcement.rs"]
mod enforcement;

#[test]
fn the_connect_adapter_carries_a_real_private_ssh_daemon_banner() {
    use std::os::unix::fs::PermissionsExt;
    let fixture_root = resolute::storage::scratch::root();
    if enforcement::free_bytes(&fixture_root) < enforcement::SCRATCH_FLOOR + 4096 {
        enforcement::stood_down(
            "private SSH daemon adapter",
            Some("the fixture filesystem would fall below the 10.5 GiB floor"),
            "ssh_connect_adapter_gate after the operator frees fixture space",
        );
        return;
    }
    let Some(address) = resolute::security::local::interface_addresses()
        .unwrap()
        .into_iter()
        .find(|address| matches!(address,std::net::IpAddr::V4(ip) if ip.is_private()))
    else {
        enforcement::stood_down(
            "private SSH daemon adapter",
            Some("this host has no private IPv4 interface"),
            "ssh_connect_adapter_gate on the LAN build host with openssh-server installed",
        );
        return;
    };
    if !std::path::Path::new("/usr/sbin/sshd").is_file() {
        enforcement::stood_down(
            "private SSH daemon adapter",
            Some("openssh-server is not installed"),
            "ssh_connect_adapter_gate on the LAN build host with openssh-server installed",
        );
        return;
    }
    struct Fixture {
        root: std::path::PathBuf,
        child: Option<std::process::Child>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Some(child) = self.child.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    let root = resolute::storage::scratch::root().join(format!(
        "ssh-banner-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut fixture = Fixture {
        root: root.clone(),
        child: None,
    };
    let key = root.join("host");
    assert!(
        Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&key)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let reservation = TcpListener::bind((address, 0)).unwrap();
    let port = reservation.local_addr().unwrap().port();
    drop(reservation);
    let config = root.join("sshd.conf");
    std::fs::write(&config,format!("Port {port}\nListenAddress {address}\nHostKey {}\nPidFile {}\nAuthorizedKeysFile none\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\n",key.display(),root.join("pid").display())).unwrap();
    fixture.child = Some(
        Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(config)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::new(address, port),
            Duration::from_millis(50),
        )
        .is_ok()
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "the disposable private sshd never listened"
        );
        if fixture
            .child
            .as_mut()
            .unwrap()
            .try_wait()
            .unwrap()
            .is_some()
        {
            let output = fixture.child.take().unwrap().wait_with_output().unwrap();
            panic!(
                "the disposable sshd failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let door = listener.local_addr().unwrap().port();
    let policy =
        resolute::security::egress::Allowlist::parse(&[format!("{address}:{port}")]).unwrap();
    let bridge = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        resolute::security::bridge::answer_one_connection(stream, &policy).unwrap();
    });
    let material=serde_json::json!({"port":door,"authority":format!("{address}:{port}"),"token":"disposable-banner-capability"}).to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("__connect")
        .env("RESOLUTE_CONNECT_MATERIAL", material)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"SSH-2.0-connect-probe\r\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    bridge.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.starts_with(b"SSH-2.0-OpenSSH_"),
        "the tunnel never carried the real daemon's banner"
    );
    eprintln!(
        "measured real sshd banner through HTTP CONNECT on {address}:{port}; disposable host key and daemon removed on drop"
    );
}
