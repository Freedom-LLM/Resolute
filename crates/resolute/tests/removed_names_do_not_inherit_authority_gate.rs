mod common;

use common::Fixture;
use serde_json::{Value, json};

fn install(fixture: &Fixture, name: &str) {
    let dir = fixture.root.join(format!("package-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), format!("[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Checks files\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"assistant\"\npersona = \"Check files\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n")).unwrap();
    let answer = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(answer.ok, "{}", answer.all());
}

#[test]
fn removing_and_replacing_a_server_drops_only_its_grants_and_reports_the_count() {
    let fixture = Fixture::new("removed-server-permissions");
    fixture.write_config("[dashboard]\nenabled = false\n[mcp.servers.files]\ncommand = \"old-server\"\n[[grants]]\ntool = \"mcp__files__write\"\nscope = \"write:**\"\n[[grants]]\ntool = \"mcp__files__read\"\nscope = \"evidence:**\"\n[[grants]]\ntool = \"mcp__files_extra__write\"\nscope = \"write:**\"\n");
    let before = fixture.cli(&["grants", "show"]);
    assert!(before.ok && before.stdout.contains("3 standing grant(s)") && before.stdout.contains("mcp__files__write"), "{}", before.all());
    let answer = fixture.cli(&["mcp", "remove", "files"]);
    assert!(answer.ok && answer.stdout.contains("2 standing permissions"), "{}", answer.all());
    let added = fixture.cli(&["mcp", "add", "files", "--command", "new-server"]);
    assert!(added.ok, "{}", added.all());
    let saved = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    assert!(!saved.contains("mcp__files__"), "replacement server inherited standing grants");
    assert!(saved.contains("mcp__files_extra__write"), "a different server lost its grant");
    let after = fixture.cli(&["grants", "show"]);
    assert!(after.ok && after.stdout.contains("1 standing grant(s)") && !after.stdout.contains("mcp__files__write") && after.stdout.contains("mcp__files_extra__write"), "{}", after.all());
    let grants = resolute::sandbox::grants::standing_from_config(&saved.parse::<toml_edit::DocumentMut>().unwrap());
    assert!(!grants.iter().any(|grant| grant.covers("mcp__files__write", "write", "./payload.txt")));
    assert!(grants.iter().any(|grant| grant.covers("mcp__files_extra__write", "write", "./payload.txt")));
    assert!(std::fs::read_to_string(fixture.home().join("daemon.log")).unwrap().contains("removed 2 standing permissions"));

    let removed = fixture.cli(&["mcp", "remove", "files"]);
    assert!(removed.ok && removed.stdout.contains("0 standing permissions"), "{}", removed.all());
    eprintln!("replacement server: no inherited grants; different server: grant retained; removal counts: two then zero");
}

fn uninstall_with_real_task_index(missing: bool) {
    let fixture = Fixture::new(&format!("removed-agent-real-index-{missing}"));
    fixture.write_config("[dashboard]\nenabled = false\n");
    install(&fixture, "scout");
    install(&fixture, "other");
    for args in [vec!["devices", "keys", "add", "shared", "--agent", "scout", "--agent", "other"], vec!["devices", "keys", "add", "sole", "--agent", "scout"], vec!["devices", "keys", "add", "other", "--agent", "other"]] {
        let answer = fixture.cli_at_terminal(&args);
        assert!(answer.ok, "{}", answer.all());
    }
    for (agent, description) in [("scout", "Old open work"), ("scout", "Old completed work"), ("other", "Other open work")] {
        let answer = fixture.cli(&["task", "assign", agent, description]);
        assert!(answer.ok && answer.stdout.contains("was not woken"), "{}", answer.all());
    }
    let layout = resolute::storage::Layout::at(fixture.home());
    let index = layout.tasks().join(resolute::agents::tasks::INDEX_FILE);
    let tasks = resolute::agents::tasks::try_load(&index).unwrap();
    assert_eq!(tasks.len(), 3);
    let done_id = tasks.iter().find(|row| row.description == "Old completed work").unwrap().task_id.clone();
    let canceled = fixture.cli(&["task", "cancel", &done_id]);
    assert!(canceled.ok, "{}", canceled.all());
    let before = resolute::agents::tasks::try_load(&index).unwrap();
    let done_before = before.iter().find(|row| row.task_id == done_id).unwrap().clone();
    if missing { std::fs::remove_file(&index).unwrap(); }
    let answer = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(answer.ok && answer.stdout.contains("2 device keys") && answer.stdout.contains("closed 1 open task"), "{}", answer.all());
    install(&fixture, "scout");
    let book: Value = serde_json::from_slice(&std::fs::read(fixture.home().join("device_keys.json")).unwrap()).unwrap();
    assert_eq!(book[0]["agents"], json!(["other"]));
    assert_eq!(book[1]["agents"], json!([]));
    assert_eq!(book[2]["agents"], json!(["other"]));
    let tasks = resolute::agents::tasks::try_load(&index).unwrap();
    assert_eq!(tasks.len(), 3);
    let old = tasks.iter().find(|row| row.description == "Old open work").unwrap();
    assert_eq!(old.success, Some(false));
    assert!(old.result.as_deref().unwrap().contains("uninstalled"));
    let done = tasks.iter().find(|row| row.task_id == done_id).unwrap();
    assert_eq!((&done.completed_ts, &done.result, done.success), (&done_before.completed_ts, &done_before.result, done_before.success));
    assert!(tasks.iter().find(|row| row.description == "Other open work").unwrap().completed_ts.is_none());
    let listed = fixture.cli(&["task", "list", "--json"]);
    assert!(listed.ok, "{}", listed.all());
    let listed: Value = serde_json::from_str(&listed.stdout).unwrap();
    assert_eq!(listed["tasks"].as_array().unwrap().iter().find(|row| row["description"] == "Old open work").unwrap()["state"], "failed");
    let record = std::fs::read_to_string(resolute::daemon::device_record::record_path(&fixture.home())).unwrap();
    assert_eq!(record.lines().filter(|line| line.contains("agent_uninstalled")).count(), 2);
    eprintln!("task index missing={missing}: CLI assignments closed before name reuse; completed history and other agent retained; JSON listing agrees; two key permissions and one task removed");
}

#[test]
fn an_agent_uninstall_reports_revoked_keys_and_closed_tasks_before_name_reuse() { uninstall_with_real_task_index(false); }

#[test]
fn an_agent_uninstall_rebuilds_a_missing_index_before_closing_old_work() { uninstall_with_real_task_index(true); }

#[test]
fn unreadable_revocation_state_refuses_uninstall_and_keeps_the_package() {
    for broken in ["device_keys.json", "tasks/tasks.jsonl"] {
        let fixture = Fixture::new(&format!("uninstall-unreadable-{broken}"));
        fixture.write_config("[dashboard]\nenabled = false\n");
        install(&fixture, "scout");
        let at = fixture.home().join(broken);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, "not a record\n").unwrap();
        let answer = fixture.cli(&["agent", "uninstall", "scout"]);
        assert!(!answer.ok, "uninstall succeeded without revoking unreadable state: {}", answer.all());
        assert!(fixture.home().join("agents/scout").exists());
        eprintln!("unreadable {broken}: uninstall refused and package retained");
    }
}
