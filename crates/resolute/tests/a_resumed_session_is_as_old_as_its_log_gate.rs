mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

fn detached_session(fixture: &Fixture) -> String {
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    run.stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string()
}

fn age_once_attached(fixture: &Fixture, session: &str) -> serde_json::Value {
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "status", "session_id": session}));
    for line in BufReader::new(&stream).lines() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    serde_json::Value::Null
}

#[test]
fn a_session_the_daemon_picks_up_from_disk_is_as_old_as_its_log() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("resumed-age");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let first = fixture.start_daemon();
    let picked_up = detached_session(&fixture);
    let _ = fixture.cli(&["daemon", "stop"]);
    drop(first);

    let log = fixture.home().join("sessions").join(&picked_up).join("events.jsonl");
    let written = std::fs::read_to_string(&log).expect("the session's log");
    let (opening, rest) = written.split_once('\n').expect("a log with more than its opening event");
    let mut opened: serde_json::Value = serde_json::from_str(opening).unwrap();
    let began = resolute::events::clock::epoch_from_iso8601(opened["ts"].as_str().expect("the opening event's time"))
        .expect("an opening time the clock reads");
    opened["ts"] = serde_json::Value::from(resolute::events::clock::iso8601(began - 3600));
    opened.as_object_mut().unwrap().remove("ts_ms");
    std::fs::write(&log, format!("{opened}\n{rest}")).unwrap();
    let reviewed = resolute::events::chain::imported_fingerprint(&log).unwrap();
    assert!(resolute::events::chain::accept_imported(&log, &reviewed, Default::default()).unwrap().holds());

    let _daemon = fixture.start_daemon();
    let control = detached_session(&fixture);
    let picked_up_status = age_once_attached(&fixture, &picked_up);
    let control_status = age_once_attached(&fixture, &control);
    let _ = fixture.cli(&["daemon", "stop"]);

    let age = |status: &serde_json::Value| status["data"]["age_sec"].as_u64();
    assert!(age(&control_status).is_some_and(|age| age < 600), "a session begun just now reads as old: {control_status}");
    assert!(
        age(&picked_up_status).is_some_and(|age| age >= 3600),
        "a session begun an hour before the daemon picked it up reads as only as old as the pickup: {picked_up_status}"
    );
}
