mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

const SECOND_MODEL: &str = "other/model";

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

fn a_session_waiting_on_a_permission_question(tag: &str, mode: &str) -> (Fixture, FakeProvider, common::processes::Owned, Page, String, Value) {
    let fixture = Fixture::new(tag);
    let target = fixture.project().join("guarded.txt").display().to_string();
    let (fixture, provider, daemon, mut page, id) = a_session_turning(fixture, mode, vec![
        Reply::tool("Write", &json!({"path": target, "content": "written"}).to_string()),
        Reply::text("Written."),
    ]);
    let deadline = Instant::now() + Duration::from_secs(20);
    let call = loop {
        let status = page.ask(json!({"type": "status", "session_id": id}), 10);
        if status["data"]["state"] == "waiting_permission" && status["data"]["pending_call_id"].is_string() {
            break status["data"]["pending_call_id"].clone();
        }
        assert!(Instant::now() < deadline, "control: the turn never stopped on its permission question: {status}");
        std::thread::sleep(Duration::from_millis(100));
    };
    (fixture, provider, daemon, page, id, call)
}

fn a_session_turning(fixture: Fixture, mode: &str, replies: Vec<Reply>) -> (Fixture, FakeProvider, common::processes::Owned, Page, String) {
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base}\"\napi_key = \"test-key\"\n\n\
         [providers.otherprov]\nbase_url = \"{base}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        base = provider.base_url()
    ));
    let dir = resolute::gateway::store::dir_for(&resolute::storage::Layout::at(fixture.home()).models(), SECOND_MODEL).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"{SECOND_MODEL}\"\nname = \"second\"\nbackend = \"openai_compat\"\nlicense_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"otherprov\"\n\n[context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();
    let daemon = fixture.start_daemon();
    let mut page = Page::open(&fixture);
    let mut start = json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true});
    if !mode.is_empty() {
        start["mode"] = json!(mode);
    }
    let started = page.ask(start, 10);
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session: {started}")).to_string();
    page.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    page.until("the attach", 10, |frame| frame["type"] == "attached");
    page.send(json!({"type": "input", "session_id": id, "text": "Write the file"}));
    (fixture, provider, daemon, page, id)
}

fn a_session_waiting_on_an_ask_user_question(tag: &str, mode: &str) -> (Fixture, FakeProvider, common::processes::Owned, Page, String) {
    let (fixture, provider, daemon, mut page, id) = a_session_turning(Fixture::new(tag), mode, vec![
        Reply::tool("AskUser", &json!({"question": "Which color?"}).to_string()),
        Reply::text("Noted."),
    ]);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = page.ask(json!({"type": "status", "session_id": id}), 10);
        if status["data"]["asking"] == true {
            break;
        }
        if status["data"]["state"] == "waiting_permission" && status["data"]["pending_tool"] == "AskUser" {
            page.ask(json!({"type": "perm.decide", "session_id": id, "call_id": status["data"]["pending_call_id"], "answer": "y"}), 10);
        }
        assert!(Instant::now() < deadline, "control: the turn never stopped on its AskUser question: {status}");
        std::thread::sleep(Duration::from_millis(100));
    }
    (fixture, provider, daemon, page, id)
}

fn told_the_question_must_be_answered_first(answered: &Value, what: &str) {
    let told = answered["message"].as_str().unwrap_or_default();
    assert_eq!(answered["type"], "error", "control: the {what} changed while the session waited on its question: {answered}");
    assert!(
        !told.contains("did not change") && !told.contains("fault on Resolute's side"),
        "a {what} change sent while the session waits on its own question is reported as one that failed, and as a fault: {told}"
    );
    assert!(
        told.contains("waiting on an answer") && told.contains("was not sent") && told.contains("answer it"),
        "the page is not told the {what} change was not sent because the session waits on an answer, and to answer it first: {told}"
    );
}

fn the_model_heard_the_answer(page: &mut Page, provider: &FakeProvider, id: &str, what: &str) {
    page.send(json!({"type": "answer", "session_id": id, "text": "blue", "secret": false}));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let requests = provider.requests();
        if requests.len() >= 2 {
            let followed = requests[1].to_string();
            assert!(followed.contains("blue"), "control: the answer typed after the refused {what} change did not reach the model: {followed}");
            assert!(!followed.contains("/model ") && !followed.contains("/mode "), "the refused {what} change reached the model as the answer to its question: {followed}");
            return;
        }
        assert!(Instant::now() < deadline, "the answered question never reached the model");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn the_log_records(fixture: &Fixture, id: &str, what: &str, found: impl Fn(&Value) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let log: Vec<Value> = common::reads::must_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        if log.iter().any(&found) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never landed after the question was answered and the turn ended: {log:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn told_it_is_queued(answered: &Value, what: &str) {
    let told = answered["message"].as_str().unwrap_or_default();
    assert_eq!(answered["type"], "error", "control: the {what} changed inside a turn that had not ended: {answered}");
    assert!(
        !told.contains("did not change") && !told.contains("fault on Resolute's side"),
        "a {what} change sent while the turn waits on a question is reported as one that failed, and as a fault: {told}"
    );
    assert!(told.contains("queued") && told.contains("when this turn ends"), "the page is not told the {what} change is queued and lands when the turn ends: {told}");
}

#[test]
fn a_model_switch_sent_while_the_turn_waits_on_a_permission_question_says_it_is_queued_and_then_lands() {
    let (fixture, _provider, _daemon, mut page, id, call) = a_session_waiting_on_a_permission_question("model-behind-question", "");
    let answered = page.ask(json!({"type": "model.set", "session_id": id, "model": SECOND_MODEL}), 20);
    told_it_is_queued(&answered, "model");
    page.send(json!({"type": "perm.decide", "session_id": id, "call_id": call, "answer": "y"}));
    the_log_records(&fixture, &id, "the queued model switch", |event| event["type"] == "model_change");
}

#[test]
fn a_mode_change_sent_while_the_turn_waits_on_a_permission_question_says_it_is_queued_and_then_lands() {
    let (fixture, _provider, _daemon, mut page, id, call) = a_session_waiting_on_a_permission_question("mode-behind-question", "deep-reasoning");
    let answered = page.ask(json!({"type": "mode.set", "session_id": id, "mode": "deep-reasoning", "activate": false}), 20);
    told_it_is_queued(&answered, "mode");
    page.send(json!({"type": "perm.decide", "session_id": id, "call_id": call, "answer": "y"}));
    the_log_records(&fixture, &id, "the queued mode change", |event| event["type"] == "mode_change" && event["payload"]["action"] == "deactivate");
}

#[test]
fn a_model_switch_sent_while_the_session_waits_on_its_own_question_is_not_sent_and_says_to_answer_first() {
    let (_fixture, provider, _daemon, mut page, id) = a_session_waiting_on_an_ask_user_question("model-behind-ask", "");
    let answered = page.ask(json!({"type": "model.set", "session_id": id, "model": SECOND_MODEL}), 20);
    told_the_question_must_be_answered_first(&answered, "model");
    the_model_heard_the_answer(&mut page, &provider, &id, "model");
}

#[test]
fn a_mode_change_sent_while_the_session_waits_on_its_own_question_is_not_sent_and_says_to_answer_first() {
    let (_fixture, provider, _daemon, mut page, id) = a_session_waiting_on_an_ask_user_question("mode-behind-ask", "deep-reasoning");
    let answered = page.ask(json!({"type": "mode.set", "session_id": id, "mode": "deep-reasoning", "activate": false}), 20);
    told_the_question_must_be_answered_first(&answered, "mode");
    the_model_heard_the_answer(&mut page, &provider, &id, "mode");
}
