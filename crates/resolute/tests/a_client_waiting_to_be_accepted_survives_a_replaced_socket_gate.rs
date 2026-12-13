mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use common::{Fixture, processes::Owned};

const WAITING: usize = 8;
const PATIENCE: Duration = Duration::from_secs(30);

fn start_daemon(fixture: &Fixture) -> Owned {
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

fn waited_for(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ready()
}

fn answered(stream: UnixStream) -> Result<(), String> {
    stream.set_read_timeout(Some(PATIENCE)).map_err(|e| e.to_string())?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    writeln!(writer, "{}", serde_json::json!({"type": "version"}))
        .map_err(|e| format!("the request could not be written: {e}"))?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("the connection failed before an answer: {e}"))?;
        if read == 0 {
            return Err("the connection closed before an answer".to_string());
        }
        let frame: serde_json::Value =
            serde_json::from_str(&line).map_err(|e| format!("{e}: {line}"))?;
        if frame["type"] == "reply" {
            return Ok(());
        }
    }
}

fn signal(pid: libc::pid_t, signal: libc::c_int) {
    // SAFETY: kill takes a pid and a signal number and touches no memory.
    let sent = unsafe { libc::kill(pid, signal) };
    assert_eq!(sent, 0, "signal {signal} could not be sent to the daemon");
}

#[test]
fn a_client_that_connected_before_the_socket_was_replaced_is_answered() {
    let fixture = Fixture::new("socket-backlog");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let daemon = start_daemon(&fixture);
    let socket = fixture.home().join("resolute.sock");
    assert!(
        waited_for(|| socket.exists()),
        "the daemon never opened its socket, so nothing here observed a running daemon"
    );
    answered(UnixStream::connect(&socket).expect("a first client")).expect(
        "the daemon did not answer a client before anything was replaced, so a refusal \
         below would say nothing about the replacement",
    );

    let pid = daemon.pid() as libc::pid_t;
    signal(pid, libc::SIGSTOP);
    let mut waiting = Vec::new();
    for n in 0..WAITING {
        match UnixStream::connect(&socket) {
            Ok(stream) => waiting.push(stream),
            Err(err) => {
                signal(pid, libc::SIGCONT);
                panic!("client {n} could not queue for the stopped daemon: {err}");
            }
        }
    }
    let before = std::fs::metadata(&socket).map(|m| std::os::unix::fs::MetadataExt::ino(&m));
    std::fs::remove_file(&socket).expect("the socket file is removable");
    std::thread::sleep(Duration::from_millis(1500));
    signal(pid, libc::SIGCONT);

    assert!(
        waited_for(|| {
            std::fs::metadata(&socket)
                .map(|m| std::os::unix::fs::MetadataExt::ino(&m))
                .is_ok_and(|now| Some(now) != before.as_ref().ok().copied())
        }),
        "the daemon never replaced its socket, so the clients below were not tested \
         against a replacement"
    );

    let refused: Vec<String> = waiting
        .into_iter()
        .enumerate()
        .filter_map(|(n, stream)| answered(stream).err().map(|why| format!("client {n}: {why}")))
        .collect();
    assert!(
        refused.is_empty(),
        "{} of {WAITING} clients that connected before the socket was replaced were \
         never answered. The daemon dropped the listener they were waiting on: {refused:?}",
        refused.len()
    );
}
