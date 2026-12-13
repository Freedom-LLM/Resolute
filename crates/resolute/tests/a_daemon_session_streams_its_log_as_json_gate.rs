mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_json_run_in_the_daemon_streams_the_whole_log_from_its_first_event() {
    let provider = FakeProvider::start(vec![Reply::text("Streamed."), Reply::text("Streamed.")]);
    let fixture = Fixture::new("daemon-json");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli_stdin(&["run", "--json", "look"], "");
    let _ = fixture.cli(&["daemon", "stop"]);

    let lines: Vec<&str> = run.stdout.lines().filter(|line| !line.trim().is_empty()).collect();
    assert!(!lines.is_empty(), "nothing was streamed:\n{}", run.all());
    let events: Vec<serde_json::Value> = lines
        .iter()
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|err| panic!("stdout carries a line that is not an event ({err}): {line}\n{}", run.all()))
        })
        .collect();
    assert_eq!(events[0]["type"], "session_start", "the stream does not start at the first event: {}", lines[0]);
    assert_eq!(events[0]["seq"], 0, "{}", lines[0]);
    let seqs: Vec<u64> = events.iter().filter_map(|event| event["seq"].as_u64()).collect();
    assert!(
        seqs.windows(2).all(|pair| pair[1] > pair[0]),
        "the stream repeats or reorders events: {seqs:?}"
    );
    assert!(
        events.iter().any(|event| event["type"] == "model_turn"),
        "the stream never carried the model's turn:\n{}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("RESOLUTE") && !run.stdout.contains('\u{1b}'),
        "the stream carries the drawn interface as well as the log:\n{}",
        run.stdout
    );
}
