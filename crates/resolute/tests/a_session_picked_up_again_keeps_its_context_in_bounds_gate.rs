mod common;

use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn wait_for(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen in {secs}s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn note(n: usize) -> String {
    format!("Note {n}: the ledger balances.")
}

fn page(fixture: &Fixture, id: &str) -> std::os::unix::net::UnixStream {
    use std::io::Write;
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    (&stream).write_all(format!("{}\n", serde_json::json!({"type": "session.attach", "session_id": id, "view": "events"})).as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    stream
}

fn say(stream: &std::os::unix::net::UnixStream, id: &str, text: &str) {
    use std::io::Write;
    (&*stream).write_all(format!("{}\n", serde_json::json!({"type": "input", "session_id": id, "text": text})).as_bytes()).unwrap();
}

fn compacted_when(let_go_between_messages: bool, tag: &str) -> (Vec<Value>, usize) {
    let provider = FakeProvider::start(vec![
        Reply::text_at_tokens("Noted one.", 8_000),
        Reply::text_at_tokens("Noted two.", 16_000),
        Reply::text_at_tokens("Noted three.", 26_000),
        Reply::text("A summary of the earlier notes."),
        Reply::text_at_tokens("Carrying on from the summary.", 10_000),
        Reply::text_at_tokens("Carrying on.", 10_000),
    ]);
    let fixture = Fixture::new(tag);
    let dir = fixture.home().join("models").join("test-model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\nlicense_class = \"own\"\n\n\
         [connection]\nconfig_key = \"fake\"\n\n[context]\nwindow = 40000\npruning_threshold = 0.4\ncompaction_threshold = 0.6\noversized_threshold = 1500\n\n\
         [capabilities]\ninstruction_tier = \"high\"\n",
    )
    .unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.fake]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let mut daemon = fixture.start_daemon();
    let started = fixture.cli(&["run", "--detach", &note(1)]);
    assert!(started.ok, "the control failed: {}", started.all());
    let id = started.stdout.lines().next().unwrap_or_default().to_string();
    let turns = |fixture: &Fixture| log_of(fixture, &id).iter().filter(|e| e["type"] == "model_turn").count();
    wait_for("the first answer", 20, || turns(&fixture) >= 1);
    let mut held = page(&fixture, &id);
    for n in 2..=4 {
        if let_go_between_messages {
            drop(held);
            fixture.stop_daemon();
            drop(daemon);
            daemon = fixture.start_daemon();
            wait_for("the session to be left detached", 10, || {
                log_of(&fixture, &id).iter().rev().find(|e| e["type"] == "session_state_change").is_some_and(|e| e["payload"]["to_state"] == "detached")
            });
            held = page(&fixture, &id);
        }
        say(&held, &id, &note(n));
        wait_for("an answer", 20, || turns(&fixture) >= n);
    }
    std::thread::sleep(Duration::from_millis(300));
    let requests = provider.requests().len();
    let _ = fixture.cli(&["daemon", "stop"]);
    (log_of(&fixture, &id), requests)
}

fn compactions(log: &[Value]) -> usize {
    log.iter().filter(|e| e["type"] == "context_compacted").count()
}

#[test]
fn control_a_session_held_throughout_compacts_over_its_line() {
    let (log, requests) = compacted_when(false, "inbounds-held");
    println!("requests {requests}, events {:?}", log.iter().map(|e| e["type"].clone()).collect::<Vec<_>>());
    assert_eq!(compactions(&log), 1, "the control failed: a session held throughout did not compact");
}

#[test]
fn a_session_let_go_and_picked_up_again_still_compacts_over_its_line() {
    let (log, requests) = compacted_when(true, "inbounds-let-go");
    println!("requests {requests}, events {:?}", log.iter().map(|e| e["type"].clone()).collect::<Vec<_>>());
    assert!(log.iter().filter(|e| e["type"] == "session_state_change").any(|e| e["payload"]["to_state"] == "detached"), "the control failed: the session was never left detached");
    assert_eq!(
        compactions(&log),
        1,
        "a session left detached and picked up again stopped keeping its context in bounds: it went over its compaction line and never compacted"
    );
}
