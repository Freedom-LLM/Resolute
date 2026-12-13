mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn prompted_summary(tag: &str, tool: &str, arguments: &str) -> String {
    let provider = FakeProvider::start(vec![Reply::tool(tool, arguments), Reply::text("Done.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "do the thing"]);
    let events = fixture.events();
    events_of(&events, "perm_request")
        .into_iter()
        .find_map(|event| event["payload"]["args_summary"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("{tool} did not reach a permission prompt: {events:?}"))
}

#[test]
fn a_convert_prompt_keeps_the_destination_when_its_source_is_long() {
    let destination = "operator-visible-output.txt";
    let source = format!("{}.md", "source-segment-".repeat(12));
    let arguments = serde_json::json!({
        "source": source,
        "target_path": destination,
        "target_format": "txt"
    })
    .to_string();
    let summary = prompted_summary("convert-prompt-destination", "Convert", &arguments);
    assert!(
        summary.contains(destination),
        "the permission prompt hid the file Convert would overwrite: {summary}"
    );
    assert!(
        summary.ends_with("..."),
        "the fixture did not reach the multi-argument truncation path: {summary}"
    );
}

#[test]
fn a_grep_prompt_keeps_the_scope_when_its_pattern_is_long() {
    let outside = std::path::PathBuf::from(format!("/var/tmp/gps-{}", std::process::id()));
    std::fs::create_dir_all(&outside).unwrap();
    assert!(!resolute::sandbox::policy::declared_as_scratch(&outside), "{} is declared scratch, so it is not outside the project", outside.display());
    std::fs::write(outside.join("notes.txt"), "an ordinary note").unwrap();
    let scope = outside.to_str().unwrap().to_string();
    let pattern = "pattern-segment-".repeat(12);
    let arguments = serde_json::json!({"pattern": pattern, "path": scope}).to_string();
    let summary = prompted_summary("grep-prompt-scope", "Grep", &arguments);
    std::fs::remove_dir_all(&outside).unwrap();
    assert!(
        summary.contains(&scope),
        "the permission prompt hid the scope Grep would inspect: {summary}"
    );
    assert!(
        summary.ends_with("..."),
        "the fixture did not reach the multi-argument truncation path: {summary}"
    );
}

#[test]
fn a_write_prompt_record_names_the_file_and_not_the_end_of_its_content() {
    let path = format!("{}/written-here.txt", "deep-folder-segment".repeat(4));
    let content = format!("{}the closing words of the body", "body text ".repeat(40));
    let arguments = serde_json::json!({"path": path, "content": content}).to_string();
    let summary = prompted_summary("write-prompt-path", "Write", &arguments);
    assert!(summary.ends_with("written-here.txt"), "the permission record shows something other than the file a Write goes to: {summary}");
    assert!(!summary.contains("closing words"), "the permission record shows the end of the content in place of the file: {summary}");
    assert!(summary.starts_with("..."), "the fixture did not reach the truncation path: {summary}");
}
