use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

use resolute::session::state::{ALL_STATES, State, successors};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-gate-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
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

#[test]
fn a_session_the_daemon_leaves_behind_lands_in_one_state_and_that_state_has_an_exit() {
    let stranded: Vec<State> = ALL_STATES
        .into_iter()
        .filter(|state| state.is_detachable())
        .filter(|state| !successors(*state).contains(&State::Detached))
        .collect();
    assert!(
        stranded.is_empty(),
        "these states survive a daemon going away but do not reach `detached`, so a \
         session in one of them is left somewhere this gate does not check: {:?}",
        stranded
            .iter()
            .map(|state| state.as_str())
            .collect::<Vec<_>>()
    );

    let exits: Vec<State> = successors(State::Detached)
        .into_iter()
        .filter(|next| next.is_terminal())
        .collect();
    assert!(
        !exits.is_empty(),
        "`detached` is where every session the daemon leaves behind ends up, and it \
         has no transition to a terminal state, so an operator who wants to abandon \
         one has to run the work they wanted to abandon. Its only exits are {:?}",
        successors(State::Detached)
            .into_iter()
            .map(|next| next.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_detached_session_is_abandoned_by_resolute_kill_without_being_resumed() {
    let fixture = Fixture::new("abandon-detached");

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
    daemon.stop();
    let daemon = fixture.start_daemon();

    let (listed, _, _) = fixture.cli(&["sessions", "--all"]);
    assert!(
        listed.contains("detached"),
        "the session did not come back detached, so this gate is not driving the \
         state it names: {listed}"
    );

    let (killed, stderr, ok) = fixture.cli(&["kill", &id]);
    assert!(
        ok,
        "`resolute kill` refused a detached session, leaving no way out of it but \
         running it: {stderr}"
    );
    assert!(
        killed.contains("abandoned") && killed.contains("detached"),
        "`resolute kill` did the abandon without saying so, so the operator cannot \
         tell it from stopping a running session: {killed:?}"
    );

    let (after, _, _) = fixture.cli(&["sessions", "--all"]);
    let row = after
        .lines()
        .find(|line| line.contains(&id))
        .unwrap_or_else(|| panic!("the session is gone from the listing: {after}"));
    assert!(
        row.contains("killed"),
        "the session did not read back as killed, so `resolute sessions clean` still \
         cannot reach it: {row}"
    );

    let log = std::fs::read_to_string(
        fixture
            .home()
            .join("sessions")
            .join(&id)
            .join("events.jsonl"),
    )
    .expect("the event log is not readable");
    let events: Vec<serde_json::Value> = log
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a log line is not valid JSON"))
        .collect();
    assert!(
        events.iter().any(|e| e["type"] == "session_state_change"
            && e["payload"]["from_state"] == "detached"
            && e["payload"]["to_state"] == "killed"),
        "the log ends the session as killed without recording that it left detached,          so it says the session finished in a state it is never shown entering: {:?}",
        events
            .iter()
            .filter(|e| e["type"] == "session_state_change" || e["type"] == "session_end")
            .collect::<Vec<_>>()
    );

    let (cleaned, stderr, ok) = fixture.cli(&["sessions", "clean", "--older-than", "0s", "--dry-run"]);
    assert!(ok, "`resolute sessions clean` failed: {stderr} {cleaned}");
    assert!(
        cleaned.contains(&id),
        "`resolute sessions clean` does not offer the session, so the abandon did not \
         bring it within reach of the command that clears finished sessions: {cleaned}"
    );

    daemon.stop();
}

#[test]
fn a_reason_given_for_killing_a_session_the_daemon_left_is_in_its_ending() {
    let fixture = Fixture::new("abandon-reason");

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
    daemon.stop();
    let _daemon = fixture.start_daemon();

    let (killed, stderr, ok) = fixture.cli(&["kill", &id, "--reason", "it was left over from yesterday"]);
    assert!(ok && killed.contains("abandoned"), "the control failed: the detached session was not abandoned: {killed} {stderr}");

    let log = std::fs::read_to_string(fixture.home().join("sessions").join(&id).join("events.jsonl"))
        .expect("the event log is not readable");
    let ending = log
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|e| e["type"] == "session_end")
        .unwrap_or_else(|| panic!("the abandoned session has no ending: {log}"));
    assert_eq!(
        ending["payload"]["reason_given"], "it was left over from yesterday",
        "the operator gave a reason for the kill and the session's own ending does not hold it: {ending}"
    );
}

#[test]
fn a_list_of_the_sessions_the_daemon_holds_cut_at_its_limit_says_how_many_there_are() {
    let fixture = Fixture::new("held-past-the-limit");
    let _daemon = fixture.start_daemon();
    for _ in 0..25 {
        let (_, stderr, ok) = fixture.cli(&["run", "--detach"]);
        assert!(ok, "`resolute run --detach` failed: {stderr}");
    }
    let counted = || {
        let (out, _, _) = fixture.cli(&["sessions", "--all", "--limit", "100", "--json"]);
        serde_json::from_str::<serde_json::Value>(out.trim()).ok().and_then(|said| said["sessions"].as_array().map(Vec::len)).unwrap_or(0)
    };
    wait_until(|| counted() == 25, "the 25 sessions to be listed");

    let (shown, stderr, ok) = fixture.cli(&["sessions", "--all"]);
    assert!(ok, "{stderr}");
    assert_eq!(shown.lines().filter(|line| line.starts_with("s_")).count(), 20, "the control failed: the list did not stop at its default limit: {shown}");
    assert!(shown.contains("Showing 20 of 25"), "a list of the sessions the daemon holds, cut at 20 of 25, does not say so: {shown}");
    assert!(shown.contains("--all --limit 25"), "a list cut at its limit does not say how to see all of it: {shown}");

    let (whole, _, _) = fixture.cli(&["sessions", "--all", "--limit", "25"]);
    assert!(!whole.contains("Showing"), "a list shown whole is said to be cut: {whole}");

    let (json, _, _) = fixture.cli(&["sessions", "--all", "--json"]);
    let said: serde_json::Value = serde_json::from_str(json.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {json}"));
    assert_eq!(said["sessions"].as_array().map(Vec::len), Some(20), "{said}");
    assert_eq!(said["matching"], 25, "the JSON list of the sessions the daemon holds does not carry how many match: {said}");
}
