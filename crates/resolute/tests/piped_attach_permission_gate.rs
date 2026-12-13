mod common;

use common::processes::Owned;
use common::{BIN, FakeProvider, Fixture, Reply};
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
    common::reads::absent_or_read(
        &fixture.home().join("sessions").join(session).join("events.jsonl"),
    )
}

fn attach_with_piped_input(tag: &str, answer: &str, answers_on_stdin: bool) -> (bool, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": "granted.txt", "content": "written"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let _daemon = Owned::adopt(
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
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}{}", run.stdout, run.stderr))
        .to_string();

    let mut client = Owned::adopt(
        Command::new(BIN)
            .args(match answers_on_stdin {
                true => vec!["attach", &session, common::ANSWERS_ON_STDIN],
                false => vec!["attach", &session],
            })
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
    let asked = wait_until(Duration::from_secs(30), || events(&fixture, &session).contains("\"perm_request\""));
    let shown = wait_until(Duration::from_secs(30), || shows("granted.txt"));
    assert!(shown, "the attached client never drew the permission question, so what is typed now would not meet it:\n{}", String::from_utf8_lossy(&screen.lock().unwrap()));
    for byte in answer.chars() {
        send(&byte.to_string());
        std::thread::sleep(Duration::from_millis(40));
    }
    wait_until(Duration::from_secs(8), || fixture.project().join("granted.txt").exists());
    let log = events(&fixture, &session);
    assert!(asked, "the session never asked for the write, so nothing here was tested:\n{log}");
    let written = fixture.project().join("granted.txt").exists();
    drop(held_open);
    (written, log)
}

#[test]
fn a_letter_of_prose_piped_into_an_attached_session_grants_nothing() {
    let (written, log) = attach_with_piped_input("attach-piped-prose", "say it again\n", true);
    assert!(
        !written,
        "the `s` of `say`, piped into an attached session a byte at a time, answered its permission prompt:\n{log}"
    );
}

#[test]
fn control_an_answer_on_its_own_line_piped_into_an_attached_session_grants_the_write() {
    let (written, log) = attach_with_piped_input("attach-piped-answer", "y\n", true);
    assert!(written, "an explicit piped `y` line did not grant the write:\n{log}");
}

#[test]
fn a_y_piped_into_an_attached_session_answers_nothing_unless_the_caller_said_so() {
    let (written, log) = attach_with_piped_input("attach-piped-unflagged", "y\n", false);
    assert!(
        !written,
        "a `y` piped into an attached session answered its permission question without \
         `--answers-on-stdin`:\n{log}"
    );
}

fn run_with_piped_input(tag: &str, answer: &str, answers_on_stdin: bool) -> (bool, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": "granted.txt", "content": "written"}).to_string(),
        ),
        Reply::text("Done."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let mut args = vec!["run", "--no-setup"];
    if answers_on_stdin {
        args.push(common::ANSWERS_ON_STDIN);
    }
    args.push("write the file");
    let run = Owned::adopt(
        Command::new(BIN)
            .args(&args)
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the client did not start"),
    );
    let out = run.typed_output(answer).expect("the run did not finish");
    let screen = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(screen.contains("PERMISSION REQUIRED"), "the run never asked for the write, so nothing here was tested:\n{screen}");
    (fixture.project().join("granted.txt").exists(), screen)
}

#[test]
fn a_y_piped_into_the_run_that_starts_the_session_answers_nothing_unless_the_caller_said_so() {
    let (written, screen) = run_with_piped_input("run-piped-unflagged", "y\n", false);
    assert!(
        !written,
        "a `y` piped into the terminal that started the session answered its permission \
         question without `--answers-on-stdin`:\n{screen}"
    );
}

#[test]
fn control_a_y_piped_into_the_run_with_answers_on_stdin_grants_the_write() {
    let (written, screen) = run_with_piped_input("run-piped-flagged", "y\n", true);
    assert!(written, "a piped `y` line with `--answers-on-stdin` did not grant the write:\n{screen}");
}
