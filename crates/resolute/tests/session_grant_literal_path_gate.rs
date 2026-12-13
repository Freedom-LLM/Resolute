mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn no_remembered_grant(fixture: &Fixture, events: &[serde_json::Value], screen: &str) {
    assert!(screen.contains("session scope would treat as wildcards"), "the refusal lacks its reason: {screen}");
    let grants = events_of(events, "perm_grant");
    assert!(!grants.iter().any(|event| matches!(event["payload"]["decision"].as_str(), Some("granted_session" | "granted_session_held"))), "a wildcard-looking path was remembered: {grants:?}");
    let session = events.first().unwrap()["session"].as_str().unwrap();
    let listed = resolute::cli::grants_cmd::session_grants(&resolute::storage::Layout::at(fixture.home()), session).unwrap();
    assert!(listed["grants"].as_array().unwrap().is_empty(), "a scope is held after one-call approvals: {listed}");
}

#[test]
fn a_literal_star_directory_cannot_grant_another_directory() {
    let fixture = Fixture::new("literal-write");
    std::fs::create_dir_all(fixture.project().join("a*")).unwrap();
    std::fs::create_dir_all(fixture.project().join("another")).unwrap();
    let args = |path: &str| serde_json::json!({"path": path, "content": "literal write"}).to_string();
    let provider = FakeProvider::start(vec![Reply::tool("Write", &args("./a*/first.txt")), Reply::tool("Write", &args("./another/second.txt")), Reply::text("done")]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-fixture-key\"\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write the files"], "y\nn\n");
    let events = fixture.events();
    assert!(fixture.project().join("a*/first.txt").is_file(), "the one-call approval did not write the literal path: {}", run.all());
    assert!(!fixture.project().join("another/second.txt").exists(), "the literal star granted another directory: {}", run.all());
    no_remembered_grant(&fixture, &events, &run.all());
}

#[test]
fn literal_question_mark_reads_are_not_batched_into_a_wildcard_grant() {
    let fixture = Fixture::new("literal-batch");
    let outside = fixture.project().parent().unwrap().join("out?");
    let other = fixture.project().parent().unwrap().join("outx");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let files = [outside.join("first"), outside.join("second"), outside.join("third")];
    for file in &files { std::fs::write(file, "literal read").unwrap(); }
    let other = other.join("fourth");
    std::fs::write(&other, "never approved").unwrap();
    let arg = |path: &std::path::Path| serde_json::json!({"path": path}).to_string();
    let provider = FakeProvider::start(vec![Reply::tools(&[("Read", arg(&files[0])), ("Read", arg(&files[1])), ("Read", arg(&files[2]))]), Reply::tool("Read", &arg(&other)), Reply::text("done")]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-fixture-key\"\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "--no-setup", "read the files"], "y\ny\ny\nn\n");
    let events = fixture.events();
    assert!(!run.all().contains("reads batched"), "literal question mark was made a batch scope: {}", run.all());
    let results = events_of(&events, "tool_result");
    assert!(results.iter().any(|event| event["payload"]["result"].to_string().contains("literal read")), "no actual read was approved: {events:?}");
    assert!(!results.iter().any(|event| event["payload"]["result"].to_string().contains("never approved")), "literal question mark granted a different directory: {events:?}");
    no_remembered_grant(&fixture, &events, &run.all());
}

#[test]
fn requesting_a_session_grant_for_a_literal_path_is_refused() {
    let fixture = Fixture::new("literal-session-refusal");
    std::fs::create_dir_all(fixture.project().join("a*")).unwrap();
    let provider = FakeProvider::start(vec![Reply::tool("Write", &serde_json::json!({"path": "./a*/first.txt", "content": "must be refused"}).to_string()), Reply::text("done")]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-fixture-key\"\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write the file"], "s\n");
    assert!(!fixture.project().join("a*/first.txt").exists(), "requesting a session grant wrote the file: {}", run.all());
    assert!(run.all().contains("no scope to keep"), "the session answer was not refused: {}", run.all());
    no_remembered_grant(&fixture, &fixture.events(), &run.all());
}
