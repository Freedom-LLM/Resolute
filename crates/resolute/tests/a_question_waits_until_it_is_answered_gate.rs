mod common;

use common::processes::Owned;
use common::reads::{absent_or_list, absent_or_read};
use common::{ANSWERS_ON_STDIN, BIN, FakeProvider, Fixture, Reply, processes};
use std::io::Write;
use std::process::{Command, Stdio};

fn a_write_answered_late(tag: &str, extra: &str, answer_after: std::time::Duration) -> (bool, String, Fixture, usize) {
    let fixture = Fixture::new(tag);
    let target = fixture.project().join("answered-late.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({ "path": target.display().to_string(), "content": "written" }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n{extra}",
        provider.base_url()
    ));
    let mut held = processes::Owned::adopt(
        Command::new(BIN)
            .args(["run", ANSWERS_ON_STDIN, "--timeout", "2", "write the file"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let mut stdin = held.take_stdin().expect("the session's stdin");
    std::thread::sleep(answer_after);
    let _ = stdin.write_all(b"y\n");
    drop(stdin);
    let out = held.output().expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let asked = provider.requests().len();
    (target.exists(), screen, fixture, asked)
}

#[test]
fn a_permission_prompt_answered_after_the_turn_time_still_counts_and_the_turn_goes_on() {
    let (written, screen, _held, asked) = a_write_answered_late("question-waits", "", std::time::Duration::from_secs(4));
    assert!(
        written,
        "a prompt answered 4 seconds in, in a turn given 2, was not waited for:\n{screen}"
    );
    assert!(
        asked >= 2,
        "the time the question waited was charged to the turn, so the turn ran out before the \
         model heard the result ({asked} request(s)):\n{screen}"
    );
}

#[test]
fn control_the_operator_can_let_an_unanswered_prompt_time_out() {
    let (written, screen, _held, _) = a_write_answered_late(
        "question-window",
        "\n[limits]\nquestion_timeout_minutes = 1\n",
        std::time::Duration::from_secs(1),
    );
    assert!(
        written,
        "a prompt answered well inside the operator's one-minute window was not heard:\n{screen}"
    );
}

struct Waited {
    fixture: Fixture,
    answered_after: Option<std::time::Duration>,
    asked: bool,
}

fn the_write_was_asked_about(fixture: &Fixture) -> bool {
    absent_or_list(&fixture.home().join("sessions")).into_iter().any(|session| {
        absent_or_read(&session.path().join("events.jsonl"))
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .any(|event| event["type"] == "perm_request" && event["payload"]["tool"] == "Write")
    })
}

fn the_write_result(fixture: &Fixture) -> Option<serde_json::Value> {
    absent_or_list(&fixture.home().join("sessions")).into_iter().find_map(|session| {
        absent_or_read(&session.path().join("events.jsonl"))
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Write")
    })
}

fn a_question_nobody_answers(tag: &str, extra: &str, args: &[&str], watch_for: std::time::Duration, through_the_daemon: bool) -> Waited {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"out.txt\",\"content\":\"written\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n{extra}",
        provider.base_url()
    ));
    let daemon = through_the_daemon.then(|| fixture.start_daemon());
    let mut argv = vec!["run", "--no-setup", ANSWERS_ON_STDIN];
    argv.extend_from_slice(args);
    argv.push("write the file");
    let said = std::fs::File::create(fixture.root.join("said.txt")).unwrap();
    let mut child = Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(&argv)
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(said.try_clone().unwrap())
            .stderr(said)
            .spawn()
            .expect("the binary starts"),
    );
    let held_open = child.take_stdin();
    let started = std::time::Instant::now();
    let mut answered_after = None;
    while started.elapsed() < watch_for {
        if the_write_result(&fixture).is_some() {
            answered_after = Some(started.elapsed());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let asked = the_write_was_asked_about(&fixture);
    drop(held_open);
    let closing = std::time::Instant::now();
    while child.try_wait().ok().flatten().is_none() && closing.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    drop(daemon);
    Waited { fixture, answered_after, asked }
}

#[test]
fn a_question_nobody_answers_outlasts_the_turn_time() {
    let waited = a_question_nobody_answers("question-outlasts-turn", "", &["--timeout", "2"], std::time::Duration::from_secs(8), false);
    assert!(waited.asked, "the Write was never asked about, so nothing here waited");
    assert!(
        waited.answered_after.is_none(),
        "a turn given 2 seconds settled an unanswered question after {:?}, so the turn's time was spent on the operator",
        waited.answered_after
    );
}

#[test]
fn through_the_daemon_a_question_nobody_answers_outlasts_the_turn_time() {
    let waited = a_question_nobody_answers("question-daemon-outlasts-turn", "", &["--timeout", "2"], std::time::Duration::from_secs(8), true);
    assert!(waited.asked, "the Write was never asked about, so nothing here waited");
    assert!(
        waited.answered_after.is_none(),
        "a daemon turn given 2 seconds settled an unanswered question after {:?}",
        waited.answered_after
    );
}

#[test]
fn the_operators_window_sets_an_unanswered_question_aside() {
    let waited = a_question_nobody_answers(
        "question-window-ends",
        "\n[limits]\nquestion_timeout_minutes = 1\n",
        &[],
        std::time::Duration::from_secs(100),
        false,
    );
    let said = std::fs::read_to_string(waited.fixture.root.join("said.txt")).expect("the run's output was kept");
    let after = waited
        .answered_after
        .unwrap_or_else(|| panic!("a question the operator gave one minute was still waiting after 100s:\n{said}"));
    assert!(after >= std::time::Duration::from_secs(55), "the question was set aside before its minute, after {after:?}:\n{said}");
    let result = the_write_result(&waited.fixture).expect("the result was seen");
    assert_eq!(result["payload"]["success"], false, "{result}");
    assert_eq!(result["payload"]["error"], "permission_unanswered", "{result}");
    assert!(!waited.fixture.project().join("out.txt").exists(), "the unanswered write ran");
}
