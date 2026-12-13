mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

const CONTENT: &str = "THE FILE THE HOOK GUARDS";

fn failing_hook(fixture: &Fixture) -> String {
    let path = fixture.root.join("fails.py");
    std::fs::write(&path, "import sys\nsys.exit(7)\n").expect("a hook script");
    format!("python3 {}", path.display())
}

fn config(provider: &FakeProvider, hook: &str, event: &str, extra: &str) -> String {
    format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"{}\"\napi_key = \"tk-gate-guardhook-0001\"\n\n\
         [hooks.custom.guard]\nevent = \"{event}\"\ncommand = \"{hook}\"\n{extra}",
        provider.base_url(),
    )
}

fn reads(fixture: &Fixture, count: usize) -> Vec<Reply> {
    let file = fixture.project().join("guarded.txt");
    std::fs::write(&file, CONTENT).expect("a project file");
    let mut replies: Vec<Reply> = (0..count)
        .map(|_| Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", file.display())))
        .collect();
    replies.push(Reply::text("Done."));
    replies
}

fn requests_after_the_first(provider: &FakeProvider) -> String {
    provider
        .requests()
        .iter()
        .skip(1)
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_pre_tool_call_hook_that_does_not_answer_stops_every_call_it_guards() {
    let fixture = Fixture::new("guardhook-stops");
    let hook = failing_hook(&fixture);
    let provider = FakeProvider::start(reads(&fixture, 6));
    fixture.write_config(&config(&provider, &hook, "pre_tool_call", ""));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let screen = run.all();
    let later = requests_after_the_first(&provider);

    assert!(
        provider.requests().len() >= 7,
        "the session ended before every guarded call was tried, so the calls after the \
         hook was given up on were never measured:\n{screen}"
    );
    assert!(
        !later.contains(CONTENT),
        "a guard hook that did not answer let a call through, and the file it guards \
         reached the model:\n{screen}"
    );
    assert!(
        screen.contains("Hook `guard` blocked this call"),
        "the call was stopped and the operator was not told which hook stopped it:\n{screen}"
    );
    assert!(
        screen.contains("fail_open = true") && screen.contains("[hooks.custom.guard]"),
        "the operator is told a hook stopped the call and not how to change that:\n{screen}"
    );
}

#[test]
fn a_guard_hook_given_up_on_still_stops_every_call_it_guards() {
    let fixture = Fixture::new("guardhook-givenup");
    let hook = failing_hook(&fixture);
    let provider = FakeProvider::start(reads(&fixture, 4));
    let config = config(&provider, &hook, "pre_tool_call", "");
    fixture.write_config(&format!("[plugin_restart]\nmax_retries = 0\n\n{config}"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let screen = run.all();

    assert!(
        provider.requests().len() >= 5,
        "the session ended before the calls after the hook was given up on were tried:\n{screen}"
    );
    assert!(
        screen.contains("is off until the session ends"),
        "the hook was never given up on, so this row did not reach what it measures:\n{screen}"
    );
    assert!(
        !requests_after_the_first(&provider).contains(CONTENT),
        "a guard hook given up on for the session stopped guarding, and the file reached \
         the model:\n{screen}"
    );
}

#[test]
fn control_the_operator_can_let_a_failing_guard_hook_fail_open() {
    let fixture = Fixture::new("guardhook-open");
    let hook = failing_hook(&fixture);
    let provider = FakeProvider::start(reads(&fixture, 6));
    fixture.write_config(&config(&provider, &hook, "pre_tool_call", "fail_open = true\n"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let screen = run.all();

    assert!(
        provider.requests().len() >= 7,
        "the session ended before every call was tried:\n{screen}"
    );
    assert!(
        requests_after_the_first(&provider).matches(CONTENT).count() >= 6,
        "a guard hook the operator set to fail open still stopped the calls:\n{screen}"
    );
    assert!(
        screen.contains("did not object"),
        "a hook that failed open was not said to have failed:\n{screen}"
    );
}

#[test]
fn a_pre_user_msg_hook_that_does_not_answer_stops_the_message() {
    let fixture = Fixture::new("guardhook-message");
    let hook = failing_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg", ""));

    let run = fixture.cli_stdin(&["run", "THE MESSAGE IT GUARDS"], "");
    let screen = run.all();

    assert!(
        provider.requests().is_empty(),
        "a guard hook on the operator's message did not answer and the message went to \
         the model anyway:\n{screen}"
    );
    assert!(
        screen.contains("Hook `guard` stopped that message"),
        "the message was stopped and the operator was not told why:\n{screen}"
    );
    let events = fixture.events();
    let fired = common::events_of(&events, "hook_fired");
    assert!(
        fired.iter().any(|event| event["payload"]["response"] == "failed" && event["payload"]["stopped"] == true),
        "the log records the guard hook's failure without saying it stopped the message, so a page reading it says the hook did not object: {fired:?}"
    );
}

#[test]
fn control_a_failing_hook_where_nothing_is_guarded_still_lets_the_session_run() {
    let fixture = Fixture::new("guardhook-start");
    let hook = failing_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "session_start", ""));

    let run = fixture.cli_stdin(&["run", "say the thing"], "");
    let screen = run.all();

    assert_eq!(
        provider.requests().len(),
        1,
        "a hook that guards nothing failed and the session did not reach the model:\n{screen}"
    );
    assert!(
        screen.contains("did not object"),
        "the failing hook was not said to have failed:\n{screen}"
    );
    let events = fixture.events();
    let fired = common::events_of(&events, "hook_fired");
    assert!(
        fired.iter().any(|event| event["payload"]["response"] == "failed")
            && fired.iter().all(|event| event["payload"].get("stopped").is_none()),
        "a hook that guards nothing failed and the log says it stopped something: {fired:?}"
    );
}

#[test]
fn a_fail_open_that_is_not_true_or_false_does_not_load_the_hook() {
    let fixture = Fixture::new("guardhook-badvalue");
    let hook = failing_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "pre_tool_call", "fail_open = \"yes\"\n"));

    let listed = fixture.cli(&["hooks", "list"]).all();

    assert!(
        listed.contains("fail_open") && listed.contains("not loaded"),
        "a guard hook with an unreadable fail_open was not refused by name:\n{listed}"
    );
}
