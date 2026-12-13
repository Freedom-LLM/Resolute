mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_run(tag: &str, typed: &str) -> (Fixture, String) {
    let provider = FakeProvider::start(vec![Reply::text("Hello."), Reply::text("Still here.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let said = fixture.cli_stdin(&["run", "say hello"], typed).all();
    (fixture, said)
}

fn final_state(fixture: &Fixture) -> String {
    fixture
        .events()
        .iter()
        .filter(|event| event["type"] == "session_state_change")
        .filter_map(|event| event["payload"]["to_state"].as_str().map(str::to_string))
        .next_back()
        .unwrap_or_default()
}

#[test]
fn gate_a_run_that_leaves_its_session_in_the_daemon_does_not_say_it_ended() {
    let (fixture, said) = a_run("left-not-ended", "");
    assert_eq!(final_state(&fixture), "waiting_user_input", "the fixture no longer leaves the session waiting in the daemon: {said}");
    assert!(!said.contains("Session ended."), "a session left in the daemon was called ended: {said}");
    let id = fixture.events()[0]["session"].as_str().unwrap_or_default().to_string();
    assert!(
        said.contains(&format!("resolute attach {id}")),
        "the operator is not told how to pick the session back up: {said}"
    );
    let closed = fixture.cli(&["kill", &id]);
    assert!(closed.ok, "the session left in the daemon cannot be closed: {}", closed.all());
    assert_eq!(final_state(&fixture), "killed", "{}", closed.all());
}

#[test]
fn control_a_session_ended_on_purpose_says_it_ended() {
    let (fixture, said) = a_run("ended-on-purpose", "/end\n");
    assert_eq!(final_state(&fixture), "completed", "the fixture did not end the session: {said}");
    assert!(said.contains("Session ended."), "{said}");
    assert!(!said.contains("not ended"), "{said}");
}
