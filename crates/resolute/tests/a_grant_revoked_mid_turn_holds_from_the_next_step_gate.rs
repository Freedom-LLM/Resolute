mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

const STEPS: usize = 200;

struct Page {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
    session: String,
}

impl Page {
    fn send(&mut self, mut message: Value) {
        message["session_id"] = Value::from(self.session.clone());
        self.stream.write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    fn until(&mut self, what: &str, secs: u64, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            if let Some(Ok(line)) = self.lines.next() {
                let frame: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if wanted(&frame) {
                    return frame;
                }
            }
        }
        panic!("{what} did not arrive in {secs}s");
    }
}

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::absent_or_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn count(log: &[Value], kind: &str) -> usize {
    log.iter().filter(|event| event["type"] == kind).count()
}

#[test]
fn a_session_grant_revoked_while_the_turn_runs_is_asked_about_at_the_next_step() {
    let mut replies: Vec<Reply> = (0..STEPS)
        .map(|step| Reply::tool("Write", &json!({ "path": format!("out{step}.txt"), "content": "x" }).to_string()))
        .collect();
    replies.push(Reply::text("All finished."));
    let provider = FakeProvider::start_concurrent(replies, Duration::from_millis(150));
    let fixture = Fixture::new("revoke-mid-turn");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let started = fixture.cli(&["run", "--detach", "--no-setup", "Write the files."]);
    let session = started
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", started.all()))
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    let lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let mut page = Page { stream, lines, session: session.clone() };
    page.send(json!({"type": "session.attach", "view": "events"}));

    let asked = page.until("the first write's question", 30, |frame| frame["type"] == "perm.request");
    page.send(json!({"type": "perm.decide", "call_id": asked["call_id"], "answer": "folder"}));
    let deadline = Instant::now() + Duration::from_secs(30);
    while count(&log_of(&fixture, &session), "tool_result") < 3 {
        assert!(Instant::now() < deadline, "the control failed: the grant did not carry the writes after the first");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        count(&log_of(&fixture, &session), "perm_request"),
        1,
        "the control failed: the writes after the first were asked about although the session held a grant"
    );

    let grant = log_of(&fixture, &session)
        .into_iter()
        .find(|event| event["type"] == "perm_grant")
        .and_then(|event| event["seq"].as_u64())
        .expect("the grant's record");
    page.send(json!({"type": "grant.revoke", "grant_id": grant.to_string()}));
    let at_the_revoke = count(&log_of(&fixture, &session), "model_turn");
    let deadline = Instant::now() + Duration::from_secs(15);
    while count(&log_of(&fixture, &session), "perm_request") < 2 {
        assert!(Instant::now() < deadline, "no write was asked about in 15s after the revoke");
        std::thread::sleep(Duration::from_millis(50));
    }
    let log = log_of(&fixture, &session);
    let _ = fixture.cli(&["kill", &session]);
    let _ = fixture.cli(&["daemon", "stop"]);

    let asked_again = log
        .iter()
        .filter(|event| event["type"] == "perm_request")
        .nth(1)
        .and_then(|event| event["seq"].as_u64())
        .expect("the second question");
    let turns_before_it = log
        .iter()
        .filter(|event| event["type"] == "model_turn" && event["seq"].as_u64() < Some(asked_again))
        .count();
    assert!(
        turns_before_it <= at_the_revoke + 2,
        "the revoked grant kept allowing writes for {} more steps before a write was asked about",
        turns_before_it.saturating_sub(at_the_revoke)
    );
    assert!(count(&log, "grant_revoked") == 1, "the revoke is not in the log");
}
