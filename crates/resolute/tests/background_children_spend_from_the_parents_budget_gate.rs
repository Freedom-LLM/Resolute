mod common;

use common::{FakeProvider, Fixture, Reply};
#[path = "common/reads.rs"]
mod reads;

fn bash_that_ran(fixture: &Fixture) -> usize {
    reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| {
            reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Bash" && e["payload"]["success"] == true)
                .count()
        })
        .sum()
}

fn children_started(fixture: &Fixture) -> usize {
    reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .filter(|entry| {
            reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .next()
                .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .is_some_and(|start| start["payload"]["parent_session"].is_string())
        })
        .count()
}

#[test]
fn background_children_spend_from_the_parents_tool_budget_and_not_each_a_copy_of_it() {
    let spawn = serde_json::json!({"goal": "look around", "wait": false, "max_turns": 4, "canary": {"expected_sec": 60}}).to_string();
    let mut replies = vec![Reply::tools(&[("Spawn", spawn.clone()), ("Spawn", spawn)])];
    for _ in 0..16 {
        replies.push(Reply::tool("Bash", "{\"command\":\"echo spent\"}"));
    }
    replies.push(Reply::text("Done."));
    let provider = FakeProvider::start_concurrent(replies, std::time::Duration::from_millis(20));
    let fixture = Fixture::new("background-budget");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [tool_budgets]\nBash = 2\n\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "4", "split the work"]);
    let began = std::time::Instant::now();
    while began.elapsed() < std::time::Duration::from_secs(20) && provider.requests().len() < 17 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(children_started(&fixture), 2, "the control failed: two background children did not start:\n{}", run.all());
    let ran = bash_that_ran(&fixture);
    assert!(
        ran <= 2,
        "a session allowed 2 Bash calls ran {ran} across itself and its background children:\n{}",
        run.all()
    );
}
