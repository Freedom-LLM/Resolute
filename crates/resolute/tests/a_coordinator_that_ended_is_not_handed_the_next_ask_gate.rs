mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

fn ask(socket: &std::path::Path, message: Value) -> Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

#[test]
fn an_ask_after_the_coordinator_session_failed_starts_a_coordinator_that_works() {
    let fixture = Fixture::new("coordinator-after-failure");
    let provider = FakeProvider::start(vec![
        Reply::failure(200, "data: {this is not a reply any backend sends\n\n"),
        Reply::text("The board is read."),
    ]);
    fixture.write_config(&format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key-that-is-long\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let path = fixture.project().canonicalize().unwrap().display().to_string();
    assert_eq!(ask(&socket, json!({"type": "project.create", "path": path}))["type"], "reply");

    let first = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board."}));
    let first_id = first["data"]["session_id"].as_str().unwrap_or_else(|| panic!("{first}")).to_string();
    assert_eq!(first["data"]["started"], true, "control: the first ask did not start a coordinator: {first}");

    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let status = ask(&socket, json!({"type": "status", "session_id": first_id}));
        if status["data"]["state"] == "failed" {
            break;
        }
        assert!(Instant::now() < until, "control: the coordinator whose model answered nothing never failed: {status}");
        std::thread::sleep(Duration::from_millis(50));
    }

    let second = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board again."}));
    assert_eq!(second["type"], "reply", "{second}");
    assert_ne!(
        second["data"]["session_id"].as_str(),
        Some(first_id.as_str()),
        "the ask was handed to a coordinator whose session had already failed, where nothing runs: {second}"
    );
    assert_eq!(second["data"]["started"], true, "{second}");

    let until = Instant::now() + Duration::from_secs(30);
    while provider.requests().len() < 2 {
        assert!(Instant::now() < until, "the second ask never reached the model");
        std::thread::sleep(Duration::from_millis(50));
    }
    fixture.stop_daemon();
}

#[test]
fn an_ask_with_an_unreadable_record_of_coordinators_starts_nothing_and_says_why() {
    let fixture = Fixture::new("coordinators-unreadable");
    let provider = FakeProvider::start(vec![Reply::text("The board is read.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key-that-is-long\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let path = fixture.project().canonicalize().unwrap().display().to_string();
    assert_eq!(ask(&socket, json!({"type": "project.create", "path": path}))["type"], "reply");
    std::fs::write(fixture.home().join("coordinators.json"), "this is not a record").unwrap();

    let asked = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board."}));
    assert_eq!(asked["type"], "error", "an ask was taken while the record of coordinators could not be read: {asked}");
    assert!(asked["message"].as_str().is_some_and(|said| said.contains("coordinators.json")), "{asked}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(provider.requests().is_empty(), "a coordinator was started and worked a request the operator was told had failed");
    let board = ask(&socket, json!({"type": "project.board", "project_path": path}));
    assert!(board["data"]["project"]["coordinator_file"].as_str().is_some_and(|said| said.contains("coordinators.json")), "{board}");

    std::fs::remove_file(fixture.home().join("coordinators.json")).unwrap();
    let control = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board."}));
    assert_eq!(control["data"]["started"], true, "control: with the record gone an ask still starts nothing: {control}");
    fixture.stop_daemon();
}

#[test]
fn a_closed_or_removed_project_takes_no_ask_and_no_board_write_and_is_not_closed_under_a_running_coordinator() {
    let fixture = Fixture::new("coordinator-set-aside");
    let provider = FakeProvider::start(vec![Reply::text("The board is read.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key-that-is-long\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let path = fixture.project().canonicalize().unwrap().display().to_string();
    assert_eq!(ask(&socket, json!({"type": "project.create", "path": path}))["type"], "reply");
    let said = |frame: &Value| frame["message"].as_str().unwrap_or_default().to_string();

    assert_eq!(ask(&socket, json!({"type": "project.close", "project_path": path}))["type"], "reply");
    let closed_ask = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board."}));
    let closed_add = ask(&socket, json!({"type": "project.add", "project_path": path, "title": "After closing"}));
    let closed_board = ask(&socket, json!({"type": "project.board", "project_path": path}));
    assert_eq!(closed_ask["type"], "error", "a closed project took an ask: {closed_ask}");
    assert!(said(&closed_ask).contains("closed project") && said(&closed_ask).contains("resolute project reopen"), "{closed_ask}");
    assert_eq!(closed_add["type"], "error", "a closed project's board took a card: {closed_add}");
    assert!(said(&closed_add).contains("closed project"), "{closed_add}");
    assert_eq!(closed_board["type"], "reply", "control: a closed project's board cannot be read: {closed_board}");
    let closed_start = ask(&socket, json!({"type": "session.start", "project_path": path, "model": "", "detach": true}));
    assert_eq!(closed_start["type"], "error", "a session was started in a closed project: {closed_start}");
    assert!(said(&closed_start).contains("closed project") && said(&closed_start).contains("no session was started"), "{closed_start}");

    assert_eq!(ask(&socket, json!({"type": "project.reopen", "project_path": path}))["type"], "reply");
    assert_eq!(ask(&socket, json!({"type": "project.remove", "project_path": path}))["type"], "reply");
    let removed_ask = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board."}));
    let removed_add = ask(&socket, json!({"type": "project.add", "project_path": path, "title": "After removing"}));
    assert_eq!(removed_ask["type"], "error", "a removed project took an ask: {removed_ask}");
    assert!(said(&removed_ask).contains("was removed from Resolute") && said(&removed_ask).contains("New project"), "{removed_ask}");
    assert_eq!(removed_add["type"], "error", "a removed project's board took a card: {removed_add}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(provider.requests().is_empty(), "a coordinator was started for a project that was closed or removed");

    assert_eq!(ask(&socket, json!({"type": "project.create", "path": path}))["type"], "reply");
    let control = ask(&socket, json!({"type": "project.ask", "project_path": path, "text": "Read the board."}));
    let coordinator = control["data"]["session_id"].as_str().unwrap_or_else(|| panic!("control: a project made again takes no ask: {control}")).to_string();
    let closing = ask(&socket, json!({"type": "project.close", "project_path": path}));
    let removing = ask(&socket, json!({"type": "project.remove", "project_path": path}));
    for (what, refused) in [("closed", &closing), ("removed", &removing)] {
        assert_eq!(refused["type"], "error", "the project was {what} with its coordinator still running: {refused}");
        assert!(said(refused).contains(&coordinator) && said(refused).contains("resolute kill"), "the refusal does not name the session to end: {refused}");
    }
    fixture.stop_daemon();
}
