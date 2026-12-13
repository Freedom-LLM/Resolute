mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

const WAKE_WORDS: &str = "A canary you set has reported";

fn a_session_left_detached(fixture: &Fixture, provider: &FakeProvider) -> String {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let first = fixture.cli_stdin(&["run", "--no-setup"], "first\n");
    fixture.stop_daemon();
    std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .unwrap_or_else(|| panic!("the control failed: no session:\n{}", first.all()))
}

fn a_canary_that_finishes_soon(fixture: &Fixture, session: &str) {
    a_canary_watching(fixture, session, &[], &["file_stalled=1"]);
}

fn a_canary_that_alerts_soon_and_keeps_watching(fixture: &Fixture, session: &str) {
    a_canary_watching(fixture, session, &["file_stalled=1"], &["file_stalled=1000"]);
}

fn a_canary_watching(fixture: &Fixture, session: &str, alerts: &[&str], completion: &[&str]) {
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::write(fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action".to_string(), json!("create")),
        ("name".to_string(), json!("build_watch")),
        ("target_type".to_string(), json!("file")),
        ("target".to_string(), json!(fixture.project().join("build.log").display().to_string())),
        ("interval_sec".to_string(), json!(5)),
        ("metrics".to_string(), json!(["size_bytes"])),
        ("alert_conditions".to_string(), json!(alerts)),
        ("completion_criteria".to_string(), json!(completion)),
    ]
    .into_iter()
    .collect();
    resolute::tools::canary::actions::run(&layout, resolute::storage::perms::Policy::default(), session, None, resolute::tools::canary::actions::By::Operator, &args)
        .expect("a canary for the session");
}

fn a_request_saying(provider: &FakeProvider, words: &str) -> bool {
    provider.requests().iter().any(|request| request.to_string().contains(words))
}

fn the_wake_carried_the_report(provider: &FakeProvider) -> bool {
    provider.requests().iter().any(|request| {
        let text = request.to_string();
        text.contains(WAKE_WORDS) && text.contains("Canary `build_watch`: complete")
    })
}

fn waited_for(seconds: u64, done: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if done() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    done()
}

#[test]
fn a_detached_session_is_resumed_and_told_when_its_canary_reports() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Heard it.")]);
    let fixture = Fixture::new("canary-wakes-detached");
    let session = a_session_left_detached(&fixture, &provider);
    assert_eq!(provider.requests().len(), 1, "the control failed: the first turn did not reach the model once");
    a_canary_that_finishes_soon(&fixture, &session);

    let daemon = fixture.start_daemon();
    let heard = waited_for(60, || a_request_saying(&provider, WAKE_WORDS));
    let events = common::reads::must_read(&fixture.home().join("sessions").join(&session).join("events.jsonl"));
    fixture.stop_daemon();
    drop(daemon);

    assert!(
        heard,
        "the canary finished while its session was detached and nobody resumed the session to tell it, so the model heard nothing \
         until someone typed: {} request(s) reached the model",
        provider.requests().len()
    );
    assert!(
        events.lines().any(|line| line.contains("\"canary_complete\"")),
        "the session was woken but the canary's report did not reach its log:\n{events}"
    );
    assert!(the_wake_carried_the_report(&provider), "the session was woken, but the model was not given what the canary said");
}

#[test]
fn a_wake_recalls_no_memory_and_the_operators_own_prompt_does() {
    let provider = FakeProvider::start(vec![Reply::text("{\"selected\": []}"), Reply::text("First."), Reply::text("Heard it.")]);
    let fixture = Fixture::new("canary-wake-no-recall");
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "earlier", None, json!({"action": "write", "topic": "build-notes", "description": "How the build is watched", "content": "The build log grows while it runs."}).as_object().unwrap()).unwrap();
    let pickers = |provider: &FakeProvider| provider.requests().iter().filter(|request| request.to_string().contains("You choose which saved memories will clearly help")).count();
    let session = a_session_left_detached(&fixture, &provider);
    assert_eq!(pickers(&provider), 1, "the control failed: the operator's own prompt did not recall");
    a_canary_that_finishes_soon(&fixture, &session);
    let daemon = fixture.start_daemon();
    let heard = waited_for(60, || a_request_saying(&provider, WAKE_WORDS));
    fixture.stop_daemon();
    drop(daemon);
    assert!(heard, "the control failed: the canary never woke the session");
    assert_eq!(pickers(&provider), 1, "a canary's wake sent the operator's memory list to the model and attached memories to a turn the operator did not start");
}

#[test]
fn an_ended_session_is_not_resumed_when_its_canary_reports() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Heard it.")]);
    let fixture = Fixture::new("canary-ended-not-resumed");
    let session = a_session_left_detached(&fixture, &provider);
    let ending = fixture.start_daemon();
    let ended = fixture.cli(&["kill", &session]);
    fixture.stop_daemon();
    drop(ending);
    let state = resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), &session).map(|meta| meta.state);
    assert!(
        state.is_some_and(|state| state.is_terminal()),
        "the control failed: the session did not end ({state:?}):\n{}",
        ended.all()
    );
    a_canary_that_finishes_soon(&fixture, &session);

    let daemon = fixture.start_daemon();
    let finished = waited_for(60, || {
        resolute::tools::canary::state::for_agent(&resolute::storage::Layout::at(fixture.home()), None)
            .iter()
            .any(|canary| canary.name == "build_watch" && !canary.active())
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    fixture.stop_daemon();
    drop(daemon);

    assert!(finished, "the control failed: the canary never finished, so this row measured nothing");
    assert!(
        !a_request_saying(&provider, WAKE_WORDS),
        "a session that had ended was resumed to hear its canary"
    );
}

fn a_client_typing(fixture: &Fixture, provider: &FakeProvider) -> (common::processes::Owned, std::process::ChildStdin) {
    use std::io::Write;
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let mut client = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(common::answering_on_stdin(&["run", "--no-setup"]))
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the binary did not run"),
    );
    let mut typing = client.take_stdin().expect("the client's input");
    typing.write_all(b"first\n").unwrap();
    typing.flush().unwrap();
    (client, typing)
}

fn the_session(fixture: &Fixture) -> Option<String> {
    common::reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
}

#[test]
fn a_report_heard_during_a_turn_does_not_wake_the_session_again_after_it() {
    let fixture = Fixture::new("canary-heard-in-the-turn");
    let read = fixture.project().join("build.log");
    let provider = FakeProvider::start_holding(
        vec![Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", read.display())), Reply::text("Done."), Reply::text("Again.")],
        0,
        std::time::Duration::from_secs(15),
    );
    let (mut client, typing) = a_client_typing(&fixture, &provider);
    let asked = waited_for(30, || provider.requests().len() == 1);
    let session = the_session(&fixture).filter(|_| asked);
    if let Some(session) = session.as_deref() {
        a_canary_that_alerts_soon_and_keeps_watching(&fixture, session);
    }
    let answered = session.is_some() && waited_for(60, || provider.requests().len() >= 2);
    let carried = answered && provider.requests().get(1).is_some_and(|request| request.to_string().contains("Canary `build_watch`: alert"));
    std::thread::sleep(std::time::Duration::from_secs(15));
    let after = provider.requests().len();
    drop(typing);
    let _ = client.kill();
    fixture.stop_daemon();

    assert!(answered, "the control failed: the turn did not take its second step");
    assert!(carried, "the control failed: the canary's report did not reach the turn's second step, so this row measured nothing");
    assert_eq!(
        after, 2,
        "the canary's report was heard during the turn, and the session was woken again after it to hear it a second time"
    );
}

#[test]
fn a_session_waiting_at_its_prompt_is_told_at_once_when_its_canary_reports() {
    use std::io::Write;
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Heard it.")]);
    let fixture = Fixture::new("canary-wakes-at-the-prompt");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let mut client = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(common::answering_on_stdin(&["run", "--no-setup"]))
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the binary did not run"),
    );
    let mut typing = client.take_stdin().expect("the client's input");
    typing.write_all(b"first\n").unwrap();
    typing.flush().unwrap();
    let answered = waited_for(30, || provider.requests().len() == 1);
    let session = the_session(&fixture);
    let held = answered && session.is_some();
    if let Some(session) = session.as_deref().filter(|_| held) {
        std::thread::sleep(std::time::Duration::from_secs(1));
        a_canary_that_finishes_soon(&fixture, session);
    }
    let heard = held && waited_for(60, || a_request_saying(&provider, WAKE_WORDS));
    let typed_nothing_more = provider.requests().len();
    drop(typing);
    let _ = client.kill();
    fixture.stop_daemon();

    let carried = the_wake_carried_the_report(&provider);
    assert!(held, "the control failed: the first turn did not run in a session");
    assert!(carried || !heard, "the session was woken, but the model was not given what the canary said");
    assert!(
        heard,
        "the canary finished while its session waited at the prompt, and the model was not told until someone typed: \
         {typed_nothing_more} request(s) reached the model"
    );
}

#[test]
fn a_live_session_with_no_window_stays_live_after_its_canary_turn() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Heard it.")]);
    let fixture = Fixture::new("canary-woken-stays-live");
    let (mut client, typing) = a_client_typing(&fixture, &provider);
    let asked = waited_for(30, || provider.requests().len() == 1);
    let session = the_session(&fixture).filter(|_| asked);
    std::thread::sleep(std::time::Duration::from_secs(1));
    drop(typing);
    let _ = client.kill();
    let _ = client.wait();
    let live_without_a_window = session.as_deref().is_some_and(|id| {
        waited_for(10, || {
            fixture.cli(&["sessions"]).all().lines().any(|line| line.contains(id) && !line.contains("detached"))
        })
    });
    if let Some(session) = session.as_deref().filter(|_| live_without_a_window) {
        a_canary_that_finishes_soon(&fixture, session);
    }
    let heard = live_without_a_window && waited_for(60, || a_request_saying(&provider, WAKE_WORDS));
    std::thread::sleep(std::time::Duration::from_secs(3));
    let state = session
        .as_deref()
        .and_then(|id| resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), id))
        .map(|meta| meta.state);
    fixture.stop_daemon();

    assert!(live_without_a_window, "the control failed: the session did not stay live when its window closed");
    assert!(heard, "the control failed: the canary's report did not wake the session");
    assert_ne!(
        state,
        Some(resolute::session::state::State::Detached),
        "a live session woken by its canary was detached after the canary's turn, which cancels the commands it had moved to the background"
    );
}
