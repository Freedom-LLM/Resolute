mod common;

use common::{FakeProvider, Fixture, Reply};

fn token() -> String {
    format!("{}-{}", "glpat", "abcdef1234567890ABCD")
}

#[test]
fn a_gitlab_credential_shape_is_redacted_without_being_configured() {
    let token = token();
    let (clean, report) = resolute::sandbox::redaction::Redactor::new().redact(&format!("answer {token} end"));
    assert_eq!(clean, "answer [REDACTED:gitlab_token] end");
    assert_eq!(report.count, 1);
    let short = format!("{}-{}", "glpat", "short");
    assert_eq!(resolute::sandbox::redaction::Redactor::new().redact(&short).0, short);
}

#[test]
fn a_gitlab_credential_is_removed_from_the_screen_and_durable_record() {
    let token = token();
    let provider = FakeProvider::start(vec![Reply::text(&format!("answer {token} end"))]);
    let fixture = Fixture::new("gitlab-shape");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "probe"]);
    assert!(run.ok, "{}", run.all());
    for output in [run.all(), serde_json::to_string(&fixture.events()).unwrap()] {
        assert!(!output.contains(&token), "the credential shape reached an output: {output}");
        assert!(output.contains("[REDACTED:gitlab_token]"), "the token was not replaced by its marker: {output}");
    }
}
