mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

struct Connection {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
    seen: Vec<Value>,
    mark: usize,
}

impl Connection {
    fn open(fixture: &Fixture) -> Connection {
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        Connection { stream, lines, seen: Vec::new(), mark: 0 }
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
            assert!(Instant::now() < deadline, "{what} did not arrive in {secs}s: {:?}", &self.seen[self.mark..]);
            if let Some(Ok(line)) = self.lines.next() {
                self.seen.push(serde_json::from_str(&line).unwrap_or(Value::Null));
            }
        }
    }

    fn ask(&mut self, message: Value, secs: u64) -> Value {
        self.send(message);
        self.until("a reply", secs, |frame| frame["type"] == "reply" || frame["type"] == "error")
    }

    fn heard_since(&mut self, mark: usize, what: &str, secs: u64, found: impl Fn(&Value) -> bool) -> Value {
        self.mark = mark;
        self.until(what, secs, found)
    }
}

fn status(connection: &mut Connection, id: &str) -> Value {
    let answered = connection.ask(json!({"type": "status", "session_id": id}), 10);
    assert_eq!(answered["type"], "reply", "status was refused: {answered}");
    answered["data"].clone()
}

#[test]
fn a_turn_stop_ends_the_turn_and_the_session_waits_and_control_moves_both_ways() {
    let provider = FakeProvider::start_concurrent(vec![Reply::text("An answer nobody waited for.")], Duration::from_secs(25));
    let fixture = Fixture::new("turn-stop");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let mut driver = Connection::open(&fixture);
    let started = driver.ask(json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true}), 10);
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session: {started}")).to_string();
    driver.send(json!({"type": "session.attach", "session_id": id, "view": "events"}));
    let attached = driver.until("the attach", 10, |frame| frame["type"] == "attached");
    assert_eq!(attached["role"], "interactive", "the control failed: the first client does not hold control");

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let now = status(&mut driver, &id);
        if now["state"] == "waiting_user_input" && now["input_waiting"] == true {
            break;
        }
        assert!(Instant::now() < deadline, "the session never reached its first prompt: {now}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let idle = driver.ask(json!({"type": "turn.stop", "session_id": id}), 10);
    assert_eq!(idle["type"], "error", "a stop with no turn running was taken: {idle}");
    assert!(idle["message"].as_str().unwrap_or_default().contains("nothing to stop"), "{idle}");

    driver.send(json!({"type": "input", "session_id": id, "text": "Say something."}));
    driver.until("the turn", 10, |frame| frame["type"] == "event" && frame["event"]["type"] == "user_msg");
    let asked = Instant::now() + Duration::from_secs(10);
    while provider.requests().is_empty() && Instant::now() < asked {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!provider.requests().is_empty(), "the control failed: the turn never reached the model, so there was nothing to stop");

    let pressed = Instant::now();
    let stopped = driver.ask(json!({"type": "turn.stop", "session_id": id}), 10);
    assert_eq!(stopped["type"], "reply", "the client in control could not stop the running turn: {stopped}");
    assert_eq!(stopped["data"]["stopped"], id.as_str());
    let deadline = Instant::now() + Duration::from_secs(15);
    let settled = loop {
        let now = status(&mut driver, &id);
        if now["state"] == "waiting_user_input" && now["input_waiting"] == true {
            break now;
        }
        assert!(Instant::now() < deadline, "the stopped turn did not give the session back for the next message: {now}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(pressed.elapsed() < Duration::from_secs(15), "the turn ran on until the held reply");
    assert_eq!(settled["worker_running"], true, "stopping the turn ended the session: {settled}");
    let log = common::reads::must_read(&fixture.home().join("sessions").join(&id).join("events.jsonl"));
    assert!(!log.contains("An answer nobody waited for."), "the reply of the stopped turn was recorded anyway");
    assert!(!log.contains("\"final_state\""), "stopping a turn ended the session:\n{log}");

    let mut terminal = Connection::open(&fixture);
    terminal.send(json!({"type": "session.attach", "session_id": id, "view": "rendered"}));
    let watching = terminal.until("the second attach", 10, |frame| frame["type"] == "attached");
    assert_eq!(watching["role"], "read_only", "the control failed: a second client took control by attaching");
    assert_eq!(status(&mut driver, &id)["in_control"], "program");
    let refused = terminal.ask(json!({"type": "turn.stop", "session_id": id}), 10);
    assert!(refused["type"] == "error" && refused["message"].as_str().unwrap_or_default().contains("Another client is in control"), "a watching client stopped the turn of the one in control: {refused}");

    let mark = driver.seen.len();
    let taken = terminal.ask(json!({"type": "control.take", "session_id": id}), 10);
    assert_eq!(taken["type"], "reply", "a watching terminal could not take control: {taken}");
    terminal.heard_since(0, "control", 10, |frame| frame["type"] == "attached" && frame["role"] == "interactive");
    driver.heard_since(mark, "the demotion", 10, |frame| frame["type"] == "attached" && frame["role"] == "read_only");
    driver.heard_since(mark, "the notice", 10, |frame| frame["type"] == "notice" && frame["message"] == "A terminal took control of this session.");
    assert_eq!(status(&mut driver, &id)["in_control"], "terminal");
    let typed = driver.ask(json!({"type": "input", "session_id": id, "text": "From the old holder."}), 10);
    assert_eq!(typed["type"], "error", "the client that lost control still types into the session: {typed}");

    let mark = terminal.seen.len();
    let back = driver.ask(json!({"type": "control.take", "session_id": id}), 10);
    assert_eq!(back["type"], "reply", "{back}");
    terminal.heard_since(mark, "the terminal's notice", 10, |frame| frame["type"] == "notice" && frame["message"] == "A program on this machine took control of this session. Press Enter here to take it back.");
    let mark = driver.seen.len();
    terminal.send(json!({"type": "keys", "session_id": id, "bytes": "0d"}));
    driver.heard_since(mark, "the terminal taking control back", 10, |frame| frame["type"] == "attached" && frame["role"] == "read_only");
    assert_eq!(status(&mut terminal, &id)["in_control"], "terminal");
}
