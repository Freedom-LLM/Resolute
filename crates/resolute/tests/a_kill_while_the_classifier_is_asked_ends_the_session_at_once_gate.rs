mod common;

use common::{FakeProvider, Fixture, Reply, reads};
use std::io::Write;
use std::time::{Duration, Instant};

const UNFAMILIAR: &str = "frobnicate --gently";
const CLASSIFIER: &str = "You are a command classifier";
const HELD: Duration = Duration::from_secs(30);

#[test]
fn a_kill_while_the_daemon_asks_the_classifier_ends_the_session_without_waiting_for_it() {
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("Bash", &serde_json::json!({ "command": UNFAMILIAR }).to_string()),
            Reply::text("read"),
            Reply::text("Finished."),
        ],
        1,
        HELD,
    );
    let fixture = Fixture::new("kill-classifying");
    fixture.write_config(&format!(
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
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
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    let mut stream = stream;
    for message in [
        serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}),
        serde_json::json!({"type": "input", "session_id": session, "text": "Run the unfamiliar command."}),
    ] {
        stream.write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    let deadline = Instant::now() + Duration::from_secs(20);
    let asked = loop {
        let asked = provider.requests().iter().any(|request| request.to_string().contains(CLASSIFIER));
        if asked || Instant::now() > deadline {
            break asked;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(asked, "the session never put the command to the classifier, so nothing is measured: {:?}", provider.requests());

    let killing = Instant::now();
    let killed = fixture.cli(&["kill", &session]);
    let took = killing.elapsed();
    println!("$ resolute kill {session}\n{}\nexit {:?} after {took:?}", killed.all(), killed.code);
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(killed.ok, "the kill did not succeed while the classifier was held: {}", killed.all());
    assert!(
        took < Duration::from_secs(5),
        "the kill waited {took:?} on a classifier request held for {HELD:?}, so a session asking its model cannot be stopped"
    );
    let log = reads::must_read(&fixture.home().join("sessions").join(&session).join("events.jsonl"));
    assert!(
        log.lines().any(|line| line.contains("\"session_end\"") && line.contains("\"final_state\":\"killed\"")),
        "the killed session's log does not end as killed:\n{log}"
    );
    let layout = resolute::storage::Layout::at(fixture.home());
    let cache = reads::absent_or_read(&resolute::sandbox::classifier::Cache::path(&layout, &fixture.project()));
    let key = resolute::events::log::sha256_hex(resolute::sandbox::classifier::Cache::normalize(UNFAMILIAR).as_bytes());
    assert!(!cache.contains(&key), "the classification the kill cut short was kept for later sessions: {cache}");
}
