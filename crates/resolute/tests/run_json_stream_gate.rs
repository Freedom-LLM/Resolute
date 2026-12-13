mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

fn config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-runjson-0001\"\n",
        provider.base_url()
    )
}

fn run_json(tag: &str) -> (Fixture, Vec<Value>, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![Reply::text("A quiet answer.")]);
    fixture.write_config(&config(&provider));
    let run = fixture.cli(&["run", "--json", "--no-setup", "say hello"]);
    assert!(run.ok, "`run --json` failed: {}{}", run.stdout, run.stderr);
    let events = run
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap_or_else(|err| {
                panic!("`run --json` put a non-JSON line on stdout: {line}\n({err})")
            })
        })
        .collect();
    (fixture, events, run.stdout)
}

fn logged(fixture: &Fixture) -> Vec<Value> {
    let sessions = fixture.home().join("sessions");
    let dir = std::fs::read_dir(&sessions)
        .unwrap_or_else(|err| panic!("no sessions directory at {}: {err}", sessions.display()))
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.join("events.jsonl").is_file())
        .expect("the session wrote no event log");
    std::fs::read_to_string(dir.join("events.jsonl"))
        .expect("read the event log")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).expect("the log holds JSON"))
        .collect()
}

#[test]
fn every_line_on_stdout_is_an_event_and_none_of_it_is_a_picture() {
    let (_fixture, events, stdout) = run_json("run-json-stream");

    assert!(
        !events.is_empty(),
        "`run --json` produced no events at all: {stdout}"
    );
    for picture in ["BORN IN THE U.S.A", "____________"] {
        assert!(
            !stdout.contains(picture),
            "`run --json` drew the interactive banner: {stdout}"
        );
    }
    for event in &events {
        assert!(
            event.get("seq").is_some() && event.get("type").is_some(),
            "a line on the stream is JSON but not an event: {event}"
        );
    }
}

#[test]
fn the_stream_is_the_log_from_its_first_event() {
    let (fixture, events, _stdout) = run_json("run-json-is-the-log");
    let log = logged(&fixture);

    let streamed: Vec<u64> = events
        .iter()
        .filter_map(|e| e.get("seq").and_then(Value::as_u64))
        .collect();
    let written: Vec<u64> = log
        .iter()
        .filter_map(|e| e.get("seq").and_then(Value::as_u64))
        .collect();

    assert_eq!(
        streamed, written,
        "the stream and the log disagree. streamed {streamed:?}, logged {written:?}"
    );
    assert_eq!(
        streamed.first(),
        Some(&0),
        "the stream starts partway through: {streamed:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.get("type").and_then(Value::as_str) == Some("session_start")),
        "the stream never carried `session_start`, which is where the session \
         id, the model and the project path live"
    );
}

#[test]
fn the_turn_still_happens_and_is_in_the_stream() {
    let (_fixture, events, stdout) = run_json("run-json-control");

    let types: Vec<&str> = events
        .iter()
        .filter_map(|e| e.get("type").and_then(Value::as_str))
        .collect();
    for required in ["session_start", "user_msg", "model_turn"] {
        assert!(
            types.contains(&required),
            "no `{required}` on the stream, so the turn did not happen: {types:?}"
        );
    }
    assert!(
        stdout.contains("A quiet answer."),
        "the model's answer never reached the stream: {stdout}"
    );
}

#[test]
fn the_stream_carries_the_same_redaction_the_log_does() {
    const SECRET: &str = "hunter2xyzzy";
    const CONTROL: &str = "truffle3plugh";

    let fixture = Fixture::new("run-json-redaction");
    std::fs::write(
        fixture.project().join("notes.txt"),
        format!("key={SECRET}\nother={CONTROL}\n"),
    )
    .expect("the notes file");

    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"cat notes.txt\"}"),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"{SECRET}\"\n",
        provider.base_url()
    ));

    let run = fixture.cli_stdin(&["run", "--json", "--no-setup", "read the notes"], "y\n");
    assert!(
        run.stdout.contains(CONTROL),
        "the tool result never reached the stream, so nothing was tested: {}",
        run.stdout
    );
    assert!(
        !run.stdout.contains(SECRET),
        "the configured secret went to stdout on the `--json` stream: {}",
        run.stdout
    );
}

#[test]
fn without_the_flag_the_session_still_draws_its_interface() {
    let fixture = Fixture::new("run-json-still-draws");
    let provider = FakeProvider::start(vec![Reply::text("A quiet answer.")]);
    fixture.write_config(&config(&provider));

    let run = fixture.cli(&["run", "--no-setup", "say hello"]);
    let screen = format!("{}{}", run.stdout, run.stderr);
    assert!(
        screen.contains("RESOLUTE"),
        "the ordinary session stopped drawing its header: {screen}"
    );
    assert!(
        !run.stdout.starts_with('{'),
        "the ordinary session emitted the event stream: {}",
        run.stdout
    );
}
