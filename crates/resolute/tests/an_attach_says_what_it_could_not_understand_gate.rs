mod common;

use common::Fixture;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

fn a_daemon_that_answers(fixture: &Fixture, version: &'static str, after_the_version: &'static str) -> std::thread::JoinHandle<()> {
    let listener = UnixListener::bind(fixture.home().join("resolute.sock")).unwrap();
    std::thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else { return };
        let mut writer = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { return };
            let asked: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
            if asked["type"] == "version" {
                let _ = writeln!(writer, "{}", serde_json::json!({"type": "reply", "data": {"version": version}}));
            } else {
                let _ = writeln!(writer, "{after_the_version}");
                return;
            }
        }
    })
}

#[test]
fn attach_to_a_daemon_of_another_version_says_so_with_the_remedy() {
    let fixture = Fixture::new("attach-other-version");
    fixture.write_config("");
    let daemon = a_daemon_that_answers(&fixture, "0.0.1-older", "{\"type\":\"error\",\"message\":\"no such session\"}");
    let attached = fixture.cli_stdin(&["attach", "s_0123456789abcdef0123456789abcdef"], "");
    let _ = daemon.join();
    let said = attached.all();
    assert!(said.contains("0.0.1-older") && said.contains("resolute daemon stop"), "attach to a daemon of another version did not say so or how to restart it:\n{said}");
    assert_ne!(attached.code(), 0, "{said}");
}

#[test]
fn attach_says_a_frame_it_could_not_read_rather_than_dropping_it() {
    let fixture = Fixture::new("attach-unreadable-frame");
    fixture.write_config("");
    let daemon = a_daemon_that_answers(&fixture, env!("CARGO_PKG_VERSION"), "{\"type\":\"permission_question_of_a_later_version\",\"session_id\":\"s_0123456789abcdef0123456789abcdef\",\"tool\":\"Write\"}");
    let attached = fixture.cli_stdin(&["attach", "s_0123456789abcdef0123456789abcdef"], "");
    let _ = daemon.join();
    let said = attached.all();
    assert!(said.contains("could not be read"), "a frame from the daemon this build could not read was dropped without a word:\n{said}");
    assert_ne!(attached.code(), 0, "an attach that could not read what the daemon sent exited as if nothing had been missed:\n{said}");
}

#[test]
fn an_unreadable_frame_with_ask_only_inside_a_word_is_not_taken_for_a_question() {
    let fixture = Fixture::new("attach-unreadable-task-frame");
    fixture.write_config("");
    let daemon = a_daemon_that_answers(&fixture, env!("CARGO_PKG_VERSION"), "{\"type\":\"task.progress_of_a_later_version\",\"session_id\":\"s_0123456789abcdef0123456789abcdef\"}");
    let attached = fixture.cli_stdin(&["attach", "s_0123456789abcdef0123456789abcdef"], "");
    let _ = daemon.join();
    let said = attached.all();
    assert!(said.contains("could not be read"), "a frame from the daemon this build could not read was dropped without a word:\n{said}");
    assert!(!said.contains("looks like a question"), "a task frame this build could not read was taken for a question and ended the attach:\n{said}");
}
