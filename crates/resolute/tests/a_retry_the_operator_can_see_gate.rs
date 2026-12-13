mod common;

use common::{FakeProvider, Fixture, Reply};
use resolute::events::Event;

fn a_run_whose_first_attempt_failed(tag: &str) -> (Fixture, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::failure(429, "{\"error\": {\"message\": \"slow down\"}}"),
        Reply::text("the answer after the retry"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "say something"]);
    let events = fixture.events();
    (fixture, events)
}

#[test]
fn an_attempt_that_failed_and_was_tried_again_is_in_the_log() {
    let (_fixture, events) = a_run_whose_first_attempt_failed("retry-logged");
    let retried = events
        .iter()
        .find(|event| event["type"] == serde_json::json!("model_retry"))
        .unwrap_or_else(|| {
            panic!(
                "a turn whose first attempt failed and whose second succeeded records \
                 no `model_retry` for the failed attempt:\n{events:#?}"
            )
        });
    assert_eq!(retried["payload"]["attempt"], serde_json::json!(1));
    assert_eq!(retried["payload"]["http_status"], serde_json::json!(429));
    assert!(
        !retried["payload"]["why"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "the record does not say why the attempt failed: {retried:#?}"
    );
    assert!(
        retried["payload"]["waited_ms"].as_u64().is_some(),
        "the record does not say how long the product waited before asking again"
    );
}

#[test]
fn the_retry_is_read_back_to_the_operator_without_asking_for_more() {
    let (_fixture, events) = a_run_whose_first_attempt_failed("retry-read");
    let retried = events
        .iter()
        .find(|event| event["type"] == serde_json::json!("model_retry"))
        .expect("a recorded retry");
    let event = Event::from_json(&retried.to_string()).expect("the recorded event parses");
    let line = resolute::cli::sessions_cmd::render(&event);
    for named in ["attempt", "waited_ms", "model_id"] {
        assert!(
            line.contains(named),
            "the operator's own log does not read back `{named}` for a failed attempt: \
             {line}"
        );
    }
}

#[test]
fn control_a_turn_that_did_not_retry_records_no_retry() {
    let fixture = Fixture::new("retry-none");
    let provider = FakeProvider::start(vec![Reply::text("first time")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "say something"]);
    assert!(
        fixture
            .events()
            .iter()
            .any(|event| event["type"] == serde_json::json!("model_turn")),
        "the turn never answered, so the absence of a retry says nothing"
    );
    assert!(
        fixture
            .events()
            .iter()
            .all(|event| event["type"] != serde_json::json!("model_retry")),
        "a turn that answered on the first ask recorded a retry"
    );
}

#[test]
fn the_license_class_declared_for_the_configured_model_is_the_one_its_events_carry() {
    let stamped = |declared: &str| {
        let fixture = Fixture::new(&format!("license-{declared}"));
        let provider = FakeProvider::start(vec![Reply::text("done")]);
        fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"local/declared\"\nbase_url = \"{}\"\n\
             api_key = \"test-key-that-is-long\"\nlicense_class = \"{declared}\"\n",
            provider.base_url(),
        ));
        fixture.cli(&["run", "say something"]);
        fixture
            .events()
            .iter()
            .find(|event| event["type"] == serde_json::json!("model_turn"))
            .map(|event| event["license_class"].clone())
            .unwrap_or_default()
    };
    assert_eq!(stamped("own"), serde_json::json!("own"));
    assert_eq!(stamped("restricted"), serde_json::json!("restricted"));
}

#[test]
fn a_model_that_times_out_is_logged_as_a_recoverable_timeout_and_a_rate_limit_is_not() {
    let fixture = Fixture::new("retry-timeout");
    let provider = FakeProvider::start_concurrent(
        vec![
            Reply::text("too late"),
            Reply::text("too late"),
            Reply::text("too late"),
            Reply::text("too late"),
        ],
        std::time::Duration::from_millis(2500),
    );
    fixture.write_config(&format!(
        "model_timeout_sec = 1\nmodel_max_retries = 1\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "say something"]);
    let events = fixture.events();
    let timed_out: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| {
            event["type"] == serde_json::json!("error")
                && event["payload"]["context"]["timeout"] == serde_json::json!(true)
        })
        .collect();
    assert!(
        !timed_out.is_empty(),
        "a model timeout left no timeout error in the log:\n{events:#?}"
    );
    for event in &timed_out {
        assert_eq!(
            event["payload"]["source"],
            serde_json::json!("model"),
            "{event}"
        );
        assert_eq!(
            event["payload"]["recoverable"],
            serde_json::json!(true),
            "{event}"
        );
    }

    let (_control, limited) = a_run_whose_first_attempt_failed("retry-timeout-control");
    assert!(
        !limited
            .iter()
            .any(|event| event["payload"]["context"]["timeout"] == serde_json::json!(true)),
        "a rate limit was logged as a timeout"
    );
}
