mod common;

use common::{FakeProvider, Fixture, Reply};

fn config_for(base_url: &str, token: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base_url}\"\n\
         api_key = \"test-key\"\n[secrets]\nservice_token = \"{token}\"\n"
    )
}

fn a_character_every_timestamp_carries() -> String {
    let stamped = resolute::events::clock::now_iso8601();
    stamped
        .chars()
        .last()
        .expect("a timestamp is not empty")
        .to_string()
}

#[test]
fn a_secret_too_short_to_isolate_is_refused_when_a_field_redaction_skips_carries_it() {
    let token = a_character_every_timestamp_carries();
    let provider = FakeProvider::start(vec![Reply::text("the answer carries no secret")]);
    let fixture = Fixture::new("short-secret");
    fixture.write_config(&config_for(&provider.base_url(), &token));

    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "probe"]);

    assert!(
        !run.ok,
        "the configured value `{token}` is one character and every event's timestamp \
         ends with it, and redaction covers the payload and not the timestamp, so the \
         written line still carries it and the event was written anyway: {}",
        run.all()
    );
    let output = run.all();
    for named in [
        "too short to be redacted safely",
        "secrets.service_token",
        "Lengthen",
    ] {
        assert!(
            output.contains(named),
            "the refusal does not say `{named}`, so the operator is not told which \
             setting to change or how: {output}"
        );
    }
    assert!(
        output.contains(&format!(
            "at least {} characters",
            resolute::sandbox::redaction::SHORTEST_ISOLABLE_SECRET
        )),
        "the refusal does not say how long the value has to be: {output}"
    );
}

#[test]
fn a_surviving_isolable_secret_remains_a_product_failure() {
    let value = "isolable-credential-value";
    let redactor =
        resolute::sandbox::redaction::Redactor::new().with_known("secrets.service_token", value);
    assert_eq!(
        resolute::sandbox::redaction::verify_line(&redactor, value).unwrap_err(),
        resolute::sandbox::redaction::VERIFICATION_FAILURE
    );
}

#[test]
fn a_secret_long_enough_to_isolate_is_replaced_in_the_record() {
    let floor = resolute::sandbox::redaction::SHORTEST_ISOLABLE_SECRET;
    for token in ["abcdefgh", "abcdefghijklmnop"] {
        let provider =
            FakeProvider::start(vec![Reply::text(&format!("the token is {token} and no more"))]);
        let fixture = Fixture::new(&format!("secret-length-{}", token.len()));
        fixture.write_config(&config_for(&provider.base_url(), token));

        let run = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "probe"]);

        assert!(
            run.ok,
            "`{token}` is {} characters against a floor of {floor}, so it can be \
             replaced wherever it appears and the event holds: {}",
            token.chars().count(),
            run.all()
        );
        {
            let logged = serde_json::to_string(&fixture.events()).unwrap();
            assert!(
                logged.contains("[REDACTED:secrets.service_token]"),
                "the value was long enough to replace and the record does not name \
                 the setting it came from: {logged}"
            );
            assert!(
                !logged.contains(token),
                "the value reaches the durable record: {logged}"
            );
        }
    }
}
