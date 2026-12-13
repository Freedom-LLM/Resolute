mod common;

use common::Fixture;

#[test]
fn a_run_with_no_model_configured_does_not_print_that_the_turn_completed() {
    let fixture = Fixture::new("turnneverran");
    fixture.write_config("[model]\nid = \"\"\n");

    let run = fixture.cli(&["run", "--no-setup", "do the thing"]);
    let screen = run.all();

    assert!(
        !run.ok,
        "the control failed: a run with no model configured succeeded, so the \
         screen below is not the one this gate is about:\n{screen}"
    );
    assert!(
        screen.contains("no model backend is configured")
            || screen.contains("No model backend is configured"),
        "the refusal this gate is named for was not the one that happened:\n{screen}"
    );
    assert!(
        !screen.contains(resolute::cli::ui::header::TURN_COMPLETE),
        "a turn that never reached a provider printed that it completed. The exit \
         code says otherwise, and an operator reading the screen has no reason to \
         look at the exit code:\n{screen}"
    );
    let events = fixture.events();
    assert!(
        events.iter().any(|event| event["type"] == "session_start"),
        "the control failed: the session's log was not read: {events:?}"
    );
    assert!(
        events.iter().any(|event| event["type"] == "error"
            && event["payload"]["message"].as_str().is_some_and(|said| said.contains("No model backend is configured"))),
        "the session's log does not say why the turn never ran, so `resolute log` shows the state change and nothing else: {events:?}"
    );
}

#[test]
fn control_a_turn_that_did_run_still_says_it_completed() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("Done.")]);
    let fixture = Fixture::new("turndidrun");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "--no-setup", "do the thing"]);
    let screen = run.all();

    assert!(run.ok, "a run against a provider that answered failed:\n{screen}");
    assert!(
        screen.contains(resolute::cli::ui::header::TURN_COMPLETE),
        "the separator is gone from a turn that DID run, so the assertion beside \
         this one would pass whatever the product did:\n{screen}"
    );
}

#[test]
fn a_turn_the_provider_never_answered_does_not_print_that_it_completed() {
    let fixture = Fixture::new("turnunanswered");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
         api_key = \"test-key\"\n",
    );

    let run = fixture.cli(&["run", "--no-setup", "do the thing"]);
    let screen = run.all();

    assert!(!run.ok, "the control failed: a run against a closed port succeeded:\n{screen}");
    assert!(
        !screen.contains(resolute::cli::ui::header::TURN_COMPLETE),
        "a turn whose request was refused at the provider printed that it completed:\n{screen}"
    );
    assert!(
        screen.contains(resolute::cli::ui::header::TURN_DID_NOT_FINISH),
        "the turn's end is no longer drawn at all:\n{screen}"
    );
}
