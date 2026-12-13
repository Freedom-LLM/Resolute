mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_finished_session(tag: &str, retention: &str) -> (Fixture, std::path::PathBuf) {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "{retention}[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let ran = fixture.cli_stdin(&["run", "say hello"], "/end\n");
    let id = fixture.events()[0]["session"].as_str().unwrap_or_default().to_string();
    let dir = fixture.home().join("sessions").join(&id);
    assert!(dir.is_dir(), "the fixture has no finished session: {}", ran.all());
    (fixture, dir)
}

#[test]
fn gate_sessions_kept_for_longer_than_the_clock_can_count_are_not_cleaned() {
    let (fixture, session) =
        a_finished_session("sessions-kept-for-ever", "session_retention_days = 144115188075855872\n");
    let cleaned = fixture.cli_stdin(&["sessions", "clean"], "y\n");
    let said = cleaned.all();
    println!("{said}");

    assert!(!said.contains("panicked"), "the clean command crashed: {said}");
    assert!(cleaned.ok, "{said}");
    assert!(
        session.is_dir(),
        "a session the operator asked to keep for ever was deleted: {said}"
    );
}

#[test]
fn gate_an_older_than_longer_than_the_clock_can_count_cleans_nothing() {
    let (fixture, session) = a_finished_session("sessions-older-than-for-ever", "");
    let cleaned = fixture.cli_stdin(&["sessions", "clean", "--older-than", "144115188075855872d"], "y\n");
    let said = cleaned.all();
    println!("{said}");

    assert!(!said.contains("panicked"), "the clean command crashed: {said}");
    assert!(session.is_dir(), "a session younger than the age asked for was deleted: {said}");
}

#[test]
fn control_a_finished_session_past_the_age_asked_for_is_cleaned() {
    let (fixture, session) = a_finished_session("sessions-cleaned", "");
    let cleaned = fixture.cli_stdin(&["sessions", "clean", "--older-than", "0s"], "y\n");
    let said = cleaned.all();
    println!("{said}");

    assert!(cleaned.ok, "{said}");
    assert!(!session.exists(), "the clean did not remove a session it was asked to, so the gates beside this measure nothing: {said}");
}
