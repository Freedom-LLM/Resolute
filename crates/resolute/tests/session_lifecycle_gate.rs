use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "common/processes.rs"]
mod process_guard;
#[path = "common/reads.rs"]
mod reads;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-gate-{tag}-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n",
        )
        .unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn cli(&self, args: &[&str]) -> (String, String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            out.status.success(),
        )
    }

    fn start_daemon(&self) -> Owned {
        let daemon = Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        wait_until(|| self.socket().exists(), "the daemon socket to appear");
        daemon
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn events_path(&self, id: &str) -> PathBuf {
        self.home().join("sessions").join(id).join("events.jsonl")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        process_guard::stop_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn replay(path: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(path).expect("the event log is not readable");
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("a log line is not valid JSON"))
        .collect()
}

#[test]
fn a_session_runs_its_whole_lifecycle() {
    let fixture = Fixture::new("lifecycle");

    let daemon = fixture.start_daemon();
    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "`resolute run --detach` failed: {stderr}");
    let id = stdout
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| line.starts_with("s_"))
        .unwrap_or_else(|| panic!("no session id in: {stdout:?}"))
        .to_string();

    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to appear in `resolute sessions`",
    );
    let (listed, _, _) = fixture.cli(&["sessions"]);
    assert!(
        ["running", "waiting_user_input", "detached"]
            .iter()
            .any(|state| listed.contains(state)),
        "the session is listed in no live state: {listed}"
    );
    let agent_at = listed
        .lines()
        .next()
        .and_then(|head| head.find("AGENT"))
        .expect("the header names an AGENT column");
    for line in listed.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let at = line.chars().nth(agent_at);
        assert!(
            at.is_some_and(|c| !c.is_whitespace()) && line.chars().nth(agent_at - 1) == Some(' '),
            "the state column pushed the table out of line:\n{listed}"
        );
    }

    let before = replay(&fixture.events_path(&id));
    assert!(
        before.iter().any(|e| e["type"] == "session_start"),
        "no session_start was written: {before:?}"
    );

    fixture.stop_daemon(daemon);
    assert!(
        !fixture.socket().exists(),
        "the daemon left its socket behind on a clean shutdown"
    );
    let daemon = fixture.start_daemon();

    let (listed, _, _) = fixture.cli(&["sessions", "--all"]);
    assert!(
        listed.contains(&id),
        "the session did not survive the restart: {listed}"
    );
    assert!(
        !listed.contains("completed") && !listed.contains("killed"),
        "a detached session came back terminal, so it can never be resumed: {listed}"
    );

    let mut attach = Owned::adopt(
        Command::new(BIN)
            .args(["attach", &id])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("`resolute attach` did not start"),
    );
    let keyboard = attach.take_stdin().expect("the attach client's keyboard");
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = attach.try_wait().expect("the attach client could not be polled") {
            break Some(status);
        }
        if Instant::now() > deadline {
            break None;
        }
        let _ = fixture.cli(&["detach", &id]);
        std::thread::sleep(Duration::from_millis(200));
    };
    drop(keyboard);
    let Some(status) = status else {
        panic!("an attach after the restart was never released by `resolute detach`");
    };
    let mut attached = String::new();
    std::io::Read::read_to_string(
        &mut attach.take_stdout().expect("the attach client's output"),
        &mut attached,
    )
    .expect("the attach client's output is readable");
    assert!(status.success(), "attaching after the restart failed: {attached}");
    assert!(attached.contains("Agent "), "the resumed plain session lost its agent identity: {attached:?}");
    assert!(!attached.contains('\u{1b}'), "attaching under NO_COLOR emitted terminal controls: {attached:?}");
    assert!(
        attached.contains("detached from another shell"),
        "attaching after the restart did not hold the session until it was released: {attached}"
    );

    let (raw, stderr, ok) = fixture.cli(&["log", &id, "--raw"]);
    assert!(ok, "`resolute log --raw` failed: {stderr}");
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(!lines.is_empty(), "`--raw` produced nothing");
    for line in &lines {
        serde_json::from_str::<serde_json::Value>(line)
            .unwrap_or_else(|e| panic!("`--raw` emitted a line that is not JSON: {line:?} ({e})"));
    }

    let after = replay(&fixture.events_path(&id));
    assert!(
        after.len() >= before.len(),
        "the log shrank across a restart: {} -> {}",
        before.len(),
        after.len()
    );
    for (index, event) in before.iter().enumerate() {
        assert_eq!(
            &after[index], event,
            "event {index} changed across the restart"
        );
    }

    let seqs: Vec<u64> = after.iter().filter_map(|e| e["seq"].as_u64()).collect();
    assert_eq!(seqs.len(), after.len(), "an event carries no seq");
    for (index, seq) in seqs.iter().enumerate() {
        assert_eq!(*seq, index as u64, "seq {seq} is out of order at {index}");
    }

    let final_state = after
        .iter()
        .rev()
        .find(|e| e["type"] == "session_state_change")
        .and_then(|e| e["payload"]["to_state"].as_str())
        .unwrap_or("created")
        .to_string();
    assert!(
        matches!(final_state.as_str(), "detached" | "running" | "created") || final_state.starts_with("waiting_"),
        "the session ended the restart in `{final_state}`, which cannot be resumed"
    );
    let (listed, _, _) = fixture.cli(&["sessions", "--all"]);
    assert!(
        listed.lines().any(|line| line.contains(&id) && !line.contains("completed") && !line.contains("killed") && !line.contains("failed")),
        "the session left by its last window is not live in the daemon: {listed}"
    );

    fixture.stop_daemon(daemon);
}

#[test]
fn a_daemon_recovers_the_session_it_owned() {
    let fixture = Fixture::new("recovery");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );

    let before = replay(&fixture.events_path(&id));
    let last_state = before
        .iter()
        .rev()
        .find(|e| e["type"] == "session_state_change")
        .and_then(|e| e["payload"]["to_state"].as_str())
        .unwrap_or("created")
        .to_string();
    assert!(
        last_state == "running" || last_state.starts_with("waiting_"),
        "the session was not live when the daemon was killed, so recovery is \
         untested: {last_state}"
    );

    daemon.kill_hard();
    let _ = std::fs::remove_file(fixture.socket());

    let daemon = fixture.start_daemon();

    let (listed, _, _) = fixture.cli(&["sessions", "--all"]);
    assert!(
        listed.contains(&id),
        "the session did not survive the kill: {listed}"
    );

    let after = replay(&fixture.events_path(&id));
    let recovered_state = after
        .iter()
        .rev()
        .find(|e| e["type"] == "session_state_change")
        .and_then(|e| e["payload"]["to_state"].as_str())
        .unwrap_or("created");
    assert_eq!(
        recovered_state, "detached",
        "a crashed session was not recovered to a resumable state: {after:?}"
    );
    let reason = after
        .iter()
        .rev()
        .find(|e| e["type"] == "session_state_change")
        .and_then(|e| e["payload"]["reason"].as_str())
        .unwrap_or("");
    assert_eq!(reason, "crash_recovery", "recovery did not record why");

    for (index, event) in before.iter().enumerate() {
        assert_eq!(
            &after[index], event,
            "event {index} changed across the crash"
        );
    }

    fixture.stop_daemon(daemon);
}

#[test]
fn every_event_written_validates_against_its_schema() {
    let fixture = Fixture::new("schema");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );

    let (_out, _err, _ok) = fixture.cli(&["kill", &id]);
    wait_until(
        || fixture.events_path(&id).is_file(),
        "the event log to exist",
    );
    std::thread::sleep(Duration::from_millis(500));

    let log = fixture.events_path(&id);
    let (out, stderr, ok) = fixture.cli(&["validate-schema", &log.display().to_string()]);
    assert!(
        ok,
        "the log a real session wrote does not validate:\n{stderr}"
    );
    assert!(out.contains("All valid"), "{out}");

    let corrupted = fixture.root.join("corrupt.jsonl");
    let mut text = std::fs::read_to_string(&log).unwrap();
    text.push_str(&("{\"seq\":999,\"ts\":\"".to_string() + &resolute::events::clock::iso8601(1_000_000_000) + "\",\"session\":\"s_x\",\"type\":\"not_a_real_event\",\"payload\":{}}\n"));
    std::fs::write(&corrupted, text).unwrap();
    let (_out, stderr, ok) = fixture.cli(&["validate-schema", &corrupted.display().to_string()]);
    assert!(!ok, "an unknown event type validated");
    assert!(stderr.contains("failed validation"), "{stderr}");

    fixture.stop_daemon(daemon);
}

#[test]
fn a_live_session_cannot_be_resumed_out_from_under_the_daemon() {
    let fixture = Fixture::new("twowriters");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );

    let (_, stderr, ok) = fixture.cli(&["resume", &id]);
    assert!(!ok, "a live session was resumed by a second process");
    assert!(
        stderr.contains("already running in this daemon") && stderr.contains(&format!("attach {id}")),
        "Error copy: say what happened and the command that works: {stderr}"
    );

    let events = replay(&fixture.events_path(&id));
    assert!(
        !events
            .iter()
            .any(|e| e["payload"]["to_state"] == "detached"),
        "the refused writer still wrote to the log: {events:?}"
    );
    let (out, _, _) = fixture.cli(&["sessions"]);
    assert!(
        out.contains(&id) && !out.contains("detached"),
        "the session was detached out from under the daemon: {out}"
    );

    fixture.stop_daemon(daemon);
}

#[test]
fn kill_takes_the_documented_force_flag() {
    let fixture = Fixture::new("killforce");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );

    let (out, stderr, ok) = fixture.cli(&["kill", &id, "--force"]);
    assert!(ok, "`resolute kill --force` failed: {stderr}{out}");
    assert!(
        !out.contains("usage: resolute run"),
        "the flag fell through to the usage banner:\n{out}"
    );
    assert!(out.contains("killed"), "{out}");

    let (_out, err, ok) = fixture.cli(&["kill", &id, "--gently"]);
    assert!(!ok, "an unknown flag must be refused");
    assert!(err.contains("--gently"), "the refusal must name it: {err}");

    fixture.stop_daemon(daemon);
}

#[test]
fn a_killed_session_is_terminal_and_cannot_be_attached() {
    let fixture = Fixture::new("killed");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );

    let (out, stderr, ok) = fixture.cli(&["kill", &id]);
    assert!(ok, "`resolute kill` failed: {stderr}");
    assert!(out.contains("killed"), "{out}");

    wait_until(
        || {
            let (_, err, ok) = fixture.cli(&["attach", &id]);
            !ok && err.contains("has already ended")
        },
        "the killed session to become terminal",
    );

    let (_, stderr, ok) = fixture.cli(&["attach", &id]);
    assert!(!ok, "a killed session accepted an attach");
    assert!(
        stderr.contains(&format!(
            "Session {id} has already ended (stopped), so it cannot be attached or resumed. `resolute log {id}` shows its record."
        )),
        "the declared sentence, naming the state: {stderr}"
    );

    let (_, stderr, ok) = fixture.cli(&["resume", &id]);
    assert!(!ok, "a killed session was resumed");
    assert!(
        stderr.contains("stopped"),
        "a refusal to resume must name the state it refused on: {stderr}"
    );

    let (out, stderr, ok) = fixture.cli(&["log", &id, "--raw"]);
    assert!(ok, "`resolute log` refused a killed session: {stderr}");
    assert!(
        out.contains("session_start"),
        "the preserved log did not replay: {out}"
    );
    assert!(
        out.contains("session_end"),
        "a killed session's log must carry its session_end: {out}"
    );

    fixture.stop_daemon(daemon);
}

#[test]
fn the_reason_given_for_a_kill_is_written_to_the_daemon_log() {
    let fixture = Fixture::new("kill-reason");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );

    let (out, stderr, ok) = fixture.cli(&["kill", &id, "--reason", "it was looping on one file"]);
    assert!(ok, "`resolute kill --reason` failed: {stderr}");
    assert!(out.contains("killed"), "{out}");

    let log = resolute::storage::Layout::at(fixture.home()).daemon_log();
    let written = std::fs::read_to_string(&log)
        .unwrap_or_else(|why| panic!("the daemon log at {} is not readable: {why}", log.display()));
    assert!(
        written.contains(&format!(
            "session={id} killed by the operator, who gave the reason: it was looping on one file"
        )),
        "the reason the operator gave for the kill is not in the daemon log:\n{written}"
    );
    wait_until(
        || replay(&fixture.events_path(&id)).iter().any(|e| e["type"] == "session_end"),
        "the killed session to write its end",
    );
    let ended = replay(&fixture.events_path(&id))
        .into_iter()
        .find(|e| e["type"] == "session_end")
        .expect("a session_end");
    assert_eq!(ended["payload"]["final_state"], "killed", "the control failed: {ended}");
    assert_eq!(
        ended["payload"]["reason_given"], "it was looping on one file",
        "the session's own log does not say why it was killed, and the daemon log rotates away: {ended}"
    );

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let quiet = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&quiet)
        },
        "the second session to register",
    );
    let (_, stderr, ok) = fixture.cli(&["kill", &quiet]);
    assert!(ok, "{stderr}");
    wait_until(
        || replay(&fixture.events_path(&quiet)).iter().any(|e| e["type"] == "session_end"),
        "the second session to write its end",
    );
    let unexplained = replay(&fixture.events_path(&quiet))
        .into_iter()
        .find(|e| e["type"] == "session_end")
        .expect("a session_end");
    assert!(unexplained["payload"].get("reason_given").is_none(), "a kill with no reason recorded one: {unexplained}");

    let (_, stderr, ok) = fixture.cli(&["kill", &id, "--reason"]);
    assert!(!ok, "a `--reason` with nothing after it was accepted");
    assert!(stderr.contains("--reason"), "{stderr}");

    fixture.stop_daemon(daemon);
}

#[test]
fn a_session_handed_to_the_daemon_starts_in_the_mode_it_was_asked_for() {
    let fixture = Fixture::new("daemon-mode");
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach", "--mode", "deep-reasoning"]);
    assert!(ok, "`resolute run --detach --mode` failed: {stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || replay(&fixture.events_path(&id)).iter().any(|e| e["type"] == "session_start"),
        "the session to write its start",
    );

    let started = replay(&fixture.events_path(&id))
        .into_iter()
        .find(|e| e["type"] == "session_start")
        .expect("a session_start");
    assert_eq!(
        started["payload"]["mode"], "deep-reasoning",
        "a session handed to the daemon did not start in the mode it was asked for: {started}"
    );

    fixture.stop_daemon(daemon);
}

#[test]
fn the_reason_given_for_a_kill_is_written_to_the_log_the_operator_configured() {
    let fixture = Fixture::new("kill-reason-configured");
    let configured = fixture.home().join("logs").join("configured.log");
    std::fs::write(
        fixture.home().join("config.toml"),
        format!("[daemon]\nshutdown_grace_secs = 1\nlog_path = \"{}\"\n", configured.display()),
    )
    .unwrap();
    let daemon = fixture.start_daemon();

    let (stdout, stderr, ok) = fixture.cli(&["run", "--detach"]);
    assert!(ok, "{stderr}");
    let id = stdout.lines().next().unwrap().trim().to_string();
    wait_until(
        || {
            let (out, _, _) = fixture.cli(&["sessions"]);
            out.contains(&id)
        },
        "the session to register",
    );
    let (out, stderr, ok) = fixture.cli(&["kill", &id, "--reason", "it was looping on one file"]);
    assert!(ok, "`resolute kill --reason` failed: {stderr}");
    assert!(out.contains("killed"), "{out}");

    let line = format!("session={id} killed by the operator, who gave the reason: it was looping on one file");
    let written = std::fs::read_to_string(&configured)
        .unwrap_or_else(|why| panic!("the configured daemon log at {} is not readable: {why}", configured.display()));
    assert!(written.contains("listening on"), "the control failed: the daemon does not log to {}:\n{written}", configured.display());
    let default = fixture.home().join("daemon.log");
    assert!(
        written.contains(&line),
        "the reason went somewhere other than the log the operator configured.\n{}:\n{written}\n{}:\n{}",
        configured.display(),
        default.display(),
        reads::read_for_a_message(&default)
    );
    fixture.stop_daemon(daemon);
}
