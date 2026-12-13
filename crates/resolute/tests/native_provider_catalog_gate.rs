use resolute::gateway::BackendAdapter;
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

#[test]
fn the_provider_check_reaches_the_model_list_the_native_adapter_reads() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let peer = std::thread::spawn(move || {
        let mut paths = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        while paths.len() < 2 {
            let (mut socket, _) = loop {
                match listener.accept() {
                    Ok(socket) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "missing request");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap().to_string();
            let mut version = false;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header == "\r\n" || header.is_empty() { break; }
                version |= header.to_ascii_lowercase().starts_with("anthropic-version:");
            }
            assert!(version, "native listing must use the provider's version header");
            let (status, body) = if path == "/v1/models" {
                ("200 OK", r#"{"data":[{"id":"native-model","type":"model","display_name":"Native"}]}"#)
            } else {
                ("404 Not Found", r#"{"error":{"message":"Use /v1/models"}}"#)
            };
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            paths.push(path);
        }
        paths
    });
    let base = format!("http://127.0.0.1:{port}");
    let adapter = resolute::gateway::anthropic::Adapter::new(&base, None, 3).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let models = runtime.block_on(adapter.list_models()).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "native-model");
    let checked = resolute::daemon::models::reach_a_provider(None, "anthropic", &base, "");
    let paths = peer.join().unwrap();
    eprintln!("requested paths: {paths:?}; check: {checked:?}");
    assert!(checked.is_ok(), "provider check rejects the native adapter's model-list endpoint");
    assert_eq!(paths, vec!["/v1/models", "/v1/models"]);
}
