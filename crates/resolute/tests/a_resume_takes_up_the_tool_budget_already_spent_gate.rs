mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

#[test]
fn a_session_budget_spent_before_a_detach_is_still_spent_after_a_resume() {
    let fixture = Fixture::new("resume-budget");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo one\"}"),
        Reply::text("First run done."),
        Reply::tool("Bash", "{\"command\":\"echo two\"}"),
        Reply::text("Second run done."),
    ]);
    fixture.write_config(&format!(
        "[tool_budgets]\nBash = 1\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url()
    ));

    let first = fixture.cli(&["run", "--no-setup", "do the first thing"]);
    fixture.stop_daemon();
    assert!(
        events_of(&fixture.events(), "tool_result").iter().any(|e| e["payload"]["tool"] == "Bash"),
        "the control failed: the first run made no Bash call:\n{}",
        first.all()
    );
    let id = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .expect("a session directory");

    let resumed = fixture.cli(&["resume", &id, "do the second thing", "--no-setup"]);
    let after = fixture.events();
    let refused = events_of(&after, "tool_budget_exceeded")
        .into_iter()
        .any(|e| e["payload"]["tool"] == "Bash" && e["payload"]["limit_type"] == "session");
    assert!(
        refused,
        "a resumed session ran a second Bash even though the session budget of 1 was already spent:\n{}",
        resumed.all()
    );
}

#[test]
fn a_session_budget_its_child_spent_is_still_spent_after_a_resume() {
    let fixture = Fixture::new("resume-child-budget");
    let spawn = serde_json::json!({"goal": "look around", "wait": true, "max_turns": 2}).to_string();
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &spawn),
        Reply::tool("Bash", "{\"command\":\"echo one\"}"),
        Reply::text("Child done."),
        Reply::text("First run done."),
        Reply::tool("Bash", "{\"command\":\"echo two\"}"),
        Reply::text("Second run done."),
    ]);
    fixture.write_config(&format!(
        "[tool_budgets]\nBash = 1\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url()
    ));

    let first = fixture.cli(&["run", "--no-setup", "do the first thing"]);
    fixture.stop_daemon();
    let logs: Vec<(String, Vec<serde_json::Value>)> = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .flatten()
        .map(|entry| {
            let events = common::reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .collect();
            (entry.file_name().to_string_lossy().into_owned(), events)
        })
        .filter(|(name, _)| name.starts_with("s_"))
        .collect();
    let spent_by_the_child = logs.iter().any(|(_, events)| {
        events.first().is_some_and(|start| start["payload"]["parent_session"].is_string())
            && events.iter().any(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Bash" && e["payload"]["success"] == true)
    });
    assert!(spent_by_the_child, "the control failed: no child ran a Bash call:\n{}", first.all());
    let parent = logs
        .iter()
        .find(|(_, events)| events.first().is_some_and(|start| start["payload"]["parent_session"].is_null()))
        .map(|(name, _)| name.clone())
        .expect("a parent session");

    let resumed = fixture.cli(&["resume", &parent, "do the second thing", "--no-setup"]);
    let after = common::reads::absent_or_read(&fixture.home().join("sessions").join(&parent).join("events.jsonl"));
    let refused = after
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .any(|e| e["type"] == "tool_budget_exceeded" && e["payload"]["tool"] == "Bash" && e["payload"]["limit_type"] == "session");
    assert!(
        refused,
        "a resumed session ran a Bash call even though its child had already spent the session budget of 1:\n{}",
        resumed.all()
    );
}
