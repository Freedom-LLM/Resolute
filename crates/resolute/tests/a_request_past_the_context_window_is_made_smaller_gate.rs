mod common;

use common::{FakeProvider, Fixture, Reply};

const OVERFLOW: &str = r#"{"error":{"message":"This model's maximum context length is 8192 tokens. However, your messages resulted in 9120 tokens.","type":"invalid_request_error","code":"context_length_exceeded"}}"#;

#[test]
fn a_request_past_the_providers_context_window_is_made_smaller_and_sent_again() {
    let provider = FakeProvider::start(vec![
        Reply::failure(400, OVERFLOW),
        Reply::text("Answered after all."),
        Reply::text("Answered after all."),
    ]);
    let fixture = Fixture::new("context-overflow");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "--no-setup", "summarize the project"]);
    let said = run.all();
    assert!(
        said.contains("Answered after all."),
        "a request past the provider's context window ended the session instead of being made smaller and sent again:\n{said}"
    );
    assert!(said.contains("context window"), "the operator was not told the context window was the cause:\n{said}");
    assert!(provider.requests().len() >= 2, "the request was never sent again:\n{said}");
}

#[test]
fn the_control_an_ordinary_bad_request_still_ends_the_turn() {
    let provider = FakeProvider::start(vec![
        Reply::failure(400, r#"{"error":{"message":"unknown parameter: frobnicate"}}"#),
        Reply::text("Should not be reached."),
    ]);
    let fixture = Fixture::new("context-control");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let said = fixture.cli(&["run", "--no-setup", "summarize the project"]).all();
    assert!(!provider.requests().is_empty(), "the control failed: the request never reached the provider:\n{said}");
    assert!(!said.contains("Should not be reached."), "the control failed: an ordinary 400 was retried:\n{said}");
}
