mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn layer_of_prompt(events: &[serde_json::Value]) -> Option<String> {
    events_of(events, "perm_request")
        .iter()
        .find(|e| e["payload"]["tool"] == "Bash")
        .and_then(|e| {
            e["payload"]["classifier_layer"]
                .as_str()
                .map(str::to_string)
        })
}

fn layer_for(tag: &str, command: &str, model_answer: &str) -> Option<String> {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"{command}\",\"timeout\":5}}"),
        ),
        Reply::text(model_answer),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&model_config(&provider));
    let run = fixture.cli_stdin(&["run", "do the thing"], "n\n");
    assert!(run.ok, "the session did not run: {}", run.all());
    layer_of_prompt(&fixture.events())
}

#[test]
fn gate_the_layer_field_names_the_layer_that_actually_decided() {
    let by_model = layer_for("layerfieldmodel", "zqflurb --status", "write")
        .expect("an unfamiliar binary the model called a write must prompt");

    let by_default = layer_for(
        "layerfielddefault",
        "zqflurb --status",
        "I cannot answer that",
    )
    .expect("an unclassified command must prompt");

    assert_ne!(
        by_model, by_default,
        "the same command decided by two different layers was logged as the same \
         layer, so the field is a constant: {by_model}"
    );
    assert_eq!(
        by_model, "model",
        "a command the model classified was logged as `{by_model}`"
    );
    assert_eq!(
        by_default, "default_write",
        "a command no layer classified was logged as `{by_default}`"
    );
}

#[test]
fn control_a_native_tool_call_is_still_layer_zero() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"notes.txt\",\"content\":\"x\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("layerfieldnative");
    fixture.write_config(&model_config(&provider));
    let run = fixture.cli_stdin(&["run", "write the file"], "n\n");
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let layer = events_of(&events, "perm_request")
        .iter()
        .find(|e| e["payload"]["tool"] == "Write")
        .and_then(|e| {
            e["payload"]["classifier_layer"]
                .as_str()
                .map(str::to_string)
        })
        .unwrap_or_else(|| panic!("no Write perm_request at all: {events:#?}"));
    assert_eq!(
        layer, "tool_declaration",
        "a native tool declares its class at the tool level, which the field \
         spells `tool_declaration`; this said `{layer}`"
    );
}

const DECLARED_CLASSIFIER_LAYERS: &[&str] = &[
    "allowlist_miss",
    "catastrophic",
    "structural_write",
    "structural_read_miss",
    "model",
    "default_write",
    "tool_declaration",
    "confinement_kill",
];

#[test]
fn gate_every_classifier_layer_value_is_one_the_schema_declares() {
    let observed = [
        (
            "layer 5, model",
            layer_for("layerfieldtokmodel", "zqflurb --status", "write"),
        ),
        (
            "layer 6, default write",
            layer_for(
                "layerfieldtokdefault",
                "zqflurb --status",
                "I cannot answer that",
            ),
        ),
    ];

    for (which, value) in observed {
        let value = value.unwrap_or_else(|| panic!("{which}: no Bash perm_request to read"));
        assert!(
            DECLARED_CLASSIFIER_LAYERS.contains(&value.as_str()),
            "{which}: classifier_layer is declared as one of {DECLARED_CLASSIFIER_LAYERS:?} \
             and the product wrote `{value}`"
        );
    }
}
