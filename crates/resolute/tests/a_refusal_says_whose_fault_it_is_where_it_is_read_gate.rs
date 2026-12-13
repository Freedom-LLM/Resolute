mod common;

use common::Fixture;
use common::processes::Owned;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn daemon(fixture: &Fixture) -> Owned {
    let held = Owned::adopt(
        Command::new(BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the binary runs"),
    );
    let socket = resolute::storage::Layout::at(fixture.home()).socket();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !socket.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(socket.exists(), "the daemon never opened its socket");
    held
}

fn asked(fixture: &Fixture, line: &str) -> String {
    let socket = resolute::storage::Layout::at(fixture.home()).socket();
    let mut stream = UnixStream::connect(socket).expect("the socket accepts a connection");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("a read timeout");
    stream
        .write_all(format!("{line}\n").as_bytes())
        .expect("the line was sent");
    let mut answer = String::new();
    let _ = BufReader::new(stream).read_line(&mut answer);
    answer
}

#[test]
fn a_fault_on_the_daemons_side_says_so_and_a_mistake_in_the_request_does_not() {
    let fixture = Fixture::new("whose-fault");
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let sealed = layout.session("s_sealed00");
    std::fs::create_dir_all(&sealed).unwrap();
    std::fs::write(sealed.join("events.jsonl"), "").unwrap();
    let held = daemon(&fixture);

    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let ours = asked(&fixture, r#"{"type":"chronicle.steps","session_id":"s_sealed00"}"#);
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
    let theirs = asked(&fixture, r#"{"type":"chronicle.steps","session_id":"s_nobody000"}"#);
    drop(held);

    assert!(
        ours.contains("\"type\":\"error\"") && ours.contains(resolute::refusal::THE_DAEMONS_FAULT),
        "a log the daemon could not read was reported without saying the fault is not \
         the operator's: {ours}"
    );
    assert!(
        theirs.contains("\"type\":\"error\"") && !theirs.contains(resolute::refusal::THE_DAEMONS_FAULT),
        "a session that does not exist was reported as a fault on Resolute's side: {theirs}"
    );
}
