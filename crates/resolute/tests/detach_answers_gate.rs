mod common;

use common::Fixture;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

const BOUND: std::time::Duration = std::time::Duration::from_secs(10);

fn daemon_answering(path: std::path::PathBuf, reply: String) -> std::thread::JoinHandle<()> {
    let listener = UnixListener::bind(&path).expect("bind the fake daemon socket");
    std::thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().expect("split the connection"));
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let mut writer = stream;
        let _ = writer.write_all(format!("{reply}\n").as_bytes());
        let _ = writer.flush();
        std::thread::sleep(std::time::Duration::from_secs(12));
    })
}

#[test]
fn detach_finishes_on_the_frame_the_daemon_actually_sends() {
    let fixture = Fixture::new("detach-answers");
    std::fs::create_dir_all(fixture.home()).expect("the data root");
    let socket = fixture.home().join("resolute.sock");
    let server = daemon_answering(
        socket,
        r#"{"type":"closed","session_id":"abc123","state":"detached","reason":"client disconnected"}"#
            .to_string(),
    );

    let started = std::time::Instant::now();
    let run = fixture.cli(&["detach", "abc123"]);
    let took = started.elapsed();
    let text = format!("{}{}", run.stdout, run.stderr);

    assert!(
        took < BOUND,
        "`resolute detach` took {took:?} against a daemon that answered at once. \
         The answer is a `closed` frame; a predicate that does not match it waits \
         out the whole request timeout and then blames the daemon. It printed: {text}"
    );
    assert!(
        !text.contains("did not answer"),
        "the daemon answered and the client reported that it had not: {text}"
    );
    assert!(
        text.contains("abc123"),
        "the session that was detached is not named: {text}"
    );
    drop(server);
}

#[test]
fn an_error_frame_is_a_failure_and_names_the_session() {
    let fixture = Fixture::new("detach-answers-error");
    std::fs::create_dir_all(fixture.home()).expect("the data root");
    let socket = fixture.home().join("resolute.sock");
    let server = daemon_answering(
        socket,
        r#"{"type":"error","message":"Session abc123 is not running in this daemon."}"#.to_string(),
    );

    let started = std::time::Instant::now();
    let run = fixture.cli(&["detach", "abc123"]);
    let took = started.elapsed();
    let text = format!("{}{}", run.stdout, run.stderr);

    assert!(!run.ok, "a refused detach exited successfully: {text}");
    assert!(
        took < BOUND,
        "an `error` frame was not read either — {took:?}: {text}"
    );
    assert!(
        text.contains("abc123"),
        "the refusal does not name the session: {text}"
    );
    assert!(
        !text.contains(".."),
        "the error line carries a doubled full stop: {text}"
    );
    drop(server);
}

#[test]
fn a_detach_that_found_no_terminal_says_nothing_changed() {
    let answered = |tag: &str, reason: &str| {
        let fixture = Fixture::new(tag);
        std::fs::create_dir_all(fixture.home()).expect("the data root");
        let server = daemon_answering(
            fixture.home().join("resolute.sock"),
            serde_json::json!({"type": "closed", "session_id": "abc123", "state": "detached", "reason": reason})
                .to_string(),
        );
        let run = fixture.cli(&["detach", "abc123"]);
        drop(server);
        run.all()
    };
    let nothing = answered("detach-no-terminal", resolute::daemon::conn::NO_TERMINAL);
    assert!(
        nothing.contains("nothing changed") && !nothing.contains("abc123 detached"),
        "the daemon said no terminal was attached, and the operator was told the session was detached: {nothing}"
    );
    let detached = answered("detach-a-terminal", "the terminal that held control was detached");
    assert!(
        detached.contains("abc123 detached"),
        "the control failed: a detach that took a terminal off is not reported as one: {detached}"
    );
}
