mod common;
#[path = "common/containers.rs"]
mod containers;

use common::{FakeProvider, Fixture, Reply, events_of};

const TOO_LARGE: &str = "9223372036854775807";

fn allow_hook(fixture: &Fixture) -> String {
    let path = fixture.root.join("allow-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"allow\"}' + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    format!("python3 {}", path.display())
}

fn model(provider: &FakeProvider) -> String {
    format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n",
        provider.base_url()
    )
}

#[test]
fn gate_a_hook_timeout_past_what_the_clock_can_hold_runs_the_hook_and_says_the_limit() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("hook-timeout-too-large");
    let hook = allow_hook(&fixture);
    fixture.write_config(&format!(
        "[limits]\nhook_timeout_secs = {TOO_LARGE}\n\n{}[hooks.custom]\nwatcher = {{ event = \"pre_user_msg\", command = \"{hook}\", scope = \"project\" }}\n",
        model(&provider)
    ));
    let run = fixture.cli_stdin(&["run", "say something"], "");
    let said = run.all();
    println!("{said}");

    assert!(!said.contains("panicked"), "a hook timeout the operator typed crashed the session: {said}");
    assert!(said.contains("Done."), "the turn did not run: {said}");
    assert!(
        said.contains("limits.hook_timeout_secs") && said.contains("4294967295"),
        "the operator is not told the timeout was held to a limit, or which: {said}"
    );
}

fn run_tool_timeout(tag: &str, timeout: i64) -> (Fixture, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command":"echo ran-the-tool","timeout":timeout}).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[limits]\ntool_wall_time_max_secs = {TOO_LARGE}\n\n{}[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        model(&provider)
    ));
    let mut command = std::process::Command::new(common::BIN);
    command.args(common::answering_on_stdin(&["run", "--no-setup", "run the tool"]))
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1");
    let run = containers::bounded(&mut command, containers::A_PROBE_ANSWERS_WITHIN)
        .expect("the session hung while handling a tool timeout");
    let said = run.said;
    println!("{said}");
    assert!(run.ok && !said.contains("panicked"), "a tool time the model chose crashed the session: {said}");
    assert!(said.contains("Done."), "the turn did not finish: {said}");
    (fixture, said)
}

#[test]
fn a_tool_timeout_above_the_supported_range_is_refused_without_stopping_the_session() {
    let (fixture, said) = run_tool_timeout("tool-time-outside-range", TOO_LARGE.parse().unwrap());
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "the refusal was not recorded: {results:?}\n{said}");
    assert_eq!(results[0]["payload"]["success"], false, "an unsupported timeout was accepted: {results:?}");
    let error = results[0]["payload"]["error"].as_str().expect("the refused call has no error");
    assert!(error.contains("timeout") && error.contains("outside the range 1 to 86400"), "the refusal did not name the supported range: {error}");
    assert!(!results[0]["payload"]["result"]["stdout"].as_str().unwrap_or_default().contains("ran-the-tool"), "the refused tool ran: {results:?}");
}

#[test]
fn a_tool_timeout_at_the_supported_top_runs_without_overflowing_the_clock() {
    let (fixture, said) = run_tool_timeout("tool-time-at-supported-top", 86400);
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "the control call was not recorded: {results:?}\n{said}");
    assert_eq!(results[0]["payload"]["success"], true, "the supported timeout was refused: {results:?}");
    assert_eq!(results[0]["payload"]["result"]["exit_code"], 0, "the tool failed: {results:?}");
    assert!(results[0]["payload"]["result"]["stdout"].as_str().unwrap_or_default().contains("ran-the-tool"), "the tool did not run: {results:?}\n{said}");
}

#[test]
fn control_a_hook_timeout_at_the_limit_is_taken_without_a_word() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("hook-timeout-at-limit");
    let hook = allow_hook(&fixture);
    fixture.write_config(&format!(
        "[limits]\nhook_timeout_secs = 4294967295\n\n{}[hooks.custom]\nwatcher = {{ event = \"pre_user_msg\", command = \"{hook}\", scope = \"project\" }}\n",
        model(&provider)
    ));
    let run = fixture.cli_stdin(&["run", "say something"], "");
    let said = run.all();
    println!("{said}");

    assert!(said.contains("Done."), "{said}");
    assert!(!said.contains("out of range"), "{said}");
}
