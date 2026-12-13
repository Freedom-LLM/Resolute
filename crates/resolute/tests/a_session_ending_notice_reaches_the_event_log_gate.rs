mod common;

use common::{FakeProvider, Fixture, Reply};

const THE_UNFINISHED_TASK: &str = "check the tide tables";

fn a_session_that_ends(tag: &str, leaves_a_task: bool) -> (Fixture, String, FakeProvider) {
    let mut replies = Vec::new();
    if leaves_a_task {
        replies.push(Reply::tool("Todo", &serde_json::json!({"action": "create", "tasks": [{"content": THE_UNFINISHED_TASK}]}).to_string()));
    }
    replies.push(Reply::text("Done for now."));
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let screen = fixture.cli_stdin(&["run"], "plan the survey\n/end\n").all();
    (fixture, screen, provider)
}

fn ending_notices_recorded(fixture: &Fixture) -> Vec<String> {
    fixture
        .events()
        .into_iter()
        .filter(|event| event["type"] == "call_notice" && event["payload"]["kind"] == "ending")
        .map(|event| event["payload"]["message"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn a_task_left_unfinished_is_recorded_in_the_session_log_where_the_dashboard_reads_it() {
    let (fixture, screen, _provider) = a_session_that_ends("endingnoticelog", true);
    assert!(
        screen.contains("were not finished") && screen.contains(THE_UNFINISHED_TASK),
        "the control failed: the session never said on its screen that a task was left unfinished, so this gate measures nothing:\n{screen}"
    );
    let recorded = ending_notices_recorded(&fixture);
    assert!(
        recorded.iter().any(|message| message.contains(THE_UNFINISHED_TASK)),
        "the session-ending notice was drawn on the terminal screen only: the session log holds no call_notice of kind ending for it, so the dashboard, Chronicle and a reopened page never show it. Recorded ending notices: {recorded:?}\nscreen:\n{screen}"
    );
}

#[test]
fn control_a_session_that_leaves_nothing_behind_records_no_ending_notice() {
    let (fixture, screen, _provider) = a_session_that_ends("endingnoticequiet", false);
    let recorded = ending_notices_recorded(&fixture);
    assert!(recorded.is_empty() && !screen.contains("were not finished"), "a session that left nothing behind recorded an ending notice, so the gate above would pass for any session: {recorded:?}\n{screen}");
}
