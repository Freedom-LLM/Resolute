mod common;

use common::{FakeProvider, Fixture, Reply, reads};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

#[test]
fn ctrl_c_in_an_attached_terminal_disconnects_it_at_once_and_the_turn_runs_on() {
    let provider = FakeProvider::start_holding(vec![Reply::text("The answer came after the terminal left.")], 0, Duration::from_secs(4));
    let fixture = Fixture::new("attached-ctrl-c");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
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
    let mut stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    let (closed_at, heard) = {
        let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(Instant, String)>::new()));
        let held = std::sync::Arc::clone(&heard);
        let reading = stream.try_clone().unwrap();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(reading).lines() {
                let Ok(line) = line else { break };
                held.lock().unwrap().push((Instant::now(), line));
            }
        });
        let mut send = |message: serde_json::Value| stream.write_all(format!("{message}\n").as_bytes()).unwrap();
        send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "rendered", "cols": 80, "rows": 24}));
        send(serde_json::json!({"type": "input", "session_id": session, "text": "Say something."}));
        let deadline = Instant::now() + Duration::from_secs(20);
        while provider.requests().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!provider.requests().is_empty(), "the turn never reached the model, so there was nothing running to keep");
        let pressed = Instant::now();
        send(serde_json::json!({"type": "keys", "session_id": session, "bytes": "03"}));
        let deadline = Instant::now() + Duration::from_secs(3);
        let closed = loop {
            let found = heard.lock().unwrap().iter().find(|(_, line)| line.contains("\"closed\"")).map(|(at, _)| at.duration_since(pressed));
            if found.is_some() || Instant::now() > deadline {
                break found;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let said = heard.lock().unwrap().iter().map(|(_, line)| line.clone()).filter(|line| !line.contains("\"output\"")).collect::<Vec<_>>();
        (closed, said)
    };
    let log_path = fixture.home().join("sessions").join(&session).join("events.jsonl");
    let answered = Instant::now() + Duration::from_secs(20);
    while !reads::absent_or_read(&log_path).contains("\"model_turn\"") && Instant::now() < answered {
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = reads::absent_or_read(&log_path);
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        closed_at.is_some_and(|took| took < Duration::from_secs(2)),
        "Ctrl-C in the attached terminal did not disconnect it while the turn ran: {heard:?}"
    );
    assert!(
        heard.iter().any(|line| line.contains("\"closed\"") && line.contains("keeps running")),
        "the disconnected terminal was not told the session keeps running: {heard:?}"
    );
    assert!(
        log.contains("The answer came after the terminal left.") && !log.contains("\"final_state\":\"killed\""),
        "the turn did not run on after the terminal left:\n{log}"
    );
}
