mod common;

use common::processes::Owned;
use common::{BIN, Fixture};
use std::process::{Command, Stdio};

fn detached_session(fixture: &Fixture) -> (Owned, String) {
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
    while std::time::Instant::now() < deadline && !socket.exists() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(socket.exists(), "the daemon never bound its socket");

    let run = fixture.cli(&["run", "--detach"]);
    assert!(run.ok, "run --detach failed: {}{}", run.stdout, run.stderr);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .expect("run --detach names the session it started")
        .to_string();
    (daemon, session)
}

#[test]
fn a_malformed_range_flag_is_refused_rather_than_ignored() {
    let fixture = Fixture::new("log-range-flags");
    let (_daemon, session) = detached_session(&fixture);

    for (flag, value) in [
        ("--tail", "notanumber"),
        ("--from", "abc"),
        ("--to", "abc"),
        ("--tail", "-1"),
    ] {
        let run = fixture.cli(&["log", &session, flag, value]);
        assert!(
            !run.ok,
            "`log {flag} {value}` succeeded: {}{}",
            run.stdout, run.stderr
        );
        assert!(
            run.stderr.contains(flag) && run.stderr.contains("number"),
            "`log {flag} {value}` did not say what was wrong: {}{}",
            run.stdout,
            run.stderr
        );
        assert!(
            !run.stdout.contains("session_start"),
            "`log {flag} {value}` printed the log it was refusing to filter: {}",
            run.stdout
        );
    }
}

#[test]
fn a_range_flag_at_the_end_of_the_line_is_refused() {
    let fixture = Fixture::new("log-range-trailing");
    let (_daemon, session) = detached_session(&fixture);

    for flag in ["--tail", "--from", "--to"] {
        let run = fixture.cli(&["log", &session, flag]);
        assert!(
            !run.ok,
            "a trailing `{flag}` succeeded: {}{}",
            run.stdout, run.stderr
        );
        assert!(
            run.stderr.contains(flag),
            "a trailing `{flag}` did not name it: {}{}",
            run.stdout,
            run.stderr
        );
    }
}

#[test]
fn the_next_flag_is_not_swallowed_as_a_value() {
    let fixture = Fixture::new("log-range-swallow");
    let (_daemon, session) = detached_session(&fixture);

    let run = fixture.cli(&["log", &session, "--tail", "--raw"]);
    assert!(
        !run.ok,
        "`--tail --raw` succeeded, so `--raw` was consumed as the count: {}{}",
        run.stdout, run.stderr
    );
    assert!(
        !run.stdout.contains("\"type\""),
        "`--tail --raw` printed raw events, so the flag survived by accident: {}",
        run.stdout
    );
}

#[test]
fn a_well_formed_range_flag_still_filters() {
    let fixture = Fixture::new("log-range-control");
    let (_daemon, session) = detached_session(&fixture);

    let whole = fixture.cli(&["log", &session]);
    assert!(whole.ok, "the unfiltered log failed: {}", whole.stderr);
    let all_lines = whole
        .stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    assert!(
        all_lines > 1,
        "a detached session wrote too few events to test a tail: {}",
        whole.stdout
    );

    let tail = fixture.cli(&["log", &session, "--tail", "1"]);
    assert!(tail.ok, "`--tail 1` failed: {}{}", tail.stdout, tail.stderr);
    let tail_lines = tail.stdout.lines().filter(|l| !l.trim().is_empty()).count();
    assert_eq!(
        tail_lines, 1,
        "`--tail 1` printed {tail_lines} lines, not one: {}",
        tail.stdout
    );

    let raw = fixture.cli(&["log", &session, "--raw"]);
    assert!(raw.ok, "`--raw` failed: {}{}", raw.stdout, raw.stderr);
    assert!(
        raw.stdout.contains("\"type\""),
        "`--raw` did not print events as JSON: {}",
        raw.stdout
    );
}
