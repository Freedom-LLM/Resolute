mod common;

use common::Fixture;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

fn read_request(stream: &mut std::net::TcpStream) -> (String, String) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut len = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 { break; }
        if line == "\r\n" || line == "\n" { break; }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; len];
    if len > 0 { reader.read_exact(&mut body).unwrap(); }
    (request_line, String::from_utf8_lossy(&body).into_owned())
}

fn raw(stream: &mut std::net::TcpStream, status: u16, ct: &str, payload: &str) {
    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {ct}\r\nCache-Control: no-cache\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(), payload
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn spawn_strict_provider() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (line, body) = read_request(&mut stream);
            if line.starts_with("GET") {
                if line.contains("/models") {
                    raw(&mut stream, 200, "application/json",
                        r#"{"object":"list","data":[{"id":"test/model","object":"model"}]}"#);
                } else {
                    raw(&mut stream, 200, "application/json", "{}");
                }
                continue;
            }
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            if parsed.get("stream_options").is_some() {
                raw(&mut stream, 400, "application/json",
                    r#"{"error":{"message":"Unrecognized request argument: stream_options","type":"invalid_request_error"}}"#);
            } else {
                let sse = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n\
                           data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                           data: [DONE]\n\n";
                raw(&mut stream, 200, "text/event-stream", sse);
            }
        }
    });
    format!("http://127.0.0.1:{port}/v1")
}

#[test]
fn a_turn_survives_an_endpoint_that_refuses_the_usage_option() {
    let base_url = spawn_strict_provider();
    let fixture = Fixture::new("strictusage");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base_url}\"\n\
         api_key = \"test-key-that-is-long-enough\"\n"
    ));

    let run = fixture.cli(&["run", "say hello"]);
    let said = run.all();
    assert!(
        run.ok,
        "an endpoint that refuses stream_options failed the whole turn instead of retrying without it: {said}"
    );

    let events = fixture.events();
    assert!(
        events.iter().any(|e| e["type"].as_str() == Some("model_turn")),
        "the turn never completed against a strict endpoint: {events:#?}"
    );
    assert!(
        !events.iter().any(|e| e["type"].as_str() == Some("error")),
        "asking for usage left an error on a strict endpoint rather than degrading to no usage: {events:#?}"
    );
    let turn = events
        .iter()
        .find(|e| e["type"].as_str() == Some("model_turn"))
        .unwrap();
    assert_eq!(
        turn["payload"]["usage_not_asked"],
        serde_json::Value::Bool(true),
        "the turn was sent without the usage request and its record does not say so: {turn}"
    );
    assert!(
        said.contains("refused the request to report token usage"),
        "the operator was never told the endpoint refused to report usage, so every \
         count after this reads as missing for no reason: {said}"
    );
}
