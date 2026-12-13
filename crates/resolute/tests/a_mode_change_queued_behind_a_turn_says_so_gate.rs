mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

struct Page {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
    seen: Vec<Value>,
    mark: usize,
}

impl Page {
    fn open(fixture: &Fixture) -> Page {
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        Page { stream, lines, seen: Vec::new(), mark: 0 }
    }

    fn send(&mut self, message: Value) {
        self.mark = self.seen.len();
        (&self.stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    fn until(&mut self, what: &str, secs: u64, found: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(hit) = self.seen[self.mark..].iter().find(|frame| found(frame)) {
                return hit.clone();
            }
            assert!(Instant::now() < deadline, "{what} did not arrive in {secs}s");
            if let Some(Ok(line)) = self.lines.next() {
                self.seen.push(serde_json::from_str(&line).unwrap_or(Value::Null));
            }
        }
    }

    fn ask(&mut self, message: Value, secs: u64) -> Value {
        self.send(message);
        self.until("a reply", secs, |frame| frame["type"] == "reply" || frame["type"] == "error")
    }

}

#[test]
fn a_mode_change_queued_behind_a_turn_says_it_is_queued_and_then_lands() {
    let provider = FakeProvider::start_concurrent(vec![Reply::text("A slow answer.")], Duration::from_secs(14));
    let fixture = Fixture::new("queued-mode");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let reply = page.ask(json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true, "mode": "deep-reasoning"}), 10);
    let id = reply["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session: {reply}")).to_string();
    page.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    page.until("the attach", 10, |frame| frame["type"] == "attached");
    page.send(json!({"type": "input", "session_id": id, "text": "think about it"}));
    page.until("the turn", 10, |frame| frame["type"] == "event" && frame["event"]["type"] == "user_msg");
    let answered = page.ask(json!({"type": "mode.set", "session_id": id, "mode": "deep-reasoning", "activate": false}), 20);
    let told = answered["message"].as_str().unwrap_or_default().to_string();
    assert_eq!(answered["type"], "error", "the control failed: the mode changed inside a turn that had not ended: {answered}");
    assert!(
        !told.contains("nothing this call sent will change that") && !told.contains("fault on Resolute's side"),
        "a mode change queued behind a running turn is reported as one that will never land, and as a fault: {told}"
    );
    assert!(told.contains("queued") && told.contains("when this turn ends"), "the page is not told the change is queued and lands when the turn ends: {told}");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log: Vec<Value> = common::reads::must_read(&fixture.home().join("sessions").join(&id).join("events.jsonl"))
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        if log.iter().any(|event| event["type"] == "mode_change" && event["payload"]["action"] == "deactivate") {
            break;
        }
        assert!(Instant::now() < deadline, "the queued mode change never landed after the turn ended");
        std::thread::sleep(Duration::from_millis(200));
    }
}
