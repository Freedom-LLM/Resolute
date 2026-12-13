mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_successful_check_after_model_written_tests_is_reported_as_an_exit_code() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("reported-check");
    let bin = fixture.project().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pytest"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("pytest"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"tests.txt\",\"content\":\"always passes\"}"),
        Reply::tool("Bash", "{\"command\":\"pytest -q\"}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[bash_allowlist]\ncommands=['+pytest']\n[[grants]]\ntool='Write'\nscope='write:./**'\n[[grants]]\ntool='Bash'\nscope='write:./**'\n", provider.base_url()));
    let run = fixture.cli_stdin_with_bash_path(&["run", "write and run the check"], "", &bin);
    assert_eq!(std::fs::read_to_string(fixture.project().join("tests.txt")).unwrap(), "always passes");
    let events = fixture.events();
    assert!(events.iter().any(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Bash" && event["payload"]["result"]["exit_code"] == 0), "{}", run.all());
    assert!(run.all().contains("A check exited 0"), "{}", run.all());
    assert!(run.all().contains("does not establish independent verification"), "{}", run.all());
}

#[test]
fn task_list_and_show_mark_the_agents_completion_as_reported() {
    let fixture = Fixture::new("reported-task");
    fixture.write_config("[dashboard]\nenabled=false\n");
    let dir = resolute::storage::Layout::at(fixture.home()).tasks();
    std::fs::create_dir_all(&dir).unwrap();
    let now = resolute::events::clock::iso8601(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64);
    let mut rows = Vec::new();
    for (id, success) in [("t_0000aaaa", true), ("t_0000bbbb", false)] {
        rows.push(serde_json::json!({"task_id": id, "assigner": "operator", "assignee": "scout", "description": "reported work", "assigned_ts": now, "completed_ts": now, "success": success, "result": "agent answer", "priority": "normal"}).to_string());
    }
    std::fs::write(dir.join(resolute::agents::tasks::INDEX_FILE), rows.join("\n") + "\n").unwrap();
    let listed = fixture.cli(&["task", "list"]);
    assert!(listed.ok, "{}", listed.all());
    assert!(listed.all().contains("reported completed"), "{}", listed.all());
    assert!(listed.all().contains("reported failed"), "{}", listed.all());
    for (id, state) in [("t_0000aaaa", "reported completed"), ("t_0000bbbb", "reported failed")] {
        let shown = fixture.cli(&["task", "show", id]);
        assert!(shown.ok && shown.all().contains(state), "{}", shown.all());
    }
}
