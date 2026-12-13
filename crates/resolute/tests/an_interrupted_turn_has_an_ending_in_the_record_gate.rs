use std::path::{Path, PathBuf};
use std::process::Command;

use resolute::session::live::LiveSession;
use resolute::session::state::State;
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn scratch(tag: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-interrupted-turn-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("project")).unwrap();
    root
}

fn open_a_session(root: &Path) -> LiveSession {
    let layout = Layout::at(root.join("home"));
    let mut snapshot = serde_json::Map::new();
    snapshot.insert("context_management".into(), serde_json::Value::from(true));
    LiveSession::start(
        &layout,
        Policy::default(),
        4096,
        root.join("project").to_str().unwrap(),
        "probe-model",
        snapshot,
        None,
        None,
        None,
        None,
    )
    .unwrap()
}

fn events(root: &Path, id: &str) -> Vec<serde_json::Value> {
    let path = Layout::at(root.join("home")).session(id).join("events.jsonl");
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn interruptions(events: &[serde_json::Value]) -> Vec<&serde_json::Value> {
    events
        .iter()
        .filter(|event| {
            event["type"] == "error"
                && event["payload"]["source"] == "other"
                && event["payload"]["context"]["cause"] == "crash_recovery"
                && event["payload"]["context"]["turn_seq"].is_u64()
        })
        .collect()
}

#[test]
fn a_turn_left_open_by_a_stopped_process_is_given_an_ending_when_the_log_is_reopened() {
    let root = scratch("open");
    let id = {
        let mut session = open_a_session(&root);
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.user_msg("hold this turn open").unwrap();
        session.id().to_string()
    };

    let before = events(&root, &id);
    let asked = before
        .iter()
        .find(|event| event["type"] == "user_msg")
        .expect("the fixture never asked for a turn")["seq"]
        .as_u64()
        .unwrap();
    assert_eq!(
        before.last().unwrap()["type"],
        "user_msg",
        "the fixture must leave the record ending mid-turn: {before:?}"
    );
    assert!(
        interruptions(&before).is_empty(),
        "the fixture already carried an ending: {before:?}"
    );

    let layout = Layout::at(root.join("home"));
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume");
    drop(resumed);

    let after = events(&root, &id);
    let found = interruptions(&after);
    assert_eq!(
        found.len(),
        1,
        "reopening the log wrote {} endings for one interrupted turn: {after:?}",
        found.len()
    );
    let ending = found[0];
    assert_eq!(ending["payload"]["context"]["turn_seq"].as_u64(), Some(asked));
    assert_eq!(
        ending["payload"]["context"]["outcome"], "unknown",
        "an ending that does not say the outcome is unknown claims one: {ending}"
    );
    assert_eq!(
        ending["payload"]["context"]["state_when_interrupted"], "running",
        "{ending}"
    );
    assert!(
        ending["seq"].as_u64().unwrap() > asked,
        "the ending was written before the turn it ends: {ending}"
    );
    let message = ending["payload"]["message"].as_str().unwrap();
    assert!(
        ending["payload"]["context"]["turn_seq"].as_u64() == Some(asked) && message.contains("is unknown"),
        "the ending does not name the turn or say the outcome is unknown: {message}"
    );
    assert!(
        !message.contains("  "),
        "the ending carries a run of spaces from a wrapped literal: {message}"
    );
}

#[test]
fn an_ending_written_once_is_not_written_again_when_the_log_is_reopened() {
    let root = scratch("twice");
    let id = {
        let mut session = open_a_session(&root);
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.user_msg("hold this turn open").unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));
    for _ in 0..3 {
        drop(LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume"));
    }
    let after = events(&root, &id);
    assert_eq!(
        interruptions(&after).len(),
        1,
        "three reopens wrote more than one ending for one turn: {after:?}"
    );
}

#[test]
fn a_session_waiting_for_its_operator_is_not_told_a_turn_was_interrupted() {
    let root = scratch("waiting");
    let id = {
        let mut session = open_a_session(&root);
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.user_msg("say it").unwrap();
        session
            .model_turn(Some("said"), &[], "stop", None, None, false, 1)
            .unwrap();
        session
            .transition(State::WaitingUserInput, resolute::session::state::Reason::WaitingForUser)
            .unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));
    drop(LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume"));
    let after = events(&root, &id);
    assert!(
        interruptions(&after).is_empty(),
        "a turn the model answered was reported as interrupted: {after:?}"
    );
}

#[test]
fn a_turn_the_model_answered_is_not_reported_as_interrupted_when_the_state_never_moved_on() {
    let root = scratch("answered");
    let id = {
        let mut session = open_a_session(&root);
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.user_msg("say it").unwrap();
        session
            .model_turn(Some("said"), &[], "stop", None, None, false, 1)
            .unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));
    drop(LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume"));
    let after = events(&root, &id);
    assert!(
        interruptions(&after).is_empty(),
        "the model answered at the last event and the reopen still claimed the \
         outcome is unknown: {after:?}"
    );
}

#[test]
fn an_ask_left_unanswered_before_the_session_ever_ran_is_given_an_ending_too() {
    let root = scratch("never-ran");
    let id = {
        let mut session = open_a_session(&root);
        session.user_msg("hold this turn open").unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));
    drop(LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume"));
    let after = events(&root, &id);
    assert_eq!(
        interruptions(&after).len(),
        1,
        "an ask that was never answered got no ending because of the state it was \
         left in: {after:?}"
    );
}

#[test]
fn the_operator_reading_the_log_is_shown_the_interrupted_turn() {
    let root = scratch("read-back");
    let id = {
        let mut session = open_a_session(&root);
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.user_msg("hold this turn open").unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));
    drop(LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume"));

    let shown = Command::new(BIN)
        .args(["log", &id, "--no-color"])
        .env("RESOLUTE_HOME", root.join("home"))
        .current_dir(root.join("project"))
        .output()
        .unwrap();
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&shown.stdout),
        String::from_utf8_lossy(&shown.stderr)
    );
    let squeezed: String = screen.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        squeezed.contains("has no recorded answer"),
        "the log does not show the operator that a turn was interrupted:\n{screen}"
    );
}
