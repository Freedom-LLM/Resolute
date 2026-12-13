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

    fn said(&self) -> Vec<String> {
        self.seen.iter().filter(|frame| frame["type"] == "said").filter_map(|frame| frame["text"].as_str().map(str::to_string)).collect()
    }
}

fn a_checked_session(tag: &str, delay: Duration) -> (Fixture, FakeProvider) {
    let provider = FakeProvider::start_concurrent(
        vec![
            Reply::text("DONE = the notes file is the change."),
            Reply::tool("Bash", "{\"command\":\"echo hello > notes.md\"}"),
            Reply::text("All finished."),
        ],
        delay,
    );
    let fixture = Fixture::new(tag);
    let modes = fixture.home().join("modes").join("checked");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(modes.join("resolute.toml"), "[mode]\nname = \"checked\"\nversion = \"1.0.0\"\nsummary = \"Enforces VERIFY.\"\nlicense = \"AGPL-3.0\"\n\n[layers]\nfull = \"checked-full.md\"\n\n[policy]\nenforce_gates = [\"VERIFY\"]\n").unwrap();
    std::fs::write(modes.join("checked-full.md"), "CHECKED MODE\n\nYou are always at exactly one gate: SCOPE → VERIFY → REPORT.\n").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    (fixture, provider)
}

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn count(log: &[Value], kind: &str) -> usize {
    log.iter().filter(|event| event["type"] == kind).count()
}

fn started_and_locked(fixture: &Fixture, page: &mut Page) -> String {
    let reply = page.ask(json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true, "mode": "checked"}), 10);
    let id = reply["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session: {reply}")).to_string();
    page.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    page.until("the attach", 10, |frame| frame["type"] == "attached");
    page.send(json!({"type": "input", "session_id": id, "text": "scope the change"}));
    page.until("the first reply", 20, |frame| frame["type"] == "event" && frame["event"]["type"] == "model_turn");
    let deadline = Instant::now() + Duration::from_secs(20);
    while page.ask(json!({"type": "status", "session_id": id}), 10)["data"]["state"] == "running" {
        assert!(Instant::now() < deadline, "the control failed: the first turn never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    page.send(json!({"type": "input", "session_id": id, "text": "write the notes and finish"}));
    page.until("the lock", 20, |frame| frame["type"] == "event" && frame["event"]["type"] == "lock_engaged");
    id
}

fn state_of(page: &mut Page, id: &str) -> String {
    page.ask(json!({"type": "status", "session_id": id}), 10)["data"]["state"].as_str().unwrap_or("").to_string()
}

#[test]
fn a_turn_a_lock_holds_back_reply_after_reply_stops_and_says_why() {
    let (fixture, _provider) = a_checked_session("held-stops", Duration::ZERO);
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started_and_locked(&fixture, &mut page);
    let deadline = Instant::now() + Duration::from_secs(20);
    while state_of(&mut page, &id) == "running" {
        assert!(
            Instant::now() < deadline,
            "a turn the VERIFY lock held back is still asking the model after 20s: {} replies so far",
            count(&log_of(&fixture, &id), "model_turn")
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let log = log_of(&fixture, &id);
    let replies = count(&log, "model_turn");
    assert_eq!(
        replies,
        2 + common_held_back(),
        "the held turn asked the model a number of times other than the stated bound: {replies} replies in the log"
    );
    let said = page.said();
    assert!(
        said.iter().any(|line| line.starts_with("This turn stops: the VERIFY lock held back 3 replies in a row that ran nothing")),
        "the turn stopped without saying why: {said:?}"
    );
    assert_eq!(count(&log, "lock_released"), 0, "the lock was lifted by stopping the turn, though nothing verified the write");
    assert_eq!(state_of(&mut page, &id), "waiting_user_input", "the session is not waiting on the operator after the turn stopped");
}

fn common_held_back() -> usize {
    resolute::session::turn::REPLIES_HELD_BACK_BEFORE_THE_TURN_STOPS
}

#[test]
fn a_mode_change_from_the_page_lands_while_a_lock_holds_a_turn_back() {
    let (fixture, _provider) = a_checked_session("held-mode", Duration::from_millis(700));
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started_and_locked(&fixture, &mut page);
    let asked = Instant::now();
    let changed = page.ask(json!({"type": "mode.set", "session_id": id, "mode": "checked", "activate": false}), 15);
    assert_eq!(changed["type"], "reply", "the page's mode change did not land while the lock held the turn back: {changed}");
    assert!(asked.elapsed() < Duration::from_secs(10), "the mode change waited out the held turn");
    let said = page.said();
    assert!(
        said.iter().any(|line| line.starts_with("This turn stops so what you sent is read")),
        "the turn gave way to the page's mode change without saying why: {said:?}"
    );
    let log = log_of(&fixture, &id);
    let deactivated = log.iter().any(|event| event["type"] == "mode_change" && event["payload"]["action"] == "deactivate" && event["payload"]["mode"] == "checked");
    assert!(deactivated, "the log does not record the mode the page turned off");
}

#[test]
fn a_page_that_leaves_while_a_lock_holds_a_turn_back_leaves_the_turn_to_finish_in_the_daemon() {
    let (fixture, _provider) = a_checked_session("held-detach", Duration::from_millis(400));
    let _daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let id = started_and_locked(&fixture, &mut page);
    page.send(json!({"type": "detach", "session_id": id}));
    page.until("the close on detach", 10, |frame| frame["type"] == "closed");
    drop(page);
    let mut watcher = Page::open(&fixture);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut saw_running_after_detach = false;
    loop {
        let listed = watcher.ask(json!({"type": "list", "all": true}), 10);
        let state = listed["data"]["sessions"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["session_id"] == id.as_str()).map(|row| row["state"].as_str().unwrap_or("").to_string()))
            .unwrap_or_else(|| "gone".to_string());
        if state == "running" {
            saw_running_after_detach = true;
        }
        assert!(state != "detached" && state != "gone", "a page leaving froze or dropped the session instead of leaving it in the daemon (state {state})");
        if state == "waiting_user_input" {
            let at = count(&log_of(&fixture, &id), "model_turn");
            std::thread::sleep(Duration::from_secs(2));
            let later = count(&log_of(&fixture, &id), "model_turn");
            assert_eq!(at, later, "the session list said it was waiting for its operator while the model was still being asked: {at} replies, then {later}");
            break;
        }
        assert!(Instant::now() < deadline, "the held turn never finished after the page left (last state {state})");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(saw_running_after_detach, "the control failed: the held turn had ended before the page left, so this measured nothing");
    let log = log_of(&fixture, &id);
    assert!(
        !log.iter().any(|event| event["type"] == "session_state_change" && event["payload"]["to_state"] == "detached"),
        "a page leaving was recorded as the session being detached"
    );
    assert!(count(&log, "model_turn") <= 2 + common_held_back(), "the turn kept asking the model past the bound");
}
