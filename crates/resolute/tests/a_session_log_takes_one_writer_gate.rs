mod common;

use std::path::{Path, PathBuf};

use resolute::session::live::LiveSession;
use resolute::session::state::State;
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

fn scratch(tag: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-one-writer-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("project")).unwrap();
    root
}

fn a_session_left_open(root: &Path) -> String {
    let mut session = LiveSession::start(
        &Layout::at(root.join("home")),
        Policy::default(),
        4096,
        root.join("project").to_str().unwrap(),
        "probe-model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .unwrap();
    session
        .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    let id = session.id().to_string();
    std::mem::forget(session);
    id
}

#[test]
fn a_second_worker_on_one_log_is_refused() {
    let root = scratch("held");
    let id = a_session_left_open(&root);
    let layout = Layout::at(root.join("home"));

    let refused = LiveSession::resume(&layout, Policy::default(), 4096, &id)
        .err()
        .unwrap_or_else(|| {
            panic!(
                "a second worker opened a session log already held by another worker in this process; each append-only session log must have one writer"
            )
        });
    assert!(
        refused.contains(&id),
        "the refusal does not name the session it refused: {refused}"
    );
    assert!(
        refused.contains("one writer"),
        "the refusal does not say why one worker at a time is the rule: {refused}"
    );
}

#[test]
fn control_a_session_nobody_is_holding_can_be_resumed() {
    let root = scratch("released");
    let id = {
        let mut session = LiveSession::start(
            &Layout::at(root.join("home")),
            Policy::default(),
            4096,
            root.join("project").to_str().unwrap(),
            "probe-model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));

    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id);
    assert!(
        resumed.is_ok(),
        "a session no worker is holding was refused, so the refusal in the test \
         beside this says nothing about a second writer: {:?}",
        resumed.err()
    );
}

#[test]
fn control_the_claim_is_given_up_when_the_worker_goes() {
    let root = scratch("given-up");
    let id = {
        let mut session = LiveSession::start(
            &Layout::at(root.join("home")),
            Policy::default(),
            4096,
            root.join("project").to_str().unwrap(),
            "probe-model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        session
            .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
            .unwrap();
        session.id().to_string()
    };
    let layout = Layout::at(root.join("home"));

    for attempt in 1..=3 {
        let held = LiveSession::resume(&layout, Policy::default(), 4096, &id)
            .unwrap_or_else(|why| {
                panic!("resume {attempt} was refused, so the claim outlives its worker: {why}")
            });
        drop(held);
    }
}
