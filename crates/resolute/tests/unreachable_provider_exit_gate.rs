mod common;

use common::{FakeProvider, Reply, events_of};

const NOTHING_LISTENS: &str = "http://127.0.0.1:0/v1";

fn a_run(fixture: &common::Fixture, json: bool) -> common::Run {
    let mut args = vec![
        "run",
        "--no-setup",
        "--max-turns",
        "1",
        "--timeout",
        "15",
        "Answer this probe.",
    ];
    if json {
        args.insert(0, "--json");
    }
    let run = fixture.cli(&args);
    println!("$ resolute {}\n{}\nexit: {}", args.join(" "), run.all(), run.code());
    run
}

fn one_line(said: &str) -> String {
    said.replace('|', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn refused_connection(json: bool) {
    let fixture = common::Fixture::new("unreachable-provider");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{NOTHING_LISTENS}\"\n"
    ));
    let run = a_run(&fixture, json);
    assert!(
        one_line(&run.all()).contains("refused the connection on the first attempt"),
        "the request did not reach the connection-refusal branch: {}",
        run.all()
    );
    assert_ne!(
        run.code(),
        0,
        "a provider that never answered must not produce a successful exit"
    );
}

#[test]
fn an_unreachable_provider_exits_unsuccessfully_in_text_mode() {
    refused_connection(false);
}

#[test]
fn an_unreachable_provider_exits_unsuccessfully_in_json_mode() {
    refused_connection(true);
}

#[test]
fn a_turn_that_ends_without_an_answer_is_in_the_event_log_as_well_as_the_exit_status() {
    let fixture = common::Fixture::new("unreachable-provider-event");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{NOTHING_LISTENS}\"\n"
    ));
    let run = a_run(&fixture, false);
    assert_ne!(run.code(), 0, "{}", run.all());

    let events = fixture.events();
    let errors = events_of(&events, "error");
    assert_eq!(
        errors.len(),
        1,
        "a turn that failed left nothing in the event log, so a reader of the log \
         cannot tell why the run exited as it did: {events:#?}"
    );
    assert_eq!(
        errors[0]["payload"]["source"].as_str(),
        Some("model"),
        "{:#?}",
        errors[0]
    );
    assert!(
        errors[0]["payload"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("refused the connection"),
        "the recorded error does not say what happened: {:#?}",
        errors[0]
    );
}

#[test]
fn a_reply_with_no_text_in_it_ends_the_run_unsuccessfully() {
    let provider = FakeProvider::start(vec![Reply::text("")]);
    let fixture = common::Fixture::new("emptyreply");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));
    let run = a_run(&fixture, false);
    assert!(
        run.all().contains("returned no text"),
        "the turn did not reach the empty-reply branch: {}",
        run.all()
    );
    assert_ne!(
        run.code(),
        0,
        "a reply carrying no text produced a successful exit"
    );
}
