mod common;

use common::{FakeProvider, Fixture, Reply};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

fn send(wire: &mut UnixStream, message: serde_json::Value) {
    wire.write_all(format!("{message}\n").as_bytes()).unwrap();
}

fn sent_to_the_model(tag: &str, text: &str) -> Vec<serde_json::Value> {
    let provider = FakeProvider::start(vec![Reply::text("Heard."), Reply::text("Heard again.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let mut wire = UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
    wire.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
    let mut reader = BufReader::new(wire.try_clone().unwrap());
    send(
        &mut wire,
        serde_json::json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "test/model", "detach": false}),
    );
    let id = loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0, "the daemon closed the connection before it answered");
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        if frame["type"] == "reply" {
            break frame["data"]["session_id"].as_str().expect("a session id").to_string();
        }
        assert_ne!(frame["type"], "error", "the session did not start: {frame}");
    };
    send(&mut wire, serde_json::json!({"type": "input", "session_id": id, "text": text}));
    let begun = std::time::Instant::now();
    while provider.requests().is_empty() && begun.elapsed() < std::time::Duration::from_secs(30) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    let requests = provider.requests();
    assert!(!requests.is_empty(), "nothing typed on the page reached the model, so nothing is measured");
    requests
}

fn what_the_operator_said(request: &serde_json::Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn the_control_a_message_of_one_line_is_one_message() {
    let requests = sent_to_the_model("page-one-line", "only line");
    assert_eq!(requests.len(), 1, "the control failed: one line became {} turns", requests.len());
    assert!(what_the_operator_said(&requests[0]).iter().any(|said| said.contains("only line")), "the control failed: {}", requests[0]);
}

#[test]
fn a_message_written_over_two_lines_on_the_page_is_one_message() {
    let requests = sent_to_the_model("page-two-lines", "first line\nsecond line");
    assert_eq!(
        requests.len(),
        1,
        "a message written over two lines reached the model as {} turns: {:?}",
        requests.len(),
        requests.iter().map(what_the_operator_said).collect::<Vec<_>>()
    );
    assert!(
        what_the_operator_said(&requests[0]).iter().any(|said| said.contains("first line\nsecond line")),
        "the message did not arrive as it was written: {:?}",
        what_the_operator_said(&requests[0])
    );
}

#[test]
fn a_message_with_tabs_on_the_page_keeps_them() {
    let requests = sent_to_the_model("page-tabs", "build:\n\tcargo build\n\tcargo test");
    assert!(
        what_the_operator_said(&requests[0]).iter().any(|said| said.contains("build:\n\tcargo build\n\tcargo test")),
        "the tabs in the message were dropped on the way to the model: {:?}",
        what_the_operator_said(&requests[0])
    );
}
