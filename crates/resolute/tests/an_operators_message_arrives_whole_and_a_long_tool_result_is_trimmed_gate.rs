mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const TAIL: &str = "THE LAST WORDS OF IT";

const MIDDLE: &str = "THE WORDS IN THE MIDDLE OF IT";

fn config(provider: &FakeProvider, extra: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-trim-0001\"\n{extra}",
        provider.base_url()
    )
}

fn long_text(chars: usize) -> String {
    let line = "a line of ordinary words that fills the file up\n";
    let half = line.repeat(chars / line.len() / 2);
    format!("{half}{MIDDLE}\n{half}{TAIL}")
}

fn a_long_read(tag: &str, extra: &str) -> (Vec<serde_json::Value>, String, Fixture) {
    let fixture = Fixture::new(tag);
    std::fs::write(fixture.project().join("long.txt"), long_text(13_000)).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"long.txt\"}"),
        Reply::text("Read."),
    ]);
    fixture.write_config(&config(&provider, extra));
    let run = fixture.cli_stdin(&["run", "read long.txt"], "");
    let later = provider
        .requests()
        .iter()
        .skip(1)
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    (fixture.events(), format!("{later}\n--- screen\n{}", run.all()), fixture)
}

fn stubbed(events: &[serde_json::Value]) -> bool {
    events_of(events, "tool_result")
        .iter()
        .any(|event| event["payload"]["stubbed_at_ingestion"] == true)
}

#[test]
fn a_pasted_message_of_twenty_thousand_characters_reaches_the_model_whole() {
    let fixture = Fixture::new("trim-message");
    let provider = FakeProvider::start(vec![Reply::text("Got it.")]);
    fixture.write_config(&config(&provider, ""));
    let message = long_text(20_000);
    let run = fixture.cli_stdin(&["run", &message], "");
    let first = provider
        .requests()
        .first()
        .map(serde_json::Value::to_string)
        .unwrap_or_default();
    assert!(
        first.contains(TAIL) && first.contains(MIDDLE),
        "the operator's long message did not reach the model whole:\n{}",
        run.all()
    );
    assert!(
        events_of(&fixture.events(), "user_msg")
            .iter()
            .all(|event| event["payload"]["stubbed_at_ingestion"].is_null()),
        "the operator's message was marked to be stubbed"
    );
}

#[test]
fn a_tool_result_of_thirteen_thousand_characters_is_trimmed_by_default() {
    let (events, later, _held) = a_long_read("trim-default", "");
    assert!(stubbed(&events), "a 13,000-character result was kept whole:\n{later}");
    assert!(!later.contains(MIDDLE), "the whole result reached the model:\n{later}");
}

#[test]
fn the_setting_moves_the_line() {
    let (events, later, _held) = a_long_read(
        "trim-setting",
        "\n[context_management]\ntool_output_trim_chars = 20000\n",
    );
    assert!(!stubbed(&events), "a result under the operator's line was stubbed");
    assert!(later.contains(MIDDLE), "a result under the operator's line did not reach the model whole:\n{later}");
}
