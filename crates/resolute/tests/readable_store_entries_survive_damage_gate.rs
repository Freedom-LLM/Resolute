mod common;
use common::Fixture;
use resolute::agents::tasks::{self, Priority, TaskRecord};
use resolute::storage::perms::Policy;
fn record(task_id: &str, assignee: &str, assigned: i64) -> TaskRecord {
    TaskRecord {
        task_id: task_id.into(),
        assigner: "operator".into(),
        assignee: assignee.into(),
        description: format!("work for {task_id}"),
        priority: Priority::Normal,
        deadline: None,
        assigned_ts: resolute::events::clock::iso8601(assigned),
        completed_ts: None,
        success: None,
        result: None,
        results_after_cancel: Vec::new(),
        team: None,
        expired: false,
        assigner_session: None,
        assignee_session: None,
    }
}


#[test]
fn append_keeps_a_record_before_a_torn_tail() {
    let fixture = Fixture::new("task-tail-append");
    let index = fixture.home().join("tasks.jsonl");
    std::fs::write(&index, format!("{}\n{{\"task_id\":\"t_", record("t_first", "scout", 0).to_json())).unwrap();
    let _held = tasks::hold_index(&index).unwrap();
    tasks::record_assigned_held(&index, &record("t_next", "scout", 0), Policy::default()).unwrap();
    assert_eq!(tasks::try_load(&index).unwrap().len(), 2);
}
#[test]
fn rebuild_keeps_readable_records_after_a_bad_middle_line() {
    let fixture = Fixture::new("task-middle-rebuild");
    let index = fixture.home().join("tasks.jsonl");
    std::fs::write(&index, format!("{}\nnot json\n{}\n", record("t_first", "scout", 0).to_json(), record("t_next", "scout", 0).to_json())).unwrap();
    assert_eq!(tasks::rebuild(&index, &[], |_| None, Policy::default()).unwrap(), 2);
    assert_eq!(tasks::try_load(&index).unwrap().len(), 2);
}
#[test]
fn pending_wakes_keep_readable_tasks() {
    let fixture = Fixture::new("task-readable-wakes");
    let index = fixture.home().join("tasks.jsonl");
    std::fs::write(&index, format!("{}\nnot json\n", record("t_first", "scout", 0).to_json())).unwrap();
    assert_eq!(tasks::pending_wakes(&index, "scout", "1970-01-01T00:00:00Z").unwrap().len(), 1);
}
#[test]
fn draft_cleanup_skips_a_lease_it_cannot_open() {
    let fixture = Fixture::new("draft-unreadable-lease");
    let dir = fixture.home().join("drafts");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink("absent", dir.join("bad.lease")).unwrap();
    std::fs::write(dir.join("old.lease"), "").unwrap();
    std::fs::write(dir.join("old.txt"), "old draft").unwrap();
    resolute::storage::drafts::sweep(&dir).unwrap();
    assert!(!dir.join("old.txt").exists());
    assert!(dir.join("bad.lease").symlink_metadata().is_ok());
}
#[test]
fn ended_session_remedy_names_an_exposed_method() {
    let said = resolute::daemon::registry::Absent::Terminal { state: "completed".into() }.told_to("s_12345678", resolute::daemon::registry::Remedy::Method);
    assert!(said.contains("chronicle.run"), "{said}");
    assert!(!said.contains("session.events"), "{said}");
    assert!(resolute::mcp::provider::METHODS.iter().any(|method| method.name == "chronicle.run" && method.required.contains(&"session_id")));
}
#[test]
fn stopped_mcp_status_shows_configured_transports() {
    let fixture = Fixture::new("stopped-mcp-transports");
    fixture.write_config("[mcp_server]\nenabled = false\ntransports = [\"unix\", \"websocket\"]\n");
    let output = fixture.cli(&["mcp", "server", "status"]);
    assert!(output.stdout.contains("unix") && output.stdout.contains("websocket"), "{}", output.all());
    for enabled in [false, true] {
        fixture.write_config(&format!("[mcp_server]\nenabled = {enabled}\ntransports = [\"unix\", \"websocket\"]\n"));
        let stopped = fixture.cli(&["mcp", "server", "status"]);
        assert!(stopped.ok && stopped.stdout.contains("unix") && stopped.stdout.contains("websocket") && stopped.stdout.contains("no daemon is running") && !stopped.stdout.contains("failed to start"), "{}", stopped.all());
    }
    let rendered = resolute::cli::mcp_cmd::render_status(&serde_json::json!({"running":false,"enabled":false,"transports":["unix","websocket"]}));
    assert!(rendered.contains("unix") && rendered.contains("websocket"), "{rendered}");
}

#[test]
fn a_denied_notes_folder_does_not_hide_readable_notes() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("notes-denied-folder");
    let dir = fixture.home().join("notes");
    let notes = resolute::storage::notes::Notes::at(&dir).unwrap();
    notes.create("", "visible", "readable").unwrap();
    notes.create("sealed", "hidden", "kept").unwrap();
    let sealed = dir.join("sealed");
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let bypassed = std::fs::read_dir(&sealed).is_ok();
    let listed = notes.list(resolute::storage::notes::Sort::Name);
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
    if bypassed {
        enforcement::stood_down("unreadable notes folder", Some("this account bypasses directory permissions"), "cargo test --test readable_store_entries_survive_damage_gate as an ordinary account");
        return;
    }
    let listed = listed.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "visible");
    assert!(notes.delete_folder("sealed").is_err());
}
#[path = "common/enforcement.rs"]
mod enforcement;
