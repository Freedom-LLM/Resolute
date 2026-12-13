mod common;

use common::{FakeProvider, Fixture, Reply};

const LOOKALIKE: &str = "sk-live-9c4e17b0a2d85f31";

fn log_after(tag: &str, allowed: bool) -> String {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":\"echo {LOOKALIKE}\"}}")),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    let allow = if allowed {
        format!("\n[redaction]\nallow = [\"{LOOKALIKE}\"]\n")
    } else {
        String::new()
    };
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n{allow}",
        provider.base_url(),
    ));

    fixture.cli(&["run", "echo the part number"]);
    serde_json::to_string(&fixture.events()).unwrap()
}

#[test]
fn gate_an_allowlisted_value_survives_the_pattern_layer() {
    let without = log_after("redactallowctl", false);
    assert!(
        !without.contains(LOOKALIKE),
        "the pattern layer did not claim a secret-shaped token at all, so the \
         gate below would prove nothing"
    );

    let with = log_after("redactallowon", true);
    assert!(
        with.contains(LOOKALIKE),
        "`[redaction] allow` did not release the value the operator \
         allowed"
    );
}
