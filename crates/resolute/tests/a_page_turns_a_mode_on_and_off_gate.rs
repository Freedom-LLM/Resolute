mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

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
fn a_page_sees_the_mode_a_session_started_in_and_can_turn_it_off_and_on() {
    let provider = FakeProvider::start(vec![Reply::text("On it."), Reply::text("On it.")]);
    let fixture = Fixture::new("page-mode-switch");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--mode", "deep-reasoning", "look"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let socket = fixture.home().join("resolute.sock");

    let modes = ask(&socket, serde_json::json!({"type": "modes", "session_id": session}));
    assert_eq!(
        modes["data"]["active"],
        serde_json::json!(["deep-reasoning"]),
        "the page is told a session started in a mode has none on: {modes}"
    );

    let off = ask(
        &socket,
        serde_json::json!({"type": "mode.set", "session_id": session, "mode": "deep-reasoning", "activate": false}),
    );
    assert_eq!(off["data"]["changed"], true, "the page could not turn the mode off: {off}");
    assert_eq!(off["data"]["modes"], serde_json::json!([]), "{off}");

    let on = ask(
        &socket,
        serde_json::json!({"type": "mode.set", "session_id": session, "mode": "deep-reasoning", "activate": true}),
    );
    assert_eq!(on["data"]["changed"], true, "the page could not turn the mode back on: {on}");
    assert_eq!(on["data"]["modes"], serde_json::json!(["deep-reasoning"]), "{on}");
    let _ = fixture.cli(&["daemon", "stop"]);
}
