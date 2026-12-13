mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn session_with(tag: &str, command: &str, args: &[&str]) -> (Fixture, std::time::Duration, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":\"{command}\"}}")),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[bash_allowlist]\ncommands = [\"+sleep\"]\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let started = std::time::Instant::now();
    let mut argv = vec!["run", "--no-setup"];
    argv.extend_from_slice(args);
    argv.push("Run the command.");
    let run = fixture.cli(&argv);
    (fixture, started.elapsed(), run.all())
}

fn bash_result(fixture: &Fixture) -> serde_json::Value {
    let events = fixture.events();
    events_of(&events, "tool_result")
        .into_iter()
        .find(|event| event["payload"]["tool"] == "Bash")
        .cloned()
        .expect("the Bash call recorded no result")
}

#[test]
fn a_tool_running_when_the_turn_time_runs_out_is_stopped_near_the_limit() {
    let (fixture, took, said) = session_with("turn-time-tool", "sleep 20", &["--timeout", "2"]);
    let result = bash_result(&fixture);
    assert!(
        took < std::time::Duration::from_secs(12),
        "a turn given 2 seconds let one tool run for {took:?}:\n{said}"
    );
    assert_eq!(result["payload"]["success"], false, "{result}");
    assert_eq!(result["payload"]["result"]["exit_code"], 124, "the command was not stopped for time: {result}");
}

#[test]
fn control_a_short_tool_with_no_turn_limit_finishes() {
    let (fixture, _took, said) = session_with("turn-time-control", "sleep 1", &[]);
    let result = bash_result(&fixture);
    assert_eq!(result["payload"]["success"], true, "the control failed: a one-second command did not finish:\n{result}\n{said}");
}

fn scan_with_an_analyzer_that_takes(tag: &str, seconds: u32, args: &[&str], scans: usize) -> (Fixture, std::time::Duration, String) {
    let call = serde_json::json!({ "path": ".", "analyzers": ["ruff"] }).to_string();
    let calls: Vec<(&str, String)> = (0..scans).map(|_| ("Scan", call.clone())).collect();
    let provider = FakeProvider::start(vec![Reply::tools(&calls), Reply::text("Done.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[[grants]]\ntool = \"Scan\"\nscope = \"execute:./**\"\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    std::fs::write(fixture.project().join("thing.py"), "x = 1\n").unwrap();
    let bin = fixture.project().join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    let analyzer = bin.join("ruff");
    std::fs::write(&analyzer, format!("#!/bin/sh\nsleep {seconds}\necho '[]'\n")).unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&analyzer, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let started = std::time::Instant::now();
    let mut argv = vec!["run", "--no-setup"];
    argv.extend_from_slice(args);
    argv.push("Scan the project.");
    let run = fixture.cli_stdin_with_path(&argv, "", &bin);
    (fixture, started.elapsed(), run.all())
}

fn scan_results(fixture: &Fixture) -> Vec<serde_json::Value> {
    let events = fixture.events();
    events_of(&events, "tool_result")
        .into_iter()
        .filter(|event| event["payload"]["tool"] == "Scan")
        .cloned()
        .collect()
}

fn stopped_for_the_turn(result: &serde_json::Value) -> bool {
    result["payload"]["result"]["summary"]["unavailable"]
        .as_array()
        .is_some_and(|list| {
            list.iter()
                .filter_map(|entry| entry["reason"].as_str())
                .any(|reason| reason.contains("the time the turn had left"))
        })
}

fn refused_for_the_turn(result: &serde_json::Value) -> bool {
    result["payload"]["success"] == false
        && result["payload"]["error"].as_str().is_some_and(|said| said.contains("ran out before this call started"))
}

#[test]
fn a_tool_other_than_bash_is_stopped_when_the_turn_time_runs_out() {
    let (fixture, took, said) = scan_with_an_analyzer_that_takes("turn-time-scan", 30, &["--timeout", "2"], 1);
    let results = scan_results(&fixture);
    assert!(
        took < std::time::Duration::from_secs(12),
        "a turn given 2 seconds let a Scan analyzer run for {took:?}:\n{said}"
    );
    assert_eq!(results.len(), 1, "{results:#?}");
    assert!(
        stopped_for_the_turn(&results[0]),
        "the Scan was not stopped for the turn's time, or did not say so: {results:#?}"
    );
}

#[test]
fn sequential_analyzers_share_the_remaining_turn_time() {
    let (fixture, took, said) = scan_with_an_analyzer_that_takes("turn-time-scan-pair", 30, &["--timeout", "2"], 2);
    let results = scan_results(&fixture);
    assert!(
        took < std::time::Duration::from_secs(12),
        "a turn given 2 seconds let two sequential Scans run for {took:?}:\n{said}"
    );
    assert_eq!(results.len(), 2, "both analyzer attempts must answer: {results:#?}\n{said}");
    assert!(results[1]["payload"]["duration_ms"].as_u64().unwrap() < 500, "a sequential analyzer received a fresh turn budget: {results:#?}");
    assert!(
        results.iter().all(|result| stopped_for_the_turn(result) || refused_for_the_turn(result)),
        "a sequential Scan was not stopped for the turn's time: {results:#?}"
    );
}

#[test]
fn control_a_short_analyzer_with_no_turn_limit_finishes() {
    let (fixture, _took, said) = scan_with_an_analyzer_that_takes("turn-time-scan-control", 1, &[], 1);
    let results = scan_results(&fixture);
    assert_eq!(results.len(), 1, "{results:#?}\n{said}");
    let result = &results[0];
    let ran = result["payload"]["result"]["summary"]["ran"]
        .as_array()
        .is_some_and(|list| list.iter().any(|analyzer| analyzer == "ruff"));
    assert!(ran, "the control failed: a one-second analyzer did not finish:\n{result}\n{said}");
}
