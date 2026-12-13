mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_tool_call_says_what_is_left_after_it_is_counted() {
    let provider = FakeProvider::start(vec![
        Reply::tools(&[("Read", "{\"path\":\"notes.txt\"}".to_string()), ("Read", "{\"path\":\"notes.txt\"}".to_string())]),
        Reply::text("Read it twice."),
    ]);
    let fixture = Fixture::new("budget-after");
    fixture.write_config(&format!(
        "max_tool_calls_per_turn = 10\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [tool_budgets]\nRead = 500\n",
        provider.base_url()
    ));
    std::fs::write(fixture.project().join("notes.txt"), "a note").unwrap();
    let run = fixture.cli_stdin(&["run", "--no-setup", "read notes.txt twice in one step"], "");

    let log = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| common::reads::must_read(&entry.path().join("events.jsonl")))
        .next()
        .unwrap_or_else(|| panic!("no session was written:\n{}", run.all()));
    let left: Vec<(i64, i64)> = log
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["type"] == "tool_call")
        .map(|event| {
            let left = &event["payload"]["budget_remaining"];
            (left["session"].as_i64().unwrap_or(i64::MIN), left["turn"].as_i64().unwrap_or(i64::MIN))
        })
        .collect();
    println!("budget_remaining per call: {left:?}");
    assert_eq!(
        left,
        vec![(499, 9), (498, 8)],
        "a tool_call's budget_remaining is not what is left once that call is counted:\n{}",
        run.all()
    );
}
