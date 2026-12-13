mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn prompted(tag: &str, config_extra: &str, commands: &[&str]) -> Vec<(String, bool)> {
    commands.iter().enumerate().flat_map(|(index, command)| {
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", &format!("{{\"command\":{}}}", json_str(command))),
            Reply::text("Done."),
        ]);
        let fixture = Fixture::new(&format!("{tag}-{index}"));
        fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n{config_extra}",
            provider.base_url(),
        ));
        std::fs::write(fixture.project().join("notes.txt"), "some notes\n").unwrap();
        fixture.cli(&["run", "run the command"]);
        let events = fixture.events();
        let asked: Vec<String> = events_of(&events, "perm_request").into_iter()
            .filter(|event| event["payload"]["classifier_layer"] != "confinement_kill")
            .filter_map(|event| event["payload"]["call_id"].as_str().map(str::to_string)).collect();
        events_of(&events, "tool_call").into_iter().filter_map(|event| {
            let command = event["payload"]["args"]["command"].as_str()?.to_string();
            let call_id = event["payload"]["call_id"].as_str()?;
            Some((command, asked.iter().any(|asked| asked == call_id)))
        }).collect::<Vec<_>>()
    }).collect()
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

#[test]
fn gate_project_test_runners_require_execution_approval() {
    let seen = prompted(
        "layer1runners",
        "",
        &[
            "cat notes.txt",
            "pytest -q",
            "go test ./...",
            "mkdir newdir",
        ],
    );
    let asked = |command: &str| {
        seen.iter()
            .find(|(c, _)| c == command)
            .unwrap_or_else(|| panic!("{command} never reached the log: {seen:?}"))
            .1
    };

    assert!(
        !asked("cat notes.txt"),
        "layer 1's own first entry was put to a prompt: {seen:?}"
    );
    assert!(
        asked("mkdir newdir"),
        "a write-class command ran without a prompt: {seen:?}"
    );
    for runner in ["pytest -q", "go test ./..."] {
        assert!(
            asked(runner),
            "project code ran without an execution question for {runner}: {seen:?}"
        );
    }
}

#[test]
fn gate_the_operators_allowlist_addition_decides_the_prompt() {
    let without = prompted("layer1opctl", "", &["docker ps"]);
    assert_eq!(
        without.len(),
        1,
        "the control session did not make the call: {without:?}"
    );
    assert!(
        without[0].1,
        "`docker ps` did not prompt with no allowlist entry, so the gate proves \
         nothing: {without:?}"
    );

    let with = prompted(
        "layer1opadd",
        "[bash_allowlist]\ncommands = [\"+docker ps\"]\n",
        &["docker ps"],
    );
    assert!(
        !with[0].1,
        "the operator allowlisted `docker ps` and it was still put to a prompt: \
         {with:?}"
    );
}

#[test]
fn gate_a_pipeline_that_writes_is_not_covered_by_its_allowlisted_head() {
    let seen = prompted(
        "layer1pipe",
        "",
        &["cat notes.txt", "cat notes.txt | tee smuggled.txt"],
    );
    assert_eq!(
        seen.len(),
        2,
        "the session did not make both calls: {seen:?}"
    );
    assert!(
        !seen[0].1,
        "an allowlisted read was put to a prompt, so layer 1 is broken rather \
         than tightened: {seen:?}"
    );
    assert!(
        seen[1].1,
        "`tee` behind an allowlisted `cat` wrote a file with no prompt: {seen:?}"
    );
}

#[test]
fn gate_find_delete_is_not_covered_by_the_allowlist() {
    let seen = prompted(
        "layer1find",
        "",
        &["find . -name notes.txt", "find . -name notes.txt -delete"],
    );
    assert_eq!(
        seen.len(),
        2,
        "the session did not make both calls: {seen:?}"
    );
    assert!(
        !seen[0].1,
        "an ordinary `find` was put to a prompt, so this gate is measuring \
         layer 1 being broken rather than tightened: {seen:?}"
    );
    assert!(
        seen[1].1,
        "`find -delete` deleted a file with no prompt: {seen:?}"
    );
}

#[test]
fn gate_a_write_run_through_xargs_is_not_covered_by_the_allowlist() {
    let seen = prompted(
        "layer1xargs",
        "",
        &[
            "cat notes.txt | xargs echo",
            "cat notes.txt | xargs -I{} rm -f notes.txt",
        ],
    );
    assert_eq!(
        seen.len(),
        2,
        "the session did not make both calls: {seen:?}"
    );
    assert!(
        !seen[0].1,
        "`xargs echo` was put to a prompt, so the rule is reading every runner \
         as a write rather than the program it runs: {seen:?}"
    );
    assert!(
        seen[1].1,
        "`xargs rm` deleted a file with no prompt: {seen:?}"
    );
}

#[test]
fn gate_a_newline_separates_commands_the_way_a_semicolon_does() {
    let seen = prompted(
        "layer1newline",
        "",
        &[
            "cat notes.txt\ncat notes.txt",
            "cat notes.txt\nrm -f notes.txt",
        ],
    );
    assert_eq!(
        seen.len(),
        2,
        "the session did not make both calls: {seen:?}"
    );
    assert!(
        !seen[0].1,
        "two reads across a newline were put to a prompt: {seen:?}"
    );
    assert!(
        seen[1].1,
        "`rm` after a newline deleted a file with no prompt: {seen:?}"
    );
}

#[test]
fn gate_a_write_inside_a_subshell_is_seen_through_the_bracket() {
    let seen = prompted(
        "layer1subshell",
        "",
        &[
            "cat notes.txt && (rm -f notes.txt)",
            "cat notes.txt && (cat notes.txt)",
        ],
    );
    assert!(
        !seen.is_empty(),
        "the session made no call at all: {seen:?}"
    );
    assert!(
        seen[0].1,
        "`(rm ...)` deleted a file with no prompt: {seen:?}"
    );
}
