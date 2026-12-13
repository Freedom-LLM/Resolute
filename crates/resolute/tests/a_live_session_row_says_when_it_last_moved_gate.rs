mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_session_the_daemon_holds_is_listed_with_the_time_its_log_last_moved() {
    let provider = FakeProvider::start(vec![Reply::text("Heard.")]);
    let fixture = Fixture::new("live-row-when");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    fixture.made_a_project(&fixture.project());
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
    send(serde_json::json!({"type": "input", "session_id": session, "text": "say something"}));
    let _ = until(&|frame| frame["type"] == "event" && frame["event"]["type"] == "model_turn");
    let _ = until(&|frame| frame["type"] == "state" && frame["state"] == "waiting_user_input");
    std::thread::sleep(std::time::Duration::from_millis(500));
    let last = fixture
        .events()
        .iter()
        .filter(|event| event["session"] == session.as_str())
        .filter_map(|event| event["ts"].as_str().map(str::to_string))
        .next_back()
        .unwrap_or_default();
    send(serde_json::json!({"type": "projects"}));
    let projects = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    send(serde_json::json!({"type": "list", "all": true}));
    let listed = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(!last.is_empty(), "the session's log holds no timed event, so nothing is measured");
    let rows = listed["data"]["sessions"].as_array().cloned().unwrap_or_default();
    let row = rows
        .iter()
        .find(|row| row["session_id"] == session.as_str())
        .cloned()
        .unwrap_or_else(|| panic!("the session is not listed: {listed}"));
    assert_eq!(row["live"], true, "the control failed: the daemon does not hold the session it is driving: {row}");
    assert_eq!(
        row["last_activity"].as_str(),
        Some(last.as_str()),
        "the session list says nothing of when a session the daemon holds last moved, and its log says {last}: {row}"
    );
    let held = projects["data"]["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|project| project["rows"].as_array().cloned().unwrap_or_default())
        .find(|row| row["session_id"] == session.as_str())
        .unwrap_or_else(|| panic!("the session is in no project: {projects}"));
    assert_eq!(
        held["last_activity"].as_str(),
        Some(last.as_str()),
        "the Projects page is given no time for a session the daemon holds, and its log says {last}: {held}"
    );
    let project = projects["data"]["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|project| project["rows"].as_array().is_some_and(|rows| rows.iter().any(|row| row["session_id"] == session.as_str())))
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        project["last_activity"].as_str(),
        Some(last.as_str()),
        "a project whose only session is live is sorted as if nothing in it had ever moved: {project}"
    );
}
