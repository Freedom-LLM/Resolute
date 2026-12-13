mod common;

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use common::Fixture;

fn a_finished_session(fixture: &Fixture) -> String {
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::start(
        &layout,
        resolute::storage::perms::Policy::default(),
        4096,
        &fixture.project().display().to_string(),
        "test/model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .expect("a session log");
    session
        .transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    session.user_msg("something worth a few bytes on disk").unwrap();
    session
        .end(resolute::session::state::State::Completed, resolute::session::state::Reason::TaskComplete)
        .unwrap();
    session.id().to_string()
}

type Pending = (common::processes::Owned, std::process::ChildStdout, Vec<u8>);

fn asked(fixture: &Fixture) -> Pending {
    let mut owned = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["sessions", "clean", "--older-than", "0s"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let mut out = owned.take_stdout().expect("its stdout");
    let mut seen = Vec::new();
    let mut byte = [0u8; 1];
    while !String::from_utf8_lossy(&seen).contains("[y/N]") {
        match out.read(&mut byte) {
            Ok(1) => seen.push(byte[0]),
            _ => panic!("the clean did not ask before removing: {}", String::from_utf8_lossy(&seen)),
        }
    }
    (owned, out, seen)
}

fn answered((mut owned, mut out, mut seen): Pending) -> String {
    owned.take_stdin().expect("its stdin").write_all(b"y\n").unwrap();
    let mut rest = Vec::new();
    let _ = out.read_to_end(&mut rest);
    seen.extend_from_slice(&rest);
    let _ = owned.wait();
    String::from_utf8_lossy(&seen).into_owned()
}

fn deleted_in(said: &str) -> usize {
    said.split_whitespace()
        .skip_while(|word| *word != "Deleted")
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no count in: {said}"))
}

#[test]
fn two_cleans_that_both_listed_the_same_sessions_claim_each_one_once() {
    let fixture = Fixture::new("two-cleans");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");
    let ids: Vec<String> = (0..6).map(|_| a_finished_session(&fixture)).collect();

    let first = asked(&fixture);
    let second = asked(&fixture);
    let (one, two) = std::thread::scope(|scope| {
        let a = scope.spawn(|| answered(first));
        let b = scope.spawn(|| answered(second));
        (a.join().unwrap(), b.join().unwrap())
    });
    println!("first run:\n{one}\nsecond run:\n{two}");

    assert_eq!(
        deleted_in(&one) + deleted_in(&two),
        ids.len(),
        "two cleans over {} sessions claimed {} between them:\n{one}\n{two}",
        ids.len(),
        deleted_in(&one) + deleted_in(&two)
    );
    let loser = if deleted_in(&one) == 0 { &one } else { &two };
    assert!(loser.contains("Freed 0 B"), "the run that removed nothing still claims freed space: {loser}");
    assert!(loser.contains("already gone") && !loser.contains("Check the permissions"), "the run that found the sessions gone does not say so, or blames permissions: {loser}");
    for id in &ids {
        assert!(!fixture.home().join("sessions").join(id).exists(), "the control failed: {id} is still on disk");
    }
}
