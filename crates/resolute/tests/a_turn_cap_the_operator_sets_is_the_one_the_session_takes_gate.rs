mod common;

use common::{FakeProvider, Fixture, Reply};

fn four_reads() -> Vec<Reply> {
    vec![
        Reply::tool("Read", "{\"path\": \"a.txt\"}"),
        Reply::tool("Read", "{\"path\": \"a.txt\"}"),
        Reply::tool("Read", "{\"path\": \"a.txt\"}"),
        Reply::tool("Read", "{\"path\": \"a.txt\"}"),
        Reply::text("Done."),
    ]
}

fn tool_calls(fixture: &Fixture) -> usize {
    fixture
        .events()
        .iter()
        .filter(|event| event["type"] == "tool_call")
        .count()
}

fn a_session(tag: &str, extra_config: &str, args: &[&str]) -> (Fixture, usize) {
    let provider = FakeProvider::start(four_reads());
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "{extra_config}[model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-turns-0001\"\n",
        provider.base_url(),
    ));
    std::fs::write(fixture.project().join("a.txt"), b"a line\n").expect("a file to read");
    let mut all = vec!["run"];
    all.extend_from_slice(args);
    all.push("go");
    let run = fixture.cli(&all);
    let count = tool_calls(&fixture);
    assert!(
        run.code.is_some(),
        "the session ended on a signal:\n{}",
        run.all()
    );
    (fixture, count)
}

#[test]
fn control_a_session_with_no_cap_runs_every_turn_the_model_asks_for() {
    let (_fixture, calls) = a_session("turnsnone", "", &[]);
    assert_eq!(
        calls, 4,
        "a session that caps nothing stopped short, so the two caps below would pass \
         for the wrong reason"
    );
}

#[test]
fn the_cap_written_in_the_configuration_is_the_cap_the_session_takes() {
    let (_fixture, calls) = a_session("turnsconfig", "max_turns = 2\n\n", &[]);
    assert_eq!(
        calls, 2,
        "a session ran past the number of turns written in the configuration"
    );
}

#[test]
fn the_cap_typed_on_the_command_line_is_the_cap_the_session_takes() {
    let (_fixture, calls) = a_session("turnsflag", "", &["--max-turns", "1"]);
    assert_eq!(
        calls, 1,
        "a session ran past the number of turns typed on the command line"
    );
}

#[test]
fn the_cap_typed_on_the_command_line_beats_the_one_in_the_configuration() {
    let (_fixture, calls) = a_session("turnsboth", "max_turns = 3\n\n", &["--max-turns", "1"]);
    assert_eq!(
        calls, 1,
        "the number typed on the command line lost to the one in the configuration"
    );
}

#[test]
fn a_cap_of_zero_is_a_session_that_runs_as_long_as_it_needs_to() {
    let (_fixture, calls) = a_session("turnszero", "max_turns = 0\n\n", &[]);
    assert_eq!(
        calls, 4,
        "a cap of zero, which the schema declares as unlimited, stopped the session"
    );

    let (_fixture, calls) = a_session("turnszeroflag", "max_turns = 1\n\n", &["--max-turns", "0"]);
    assert_eq!(
        calls, 4,
        "a zero typed on the command line capped the session instead of uncapping it"
    );
}
