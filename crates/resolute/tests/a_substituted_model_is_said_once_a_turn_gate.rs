mod common;

use common::{Fixture, Reply, read_http_message};
use std::io::Write;

fn a_provider_that_serves_another_model(replies: Vec<Reply>, served: &'static str) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let port = listener.local_addr().unwrap().port();
    let answered = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&answered);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let Some((request_line, _, body)) = read_http_message(&mut stream) else { continue };
            if !request_line.starts_with("POST") {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let streaming = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("stream").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
            let index = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let reply = replies.get(index).unwrap_or_else(|| replies.last().unwrap());
            let marked = format!("{{\"model\":\"{served}\",\"choices\"");
            let (kind, payload) = if streaming {
                ("text/event-stream", reply.sse().replace("{\"choices\"", &marked))
            } else {
                ("application/json", reply.json().replacen("{\"choices\"", &marked, 1))
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                )
                .as_bytes(),
            );
        }
    });
    (format!("http://127.0.0.1:{port}/v1"), answered)
}

#[test]
fn a_model_the_provider_substituted_is_said_once_in_a_turn_of_several_cycles() {
    let fixture = Fixture::new("served-once");
    std::fs::write(fixture.project().join("notes.txt"), "a line\n").unwrap();
    let (base_url, answered) = a_provider_that_serves_another_model(
        vec![
            Reply::tool("Read", "{\"path\":\"notes.txt\"}"),
            Reply::tool("Read", "{\"path\":\"notes.txt\"}"),
            Reply::text("Read it twice."),
        ],
        "other/substitute",
    );
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base_url}\"\n\
         api_key = \"tk-gate-served-0001\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "read the notes twice"], "");
    let screen = run.all();
    assert_eq!(
        answered.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "the turn did not run three model cycles, so nothing here was measured:\n{screen}"
    );
    assert!(screen.contains("Read it twice."), "the turn did not finish:\n{screen}");
    let said = screen.matches("other/substitute").count();
    assert_eq!(
        said,
        1,
        "a substitution the provider made on every cycle of one turn was said {said} times:\n{screen}"
    );
}
