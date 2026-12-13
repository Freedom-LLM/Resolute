mod common;

use common::{FakeProvider, Fixture, Reply};
use resolute::events::Event;

fn a_detail(event: &Event) -> String {
    let line = resolute::cli::sessions_cmd::render(event);
    line.split_whitespace()
        .skip(3)
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

fn every_required_field_filled(name: &str) -> Event {
    let schema = resolute::events::lookup(name).expect("a declared event type");
    let mut payload = serde_json::Map::new();
    for field in schema.fields {
        if field.required {
            payload.insert(field.name.into(), serde_json::json!("declared"));
        }
    }
    Event::new(1, "2026-01-01T00:00:00Z", "s_1", name, payload)
}

#[test]
fn no_declared_event_type_is_read_back_to_the_operator_as_a_blank_line() {
    let mut blank: Vec<&str> = Vec::new();
    for declared in resolute::events::EVENT_TYPES {
        if a_detail(&every_required_field_filled(declared.name)).is_empty() {
            blank.push(declared.name);
        }
    }
    assert!(
        blank.is_empty(),
        "{} of {} event types are read back as a sequence number, a timestamp and a \
         name with nothing beside them, so an operator reading their own log is told \
         that something happened and never what: {blank:?}",
        blank.len(),
        resolute::events::EVENT_TYPES.len()
    );
}

#[test]
fn what_is_read_back_is_every_required_field_the_schema_declares() {
    let grant = every_required_field_filled("perm_grant");
    let detail = a_detail(&grant);
    for declared in ["call_id", "decision", "operator", "tool"] {
        assert!(
            detail.contains(declared),
            "`perm_grant` declares `{declared}` as a required field and does not read \
             it back, so a reader of the log cannot see it: {detail}"
        );
    }
}

#[test]
fn a_permission_answered_in_a_real_session_names_who_answered_in_the_operators_own_log() {
    let fixture = Fixture::new("who-answered");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": "made.txt", "content": "hello"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "write the file"]);

    let granted = fixture
        .events()
        .into_iter()
        .find(|event| event["type"] == serde_json::json!("perm_grant"))
        .expect("a session that wrote a file records that the write was permitted");
    let event = Event::from_json(&granted.to_string()).expect("the recorded event parses");
    let detail = a_detail(&event);
    assert!(
        detail.contains("operator="),
        "the operator's own log does not say who allowed the call, so a cross-surface \
         approval reads exactly like one made at the terminal: {detail}"
    );
    assert!(
        detail.contains("tool="),
        "the log does not say which tool was allowed: {detail}"
    );
}

#[test]
fn control_an_event_whose_own_words_are_declared_is_read_back_in_those_words() {
    let mut payload = serde_json::Map::new();
    payload.insert("source".into(), serde_json::json!("model"));
    payload.insert(
        "message".into(),
        serde_json::json!("the provider refused the request"),
    );
    payload.insert("recoverable".into(), serde_json::json!(false));
    let event = Event::new(1, "2026-01-01T00:00:00Z", "s_1", "error", payload);
    assert_eq!(
        a_detail(&event),
        "the provider refused the request",
        "an event that states its own reason is read back as a list of fields rather \
         than the sentence it carries"
    );
}
