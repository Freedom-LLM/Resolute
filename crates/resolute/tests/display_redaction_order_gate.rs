mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_tool_preview_redacts_the_whole_argument_before_shortening_it() {
    let secret = "QMARKER_7u8v9w0x1y2z3a4b5";
    let command = format!("echo the-secret-is {secret}");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()),
        Reply::text("finished"),
    ]);
    let fixture = Fixture::new("preview-redaction");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[secrets]\nservice_token = \"{secret}\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "probe"]);
    let shown = run.all();
    assert!(shown.contains("Bash") && shown.contains("echo the-secret-is"), "the actual tool preview was not drawn: {shown}");
    let prefix = secret.chars().take(8).collect::<String>();
    assert!(!shown.contains(&prefix), "the preview exposed the beginning of a configured secret: {shown}");
    assert!(shown.contains("[REDACTED:"), "the preview lost the redaction marker: {shown}");
    let log = serde_json::to_string(&fixture.events()).unwrap();
    assert!(!log.contains(secret), "the durable log exposed the configured secret: {log}");
}

#[test]
fn a_prompt_listing_redacts_before_clipping_its_first_line() {
    let fixture = Fixture::new("prompt-preview");
    let secret = "QMARKER_7u8v9w0x1y2z3a4b5";
    let body = format!("{} {secret}", "ordinary ".repeat(3));
    let created = fixture.cli(&["prompt", "new", "preview", "--category", "work", "--body", &body]);
    assert!(created.ok, "{}", created.all());
    fixture.write_config(&format!("[secrets]\nservice_token = \"{secret}\"\n"));
    let listed = fixture.cli(&["prompt", "list"]);
    let shown = listed.all();
    assert!(listed.ok && shown.contains("preview") && shown.contains("ordinary"), "{shown}");
    let prefix = secret.chars().take(8).collect::<String>();
    assert!(!shown.contains(&prefix), "the listing disclosed a secret prefix: {shown}");
    assert!(shown.contains("[REDACTED:"), "{shown}");
}

#[test]
fn a_search_excerpt_redacts_before_its_display_bound() {
    let fixture = Fixture::new("search-preview");
    let secret = "QMARKER_7u8v9w0x1y2z3a4b5";
    let line = format!("lead {} {secret}", "x".repeat(478));
    std::fs::write(fixture.project().join("sample.txt"), line).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Grep", &serde_json::json!({"pattern": "lead", "path": ".", "file_glob": "sample.txt"}).to_string()),
        Reply::text("finished"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[secrets]\nservice_token = \"{secret}\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "search"]);
    assert!(run.ok, "{}", run.all());
    let events = fixture.events();
    let results = common::events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "{events:?}");
    let stored = results[0].to_string();
    assert!(stored.contains("lead") && stored.contains("[REDACTED:"), "no matching excerpt was recorded: {stored}");
    let prefix = secret.chars().take(8).collect::<String>();
    assert!(!stored.contains(&prefix), "a truncated search excerpt leaked a prefix into the record: {stored}");
}

#[test]
fn a_result_preview_redacts_before_its_display_bound() {
    use resolute::cli::ui::toolcall::{Call, Outcome, line};
    let secret = "QMARKER_7u8v9w0x1y2z3a4b5";
    let redactor = resolute::sandbox::redaction::Redactor::new().with_known("secrets.service_token", secret);
    let mut outcome = Outcome::Ok {
        summary: format!("{} {secret}", "ordinary ".repeat(4)),
        duration_ms: 0,
    };
    outcome.redact_preview(&redactor);
    let shown = line(&Call::new("Bash", ""), &outcome, resolute::cli::ui::palette::Paint::Off);
    assert!(shown.contains("[REDACTED:"), "{shown}");
    assert!(!shown.contains(&secret[..8]), "{shown}");
}
