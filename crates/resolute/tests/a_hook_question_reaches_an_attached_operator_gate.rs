mod common;

use common::processes::Owned;
use common::{ANSWERS_ON_STDIN, BIN, FakeProvider, Fixture, Reply};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wait_until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done()
}

fn events(fixture: &Fixture, session: &str) -> String {
    common::reads::absent_or_read(&fixture.home().join("sessions").join(session).join("events.jsonl"))
}

fn a_fixture_whose_hook_asks(tag: &str) -> (Fixture, FakeProvider) {
    let fixture = Fixture::new(tag);
    let hook = fixture.root.join("ask-hook.py");
    std::fs::write(
        &hook,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"ask\",\"question\":\"Is this change signed off?\"}' + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "signed.txt", "content": "written"}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n\n\
         [hooks.custom]\ngatekeeper = {{ event = \"pre_tool_call\", command = \"python3 {}\", scope = \"project\" }}\n",
        provider.base_url(),
        hook.display()
    ));
    (fixture, provider)
}

fn a_daemon_for(fixture: &Fixture) -> Owned {
    let daemon = Owned::adopt(
        Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let socket = fixture.home().join("resolute.sock");
    assert!(wait_until(Duration::from_secs(30), || socket.exists()), "the daemon never opened its socket");
    daemon
}

fn a_hook_asks_an_attached_operator(tag: &str, answer: &str) -> (bool, String) {
    let (fixture, _provider) = a_fixture_whose_hook_asks(tag);
    let _daemon = a_daemon_for(&fixture);
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}{}", run.stdout, run.stderr))
        .to_string();

    let mut client = Owned::adopt(
        Command::new(BIN)
            .args(["attach", ANSWERS_ON_STDIN, &session])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the client did not start"),
    );
    let screen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut drawn = client.take_stdout().expect("the client's screen");
    let filling = std::sync::Arc::clone(&screen);
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut chunk = [0u8; 4096];
        while let Ok(read) = loop { match drawn.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other } } {
            if read == 0 {
                break;
            }
            filling.lock().unwrap().extend_from_slice(&chunk[..read]);
        }
    });
    let shows = |wanted: &str| String::from_utf8_lossy(&screen.lock().unwrap()).contains(wanted);
    let mut held_open = client.take_stdin().expect("the client's stdin");
    let mut send = |text: &str| {
        use std::io::Write as _;
        held_open.write_all(text.as_bytes()).expect("the client takes its input");
        held_open.flush().expect("the client's input is flushed");
    };
    send("write the file\n");
    let asked = wait_until(Duration::from_secs(30), || events(&fixture, &session).contains("\"waiting_permission\""));
    let shown = wait_until(Duration::from_secs(30), || shows("Is this change signed off?"));
    assert!(shown, "the attached client never drew the hook's question, so an answer typed now would not be one:\n{}", String::from_utf8_lossy(&screen.lock().unwrap()));
    for byte in answer.chars() {
        send(&byte.to_string());
        std::thread::sleep(Duration::from_millis(40));
    }
    wait_until(Duration::from_secs(8), || events(&fixture, &session).contains("\"tool_result\""));
    let log = events(&fixture, &session);
    assert!(asked, "the hook's question was never put to the attached operator:\n{log}");
    let written = fixture.project().join("signed.txt").exists();
    drop(held_open);
    (written, log)
}

#[test]
fn an_attached_operator_who_allows_what_a_hook_asks_about_lets_the_call_run() {
    let (written, log) = a_hook_asks_an_attached_operator("hook-ask-attached-yes", "y\n");
    assert!(written, "the operator allowed the call the hook asked about and it did not run:\n{log}");
}

#[test]
fn an_attached_operator_who_declines_is_recorded_as_having_declined() {
    let (written, log) = a_hook_asks_an_attached_operator("hook-ask-attached-no", "n\n");
    assert!(!written, "the operator declined and the call ran anyway:\n{log}");
    assert!(
        log.contains("asked, and the operator declined"),
        "the refusal does not say the operator declined:\n{log}"
    );
}

#[test]
fn a_question_nobody_is_there_to_answer_is_not_recorded_as_declined() {
    let (fixture, _provider) = a_fixture_whose_hook_asks("hook-ask-nobody");
    let _daemon = a_daemon_for(&fixture);
    let run = fixture.cli(&["run", "--detach", "write the file"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}{}", run.stdout, run.stderr))
        .to_string();
    let asked = wait_until(Duration::from_secs(30), || events(&fixture, &session).contains("\"waiting_permission\""));
    let killed = fixture.cli(&["kill", &session]);
    wait_until(Duration::from_secs(8), || events(&fixture, &session).contains("\"tool_result\""));
    let log = events(&fixture, &session);
    assert!(asked, "the hook's question was never put to anyone:\n{log}\n{}", killed.all());
    assert!(
        log.contains("nobody was there to answer") && !log.contains("the operator declined"),
        "a question nobody answered is recorded as an operator's refusal:\n{log}"
    );
    assert!(!fixture.project().join("signed.txt").exists(), "the call ran although nobody allowed it");
}
