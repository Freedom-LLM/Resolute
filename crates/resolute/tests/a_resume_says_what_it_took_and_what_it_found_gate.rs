mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use resolute::session::live::LiveSession;
use resolute::session::state::State;
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn scratch(tag: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-resume-says-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("project")).unwrap();
    root
}

fn open_a_session(root: &Path) -> LiveSession {
    LiveSession::start(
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
    .unwrap()
}

fn screen(root: &Path, args: &[&str]) -> String {
    let run = Command::new(BIN)
        .args(args)
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .output()
        .expect("the binary did not run");
    String::from_utf8_lossy(&run.stdout).into_owned()
        + &String::from_utf8_lossy(&run.stderr)
}

fn left_mid_turn(root: &Path) -> String {
    let mut session = open_a_session(root);
    session
        .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    session.user_msg("hold this turn open").unwrap();
    session.id().to_string()
}

fn left_waiting_for_its_operator(root: &Path) -> String {
    let mut session = open_a_session(root);
    session
        .transition(State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    session.user_msg("a turn that was answered").unwrap();
    session
        .model_turn(Some("answered"), &[], "stop", None, None, false, 1)
        .unwrap();
    session
        .transition(State::WaitingUserInput, resolute::session::state::Reason::WaitingForUser)
        .unwrap();
    session.id().to_string()
}

#[test]
fn a_resume_names_the_session_it_took_and_the_state_it_replayed_to() {
    let root = scratch("waiting");
    let _stopped = common::processes::FixtureRoot(root.clone());
    let id = left_waiting_for_its_operator(&root);

    let said = screen(&root, &["resume", &id]);
    assert!(
        said.contains(&id),
        "`resume` never names the session it took, so an operator watching cannot \
         tell which one this is:\n{said}"
    );
    assert!(
        said.contains("waiting_user_input"),
        "`resume` does not say what state it replayed the log to:\n{said}"
    );
    assert!(
        said.contains("after 1 turn and 0 tool calls"),
        "`resume` does not count what it replayed, or counts it in the plural for \
         one:\n{said}"
    );
}

#[test]
fn a_resume_says_what_the_reopen_wrote_into_the_record() {
    let root = scratch("midturn");
    let _stopped = common::processes::FixtureRoot(root.clone());
    let id = left_mid_turn(&root);

    let said = screen(&root, &["resume", &id]);
    assert!(
        said.contains(&id),
        "`resume` never names the session it took:\n{said}"
    );
    assert!(
        said.contains("has no recorded answer"),
        "reopening the log wrote an ending for an interrupted turn into the durable \
         record and told the operator nothing about it, so the record is honest and \
         the person is not:\n{said}"
    );
    assert!(
        said.contains("Reopening it wrote"),
        "the interruption is not attributed to the reopen, so it reads as something \
         that has just happened rather than something recovered:\n{said}"
    );
}

#[test]
fn control_a_session_that_needed_no_recovery_claims_none() {
    let root = scratch("clean");
    let _stopped = common::processes::FixtureRoot(root.clone());
    let id = left_waiting_for_its_operator(&root);

    let said = screen(&root, &["resume", &id]);
    assert!(
        said.contains("as it was left: detached, with no terminal attached"),
        "a resume does not say, in words, where the session was left:\n{said}"
    );
    assert!(
        !said.contains("Reopening it wrote"),
        "a session that was left cleanly is told something was recovered, so the \
         notice says nothing about the session it is describing:\n{said}"
    );
    assert!(
        !said.contains("was still open when this") && !said.contains("has no recorded answer"),
        "an ending was written for a turn that was never interrupted:\n{said}"
    );
}

#[test]
fn control_a_fresh_run_says_nothing_about_resuming() {
    let root = scratch("fresh");
    let _stopped = common::processes::FixtureRoot(root.clone());
    let said = screen(&root, &["run", "--help"]);
    assert!(
        !said.contains("as it was left:"),
        "a command that resumed nothing announces a resume:\n{said}"
    );
}

#[test]
fn the_reopen_reports_every_ending_it_wrote() {
    let root = scratch("reported");
    let _stopped = common::processes::FixtureRoot(root.clone());
    let id = left_mid_turn(&root);
    let layout = Layout::at(root.join("home"));
    let resumed = LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume");

    assert_eq!(
        resumed.reopened().len(),
        1,
        "the reopen wrote an ending into the log and reported {:?} of them",
        resumed.reopened()
    );
    assert!(
        resumed.reopened()[0].contains("has no recorded answer"),
        "what the reopen reports is not what it wrote: {:?}",
        resumed.reopened()
    );
    drop(resumed);
    let again = LiveSession::resume(&layout, Policy::default(), 4096, &id).expect("resume");
    assert!(
        again.reopened().is_empty(),
        "a second reopen reports an ending it did not write, so the operator is told \
         twice about one interruption: {:?}",
        again.reopened()
    );
}

#[test]
fn a_receipted_crash_gap_is_repaired_and_an_unreceipted_append_stays_a_mismatch() {
    let began = std::time::Instant::now();
    for receipted in [true, false] {
        let root = scratch(if receipted { "receipted-chain-gap" } else { "unchosen-append" });
        let _stopped = common::processes::FixtureRoot(root.clone());
        let layout = Layout::at(root.join("home"));
        let mut session = open_a_session(&root);
        session.transition(State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
        let id = session.id().to_string();
        let path = layout.session_events(&id);
        let seq = session.last_seq() + 1;
        let event = resolute::events::Event::new(seq, resolute::events::clock::now_iso8601(), &id, "user_msg", serde_json::json!({"content":"interrupted append","storage":"inline"}).as_object().unwrap().clone());
        assert!(resolute::events::validate(&event).is_ok());
        let line = event.to_json();
        if receipted {
            let chain_path = path.with_file_name(resolute::events::chain::FILE);
            let before = std::fs::read(&chain_path).unwrap();
            resolute::events::log::EventLog::open(&layout, &id, Policy::default(), 4096).unwrap().append(event).unwrap();
            std::fs::write(&chain_path, before).unwrap();
        } else {
            resolute::storage::atomic::append_line(&path, &line, Policy::default()).unwrap();
        }
        drop(session);
        assert!(matches!(resolute::events::chain::verify(&path), resolute::events::chain::Verdict::Extended { .. }));
        let said = screen(&root, &["resume", &id, "--no-setup"]);
        let verdict = resolute::events::chain::verify(&path);
        let verified = screen(&root, &["sessions", "verify", &id]);
        eprintln!("receipted={receipted} verdict={verdict:?} resume={said} verify={verified}");
        if receipted {
            assert!(verdict.holds(), "receipt-bound crash was not repaired: {verdict:?}");
            assert!(said.contains("had no chain entry; they are chained now"), "the operator was not told: {said}");
            assert!(!said.contains("does not match its chain"), "recovery retained the stale warning: {said}");
            assert!(verified.contains("match the chain"), "verify still reports the crash as an edit: {verified}");
        } else {
            assert!(!verdict.holds(), "a valid-looking append was laundered");
            assert!(said.contains("Resume refused") && said.contains("Manual:"), "an unauthenticated append was not refused with its recovery procedure: {said}");
            assert!(!said.contains("had no chain entry; they are chained now"), "an edit was claimed as recovery: {said}");
        }
    }
    eprintln!("CLI crash gap and edit control took {:?}", began.elapsed());
}
