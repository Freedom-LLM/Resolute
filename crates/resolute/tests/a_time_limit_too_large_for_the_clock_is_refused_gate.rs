mod common;

use common::{FakeProvider, Fixture, Reply};

fn configured(tag: &str, provider: &FakeProvider) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    fixture
}

#[test]
fn gate_a_turn_time_limit_past_what_the_clock_can_hold_is_refused_by_name() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = configured("timeout-too-large", &provider);
    let run = fixture.cli_stdin(
        &["run", "--timeout", "18446744073709551615", "say hello"],
        "/end\n",
    );
    let said = run.all();
    println!("{said}");

    assert!(!said.contains("panicked"), "a time limit the operator typed crashed the run: {said}");
    assert!(!run.ok, "a time limit that cannot be kept was accepted: {said}");
    assert!(said.contains("--timeout"), "the refusal does not name the flag: {said}");
    assert!(said.contains("4294967295"), "the refusal does not say what the limit is: {said}");
    assert!(provider.requests().is_empty(), "the model was asked anything at all: {said}");
}

#[test]
fn control_the_largest_time_limit_allowed_runs_its_turn() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = configured("timeout-at-limit", &provider);
    let run = fixture.cli_stdin(&["run", "--timeout", "4294967295", "say hello"], "/end\n");
    let said = run.all();
    println!("{said}");

    assert!(!said.contains("panicked"), "{said}");
    assert!(said.contains("Hello."), "the turn did not run: {said}");
    assert_eq!(provider.requests().len(), 1, "{said}");
}
