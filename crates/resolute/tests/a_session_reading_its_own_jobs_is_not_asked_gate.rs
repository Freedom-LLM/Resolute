mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn session(tag: &str, calls: &[(&str, String)]) -> Vec<serde_json::Value> {
    let provider = FakeProvider::start(vec![Reply::tools(calls), Reply::text("Done.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    fixture.cli_stdin(&["run"], "look at the jobs\n");
    fixture.events()
}

fn process(args: serde_json::Value) -> (&'static str, String) {
    ("Process", args.to_string())
}

#[test]
fn listing_and_reading_its_own_background_jobs_puts_no_question() {
    let events = session(
        "ownjobs",
        &[
            process(serde_json::json!({"action": "list"})),
            process(serde_json::json!({"action": "poll", "session_id": "bg_none"})),
            process(serde_json::json!({"action": "wait", "session_id": "bg_none", "timeout": 1})),
            process(serde_json::json!({"action": "submit", "session_id": "bg_none", "data": "y\n"})),
        ],
    );
    let calls = events_of(&events, "tool_call");
    let id_of = |action: &str| {
        calls
            .iter()
            .find(|call| call["payload"]["args"]["action"] == action)
            .and_then(|call| call["payload"]["call_id"].as_str())
            .unwrap_or_else(|| panic!("the session made no Process {action} call: {calls:?}"))
            .to_string()
    };
    let asked: Vec<String> = events_of(&events, "perm_request")
        .iter()
        .filter_map(|request| request["payload"]["call_id"].as_str().map(str::to_string))
        .collect();
    assert!(
        asked.contains(&id_of("submit")),
        "the control failed: typing into a job is not put to the operator, so this run measures nothing: {asked:?}"
    );
    for action in ["list", "poll", "wait"] {
        let id = id_of(action);
        assert!(!asked.contains(&id), "Process {action} of the session's own jobs put a question to the operator: {:?}", events_of(&events, "perm_request").iter().find(|request| request["payload"]["call_id"] == id.as_str()));
        let why = events_of(&events, "perm_grant")
            .into_iter()
            .find(|grant| grant["payload"]["call_id"] == id.as_str())
            .unwrap_or_else(|| panic!("the log does not say why Process {action} was not asked"));
        assert_eq!(why["payload"]["scope"], "own_background_jobs", "{why}");
    }
}
