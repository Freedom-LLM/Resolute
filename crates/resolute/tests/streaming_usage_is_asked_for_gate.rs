mod common;

use common::Fixture;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn read_request(stream: &mut std::net::TcpStream) -> (String, String) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut len = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut body).unwrap();
    }
    (request_line, String::from_utf8_lossy(&body).into_owned())
}

fn send(stream: &mut std::net::TcpStream, content_type: &str, payload: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nCache-Control: no-cache\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn spawn_openai_compatible_provider() -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(AtomicBool::new(false));
    let asked_for_thread = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (request_line, body) = read_request(&mut stream);
            if request_line.starts_with("GET") {
                if request_line.contains("/models") {
                    send(
                        &mut stream,
                        "application/json",
                        r#"{"object":"list","data":[{"id":"test/model","object":"model","context_length":8192}]}"#,
                    );
                } else {
                    send(&mut stream, "application/json", "{}");
                }
                continue;
            }
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let include_usage = parsed
                .get("stream_options")
                .and_then(|o| o.get("include_usage"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if include_usage {
                asked_for_thread.store(true, Ordering::SeqCst);
            }
            let mut sse = String::new();
            sse.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"hello\"}}]}\n\n");
            sse.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
            if include_usage {
                sse.push_str("data: {\"choices\":[],\"usage\":{\"prompt_tokens\":321,\"completion_tokens\":9,\"total_tokens\":330}}\n\n");
            }
            sse.push_str("data: [DONE]\n\n");
            send(&mut stream, "text/event-stream", &sse);
        }
    });
    (format!("http://127.0.0.1:{port}/v1"), asked)
}

#[test]
fn a_streaming_turn_reports_a_token_count_from_an_openai_compatible_provider() {
    let (base_url, _asked) = spawn_openai_compatible_provider();
    let fixture = Fixture::new("streamusage");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base_url}\"\n\
         api_key = \"test-key-that-is-long-enough\"\n"
    ));

    let said = fixture.cli(&["run", "say hello"]).all();

    let events = fixture.events();
    let turn = events
        .iter()
        .find(|e| e["type"].as_str() == Some("model_turn"))
        .unwrap_or_else(|| panic!("no model_turn was logged: {said}\n{events:#?}"));
    let tokens_in = turn["payload"]["tokens_in"].as_u64().unwrap_or(0);
    assert!(
        tokens_in > 0,
        "the turn came back with zero prompt tokens, so Resolute never asked a \
         spec-following provider for usage and its occupancy will stay zero for \
         ever: {said}\n{turn}"
    );
    assert_eq!(
        tokens_in, 321,
        "the usage the provider sent did not reach the turn record: {turn}"
    );
    assert!(
        turn["payload"].get("usage_not_asked").is_none(),
        "a turn that asked for usage is recorded as not having asked: {turn}"
    );
    assert!(
        !said.contains("refused the request to report token usage"),
        "an endpoint that reported usage was said to refuse it: {said}"
    );
}
