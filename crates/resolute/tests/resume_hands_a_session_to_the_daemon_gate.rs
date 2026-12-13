mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

struct Page {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
}

impl Page {
    fn open(fixture: &Fixture) -> Page {
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        Page { stream, lines }
    }

    fn ask(&mut self, message: Value) -> Value {
        (&self.stream).write_all(format!("{message}\n").as_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "no reply to {message}");
            if let Some(Ok(line)) = self.lines.next() {
                let frame: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if frame["type"] == "reply" || frame["type"] == "error" {
                    return frame;
                }
            }
        }
    }
}

fn install_checked_mode(fixture: &Fixture) {
    let modes = fixture.home().join("modes").join("checked");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(modes.join("resolute.toml"), "[mode]\nname = \"checked\"\nversion = \"1.0.0\"\nsummary = \"Enforces VERIFY.\"\nlicense = \"AGPL-3.0\"\n\n[layers]\nfull = \"checked-full.md\"\n\n[policy]\nenforce_gates = [\"VERIFY\"]\n").unwrap();
    std::fs::write(modes.join("checked-full.md"), "CHECKED MODE\n\nYou are always at exactly one gate: SCOPE → VERIFY → REPORT.\n").unwrap();
}

fn configured(fixture: &Fixture, base_url: &str) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base_url}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n"
    ));
}

fn sessions_on_disk(fixture: &Fixture) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(fixture.home().join("sessions"))
        .map(|listing| {
            listing
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("s_"))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn a_session_left_detached(fixture: &Fixture) -> String {
    let first = fixture.cli_stdin(&["run", "--no-setup"], "/mode deep-reasoning\n");
    fixture.stop_daemon();
    let found = sessions_on_disk(fixture);
    assert_eq!(found.len(), 1, "the control failed: the terminal run did not leave one session:\n{}", first.all());
    found[0].clone()
}

fn log_of(fixture: &Fixture, session: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(session).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen in 20s");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_detached_session_resumed_with_detach_runs_its_task_in_the_daemon_with_the_asked_mode_on_top() {
    let provider = FakeProvider::start(vec![Reply::text("Answered in the daemon.")]);
    let fixture = Fixture::new("resume-detach-task");
    configured(&fixture, &provider.base_url());
    install_checked_mode(&fixture);
    let id = a_session_left_detached(&fixture);
    let before = log_of(&fixture, &id).len();

    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["resume", &id, "--detach", "--mode", "checked", "look at the auth module"]);
    assert!(run.ok, "resume --detach was refused:\n{}", run.all());
    assert_eq!(run.stdout.lines().next().unwrap_or_default(), id, "resume --detach does not print the id of the session it handed over:\n{}", run.all());
    assert_eq!(sessions_on_disk(&fixture), vec![id.clone()], "resume --detach started a new session instead of taking up the one named");

    wait_for("the task's answer in the resumed log", || log_of(&fixture, &id).iter().any(|e| e["type"] == "model_turn"));
    let appended: Vec<Value> = log_of(&fixture, &id).split_off(before);
    let asked = appended.iter().position(|e| e["type"] == "user_msg" && e["payload"]["content"] == "look at the auth module");
    let answered = appended.iter().position(|e| e["type"] == "model_turn");
    assert!(matches!((asked, answered), (Some(a), Some(b)) if a < b), "the task did not reach the resumed session as the operator's message before its answer: {appended:?}");

    let mut page = Page::open(&fixture);
    let status = page.ask(json!({"type": "status", "session_id": id}));
    assert_eq!(status["type"], "reply", "the daemon does not hold the resumed session: {status}");
    assert_eq!(status["data"]["modes"], json!(["deep-reasoning", "checked"]), "--mode on a resume did not add to the stack the log restored: {status}");
}

#[test]
fn a_session_already_running_in_the_daemon_is_not_resumed_into_a_second_worker() {
    let provider = FakeProvider::start(vec![Reply::text("One.")]);
    let fixture = Fixture::new("resume-live");
    configured(&fixture, &provider.base_url());
    let _daemon = fixture.start_daemon();
    let started = fixture.cli(&["run", "--detach"]);
    assert!(started.ok, "the control failed: run --detach did not start:\n{}", started.all());
    let id = started.stdout.lines().next().unwrap_or_default().to_string();
    let before = log_of(&fixture, &id).len();

    {
        let typed = "--detach";
        let again = fixture.cli(&["resume", &id, typed, "a second task"]);
        assert!(!again.ok, "resume {typed} of a session already running in the daemon succeeded:\n{}", again.all());
        assert!(again.all().contains("already running in this daemon") && again.all().contains(&format!("resolute attach {id}")), "the refusal does not say why or what to do instead:\n{}", again.all());
    }
    std::thread::sleep(Duration::from_millis(300));
    let after = log_of(&fixture, &id);
    assert!(
        after[before..].iter().all(|e| e["type"] != "user_msg"),
        "a refused resume delivered its task to the running session: {:?}",
        &after[before..]
    );
    let listed = fixture.cli(&["sessions", "--json"]).stdout;
    let rows: Value = serde_json::from_str(listed.trim()).unwrap_or(Value::Null);
    let held = rows["sessions"].as_array().map(|rows| rows.iter().filter(|row| row["id"] == id.as_str()).count()).unwrap_or(0);
    assert_eq!(held, 1, "the daemon lists the session {held} times: {listed}");
}

#[test]
fn a_finished_session_is_refused_with_the_words_attach_gives() {
    let fixture = Fixture::new("resume-terminal");
    configured(&fixture, "http://127.0.0.1:9/v1");
    let id = a_session_left_detached(&fixture);
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::resume(&layout, Default::default(), 4096, &id).unwrap();
    session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    session.end(resolute::session::state::State::Completed, resolute::session::state::Reason::TaskComplete).unwrap();
    drop(session);
    let mut meta = resolute::session::Meta::read(&layout, &id).unwrap();
    meta.state = resolute::session::state::State::Detached;
    meta.write(&layout, Default::default()).unwrap();
    let before = log_of(&fixture, &id).len();

    let _daemon = fixture.start_daemon();
    let resumed = fixture.cli(&["resume", &id, "--detach", "one more thing"]);
    let attached = fixture.cli(&["attach", &id]);
    assert!(!resumed.ok, "a finished session was resumed into the daemon:\n{}", resumed.all());
    assert!(resumed.all().contains(&format!("Session {id} has already ended (completed)")), "resume --detach does not refuse a finished session the way attach does:\nresume: {}\nattach: {}", resumed.all(), attached.all());
    assert!(attached.all().contains(&format!("Session {id} has already ended (completed)")), "the control failed: attach did not refuse the finished session:\n{}", attached.all());
    assert_eq!(log_of(&fixture, &id).len(), before, "a refused resume wrote to the finished session's log");
}

#[test]
fn a_resume_keeps_who_the_session_ran_as_in_the_daemon_and_in_the_terminal() {
    let fixture = Fixture::new("resume-agent");
    configured(&fixture, "http://127.0.0.1:9/v1");
    let id = a_session_left_detached(&fixture);
    let before = log_of(&fixture, &id).len();

    let here = fixture.cli_stdin(&["resume", &id, "--no-setup", "--agent", "minuteman"], "");
    assert!(!here.ok && here.all().contains("ran as no agent, so it was not resumed as `minuteman`"), "the terminal resume did not refuse an agent the session never ran as:\n{}", here.all());

    let _daemon = fixture.start_daemon();
    let there = fixture.cli(&["resume", &id, "--detach", "--agent", "minuteman"]);
    assert!(!there.ok && there.all().contains("ran as no agent, so it was not resumed as `minuteman`"), "the daemon resume did not refuse the same way the terminal does:\n{}", there.all());
    assert_eq!(sessions_on_disk(&fixture), vec![id.clone()], "an --agent on a resume started a new session");
    assert_eq!(log_of(&fixture, &id).len(), before, "a refused resume wrote to the session's log");
}
