mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

fn a_cron_far_from_now() -> String {
    let hour = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 3600 + 12) % 24;
    format!("0 {hour} * * *")
}

fn ask(socket: &std::path::Path, message: serde_json::Value) -> serde_json::Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(40))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: serde_json::Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

#[test]
fn a_test_run_the_daemon_refused_is_answered_as_refused() {
    let fixture = Fixture::new("automation-refused");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n",
    );
    let project_layer = fixture.project().join(".resolute");
    std::fs::create_dir_all(&project_layer).unwrap();
    std::fs::write(project_layer.join("config.toml"), "this is = = not toml\n").unwrap();
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");

    let created = ask(
        &socket,
        serde_json::json!({"type": "store", "store": "automations", "action": "create", "args": {
            "name": "nightly", "cron": a_cron_far_from_now(), "instructions": "say hi", "delivery": "dashboard"
        }}),
    );
    let id = created["data"]["id"]
        .as_i64()
        .or_else(|| created["data"]["automation"]["id"].as_i64())
        .unwrap_or_else(|| panic!("the automation was not created, so nothing below is measured: {created}"));
    let answer = ask(&socket, serde_json::json!({"type": "automation.test", "id": id}));
    let _ = fixture.cli(&["daemon", "stop"]);

    let outcome = answer["data"]["outcome"].as_str().unwrap_or_default();
    assert!(
        outcome.contains("did not start"),
        "the control: the run was not refused, so the flag below is not measured: {answer}"
    );
    assert_eq!(
        answer["data"]["refused"], true,
        "a run the daemon refused is answered in the shape of a run that started: {answer}"
    );
}

#[test]
fn a_run_the_operator_ends_mid_work_is_failed_and_keeps_nothing_as_its_result() {
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool_saying("Starting by reading the notes.", "Read", &serde_json::json!({"path": "notes.md"}).to_string()),
            Reply::text("The night was quiet."),
        ],
        0,
        std::time::Duration::from_secs(6),
    );
    let fixture = Fixture::new("automation-ended");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    std::fs::write(fixture.project().join("notes.md"), "nothing happened\n").unwrap();
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let created = ask(&socket, serde_json::json!({"type": "store", "store": "automations", "action": "create", "args": {
        "name": "nightly", "cron": a_cron_far_from_now(), "instructions": "Summarize the night.", "delivery": "dashboard"
    }}));
    let id = created["data"]["id"].as_i64().expect("the automation's id");
    let fired = ask(&socket, serde_json::json!({"type": "automation.test", "id": id}));
    let outcome = fired["data"]["outcome"].as_str().unwrap_or_default().to_string();
    let session = outcome.split_whitespace().find(|word| word.starts_with("s_")).expect("the session the run opened").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let answered_before_the_end = provider.requests().len();
    let ended = ask(&socket, serde_json::json!({"type": "end", "session_id": session}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut run = serde_json::Value::Null;
    while std::time::Instant::now() < deadline {
        run = ask(&socket, serde_json::json!({"type": "store", "store": "automations", "action": "runs", "args": {"limit": 1}}))["data"]["runs"][0].clone();
        if run["state"] != "started" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let kept = common::reads::must_read(std::path::Path::new(run["result_path"].as_str().expect("the run names its kept copy")));
    assert_eq!(ended["type"], "reply", "the control failed: the end was refused: {ended}");
    assert_eq!(answered_before_the_end, 1, "the control failed: the end was not sent while the session's first model call was held, so it did not end the run mid-work");
    assert_eq!(run["state"], "failed", "a run the operator ended mid-work reads as a run that did its work: {run}");
    assert!(run["detail"].as_str().is_some_and(|detail| detail.contains("ended by the operator")), "{run}");
    assert!(!kept.contains("## Result"), "what the session said before the operator ended it was kept as its result:\n{kept}");
}
