mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_page_watching_a_session_can_list_the_grant_it_gave() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "kept.txt", "content": "kept"}).to_string()),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new("page-grants");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "write it"}));
    let asked = until(&|frame| frame["type"] == "perm.request");
    let call_id = asked["call_id"].as_str().unwrap_or_default().to_string();
    assert!(!call_id.is_empty(), "the Write never asked, so nothing is measured: {asked}");
    send(serde_json::json!({"type": "perm.decide", "session_id": session, "call_id": call_id, "answer": "s"}));
    let _ = until(&|frame| frame["type"] == "event" && frame["event"]["type"] == "tool_result");
    send(serde_json::json!({"type": "session.grants", "session_id": session}));
    let listed = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    let _ = fixture.cli(&["daemon", "stop"]);

    let grants = listed["data"]["grants"].as_array().cloned().unwrap_or_default();
    assert!(
        grants.iter().any(|grant| grant["tool"] == "Write" && grant["id"].is_u64()),
        "the page cannot see the grant it just gave the session: {listed}"
    );
    assert_eq!(listed["data"]["unreadable_lines"], 0, "{listed}");
}
