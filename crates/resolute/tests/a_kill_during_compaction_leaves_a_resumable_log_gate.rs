mod common;

use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

fn install_small_window(fixture: &Fixture) {
    let dir = fixture.home().join("models").join("test-model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\nlicense_class = \"own\"\n\n\
         [connection]\nconfig_key = \"fake\"\n\n[context]\nwindow = 40000\npruning_threshold = 0.4\ncompaction_threshold = 0.6\noversized_threshold = 1500\n\n\
         [capabilities]\ninstruction_tier = \"high\"\n",
    )
    .unwrap();
}

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|err| panic!("a log line does not parse ({err}): {line}")))
        .collect()
}

struct Page {
    stream: std::os::unix::net::UnixStream,
}

fn heard_until_closed(page: &Page) -> Vec<Value> {
    use std::io::BufRead;
    page.stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    let mut lines = std::io::BufReader::new(page.stream.try_clone().unwrap()).lines();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut heard = Vec::new();
    while Instant::now() < deadline {
        if let Some(Ok(line)) = lines.next() {
            let frame: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            let closed = frame["type"] == "closed";
            heard.push(frame);
            if closed {
                break;
            }
        }
    }
    heard
}

impl Page {
    fn open(fixture: &Fixture) -> Page {
        Page { stream: std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket") }
    }

    fn send(&mut self, message: Value) {
        use std::io::Write;
        (&self.stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    }
}

fn wait_for(what: &str, secs: u64, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen in {secs}s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn turns_in(fixture: &Fixture, id: &str) -> usize {
    log_of(fixture, id).iter().filter(|e| e["type"] == "model_turn").count()
}

const HELD: &str = "A summary the interruption never delivers.";

fn note(n: usize) -> String {
    format!("Note {n}: ") + &"the ledger reconciliation for this period runs long and careful. ".repeat(22)
}

struct Drive {
    page: Page,
    provider: FakeProvider,
    fixture: Fixture,
    daemon: common::processes::Owned,
    id: String,
}

fn summarizing_when_interrupted(tag: &str) -> Drive {
    let provider = FakeProvider::start_holding(
        vec![
            Reply::text_at_tokens("Noted one.", 8_000),
            Reply::text_at_tokens("Noted two.", 16_000),
            Reply::text_at_tokens("Noted three.", 26_000),
            Reply::text(HELD),
            Reply::text("A summary of the earlier notes."),
            Reply::text_at_tokens("Carrying on from the summary.", 10_000),
        ],
        3,
        Duration::from_secs(8),
    );
    let fixture = Fixture::new(tag);
    install_small_window(&fixture);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.fake]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    let started = fixture.cli(&["run", "--detach", &note(1)]);
    assert!(started.ok, "the control failed: {}", started.all());
    let id = started.stdout.lines().next().unwrap_or_default().to_string();
    wait_for("the first answer", 20, || turns_in(&fixture, &id) >= 1);
    let mut page = Page::open(&fixture);
    page.send(serde_json::json!({"type": "session.attach", "session_id": id, "view": "events"}));
    for n in 2..=4 {
        std::thread::sleep(Duration::from_millis(300));
        page.send(serde_json::json!({"type": "input", "session_id": id, "text": note(n)}));
        if n < 4 {
            wait_for("an answer", 20, || turns_in(&fixture, &id) >= n);
        }
    }
    wait_for("the fourth turn's request", 20, || provider.requests().len() >= 4);
    let held = provider.requests()[3].to_string();
    assert!(
        held.contains("Summarize the conversation below"),
        "the control failed: the request held open is not the compaction's summary, so nothing below interrupts a compaction: {held:.300}"
    );
    assert!(
        held.contains("Transcript of earlier turns to summarize") && held.contains("not a request to you"),
        "the transcript is sent to the summarizer as if it were the operator asking, so a question at its end is answered instead of summarized: {held:.600}"
    );
    std::thread::sleep(Duration::from_millis(500));
    Drive { page, provider, fixture, daemon, id }
}

fn whole(fixture: &Fixture, id: &str) -> Vec<Value> {
    let log = log_of(fixture, id);
    let verified = fixture.cli(&["sessions", "verify", id]);
    assert!(verified.ok, "the log an interrupted compaction left does not verify: {}", verified.all());
    let summaries = fixture.home().join("sessions").join(id).join("summaries");
    let left: Vec<String> = std::fs::read_dir(&summaries)
        .map(|listing| listing.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "the interrupted compaction left a summary no event names: {left:?}");
    assert!(
        log.iter().all(|e| e["type"] != "context_compacted"),
        "a compaction the interruption stopped is recorded as done: {:?}",
        log.iter().map(|e| e["type"].clone()).collect::<Vec<_>>()
    );
    log
}

#[test]
fn a_kill_during_a_compaction_ends_the_session_with_a_whole_log() {
    let drive = summarizing_when_interrupted("kill-mid-compaction");
    let asked = Instant::now();
    let killed = drive.fixture.cli(&["kill", &drive.id]);
    println!("kill answered in {:?}: {}", asked.elapsed(), killed.all());
    let said: Vec<String> = heard_until_closed(&drive.page)
        .iter()
        .filter(|frame| frame["type"] == "output" || frame["type"] == "said" || frame["type"] == "error")
        .map(|frame| frame.to_string())
        .collect();
    println!("the page heard: {said:?}");
    assert!(
        said.iter().all(|line| !line.contains("Context compaction failed")),
        "a compaction the kill stopped is told to the operator as a model it could not reach: {said:?}"
    );
    assert!(
        said.iter().any(|line| line.contains("Context compaction was stopped with the session")),
        "the operator is not told the kill stopped a compaction: {said:?}"
    );
    assert!(killed.ok && asked.elapsed() < Duration::from_secs(5), "a kill could not stop a session in the middle of a compaction: {}", killed.all());
    let log = whole(&drive.fixture, &drive.id);
    assert_eq!(log.last().map(|e| e["type"].clone()), Some(Value::from("session_end")), "the killed session's log does not end with its ending");
    assert_eq!(log.last().unwrap()["payload"]["final_state"], "killed");
    let resumed = drive.fixture.cli_stdin(&["resume", &drive.id, "--no-setup"], "and then?\n");
    assert!(!resumed.ok && resumed.all().contains("has already ended (stopped)"), "a killed session was resumed: {}", resumed.all());
    drop(drive.daemon);
    drop(drive.provider);
}

#[test]
fn a_daemon_that_dies_during_a_compaction_leaves_a_session_that_resumes_and_compacts() {
    let mut drive = summarizing_when_interrupted("crash-mid-compaction");
    drive.daemon.kill().expect("the daemon is killed");
    std::thread::sleep(Duration::from_millis(500));
    let before = whole(&drive.fixture, &drive.id);
    println!("left by the crash: {:?}", before.iter().map(|e| e["type"].clone()).collect::<Vec<_>>());
    assert!(before.iter().all(|e| e["type"] != "session_end"), "the control failed: the crash ended the session");

    let resumed = drive.fixture.cli_stdin(&["resume", &drive.id, "--no-setup"], "what did the notes say?\n");
    println!("resume:\n{}", resumed.all());
    let after = log_of(&drive.fixture, &drive.id);
    let new: Vec<&Value> = after[before.len()..].iter().collect();
    println!("after the resume: {:?}", new.iter().map(|e| e["type"].clone()).collect::<Vec<_>>());
    assert_eq!(
        new.iter().filter(|e| e["type"] == "context_compacted").count(),
        1,
        "the resumed session did not compact the span the crash interrupted:\n{}",
        resumed.all()
    );
    let answered = new.iter().find(|e| e["type"] == "model_turn").map(|e| e["payload"]["content"].clone());
    assert_eq!(answered, Some(Value::from("Carrying on from the summary.")), "the resumed session did not carry on from its compaction:\n{}", resumed.all());
    let asked = drive.provider.requests().last().map(Value::to_string).unwrap_or_default();
    assert!(
        asked.contains("A summary of the earlier notes."),
        "the model was not given the summary the resume compacted into: {asked:.400}"
    );
}
