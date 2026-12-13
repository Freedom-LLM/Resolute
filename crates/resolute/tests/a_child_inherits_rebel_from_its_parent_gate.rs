mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn every_log(fixture: &Fixture) -> Vec<(String, Vec<serde_json::Value>)> {
    let sessions = fixture.home().join("sessions");
    common::reads::absent_or_list(&sessions)
        .into_iter()
        .map(|entry| (entry.file_name().to_string_lossy().to_string(), common::reads::absent_or_read(&entry.path().join("events.jsonl"))))
        .filter(|(_, text)| !text.is_empty())
        .map(|(id, text)| (id, text.lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).expect("an event log line is not JSON")).collect()))
        .collect()
}

fn the_childs_bash(script: &str, tag: &str) -> (Vec<serde_json::Value>, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &serde_json::json!({"goal": "make the scratch folder", "wait": true}).to_string()),
        Reply::tool("Bash", &serde_json::json!({"command": "mkdir scratchdir"}).to_string()),
        Reply::text("Child done."),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let screen = std::thread::scope(|scope| {
        let running = scope.spawn(|| fixture.cli_stdin(&["run"], script).all());
        let started = std::time::Instant::now();
        while !running.is_finished() && started.elapsed() < std::time::Duration::from_secs(120) {
            let asked = every_log(&fixture).into_iter().find(|(_, log)| {
                events_of(log, "tool_call").iter().any(|call| call["payload"]["tool"] == "Bash")
                    && !events_of(log, "perm_request").is_empty()
                    && events_of(log, "perm_grant").is_empty()
            });
            if let Some((child, _)) = asked {
                fixture.cli(&["session", "approve", &child, "no"]);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        running.join().expect("the run finished")
    });
    let child = every_log(&fixture)
        .into_iter()
        .map(|(_, log)| log)
        .find(|log| events_of(log, "tool_call").iter().any(|call| call["payload"]["tool"] == "Bash"))
        .unwrap_or_else(|| panic!("no session made the child's Bash call:\n{screen}"));
    (child, screen)
}

#[test]
fn without_rebel_the_childs_write_is_put_to_the_operator() {
    let (child, screen) = the_childs_bash("make it\n", "childrebelcontrol");
    assert!(
        !events_of(&child, "perm_request").is_empty(),
        "the control failed: the child's write is not asked about even without Rebel, so the Rebel run measures nothing:\n{screen}"
    );
}

#[test]
fn a_child_spawned_under_rebel_runs_under_rebel() {
    let (child, screen) = the_childs_bash("/rebel\nREBEL\nmake it\n", "childrebelon");
    assert!(
        events_of(&child, "perm_request").is_empty(),
        "the parent is in Rebel Mode and its child still put a question to the operator: {:?}\n{screen}",
        events_of(&child, "perm_request")
    );
    assert!(
        events_of(&child, "perm_grant").iter().any(|grant| grant["payload"]["scope"] == "rebel_profile"),
        "the child's log does not say Rebel let the call through: {:?}",
        events_of(&child, "perm_grant")
    );
}
