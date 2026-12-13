mod common;
use resolute::backup::*;
use std::path::PathBuf;

const PASSWORD: &str = "correct horse battery";

fn a_project_a_session_ran_in(fixture: &common::Fixture) -> PathBuf {
    let project = fixture.root.join("worked-in");
    std::fs::create_dir_all(project.join(".resolute")).unwrap();
    std::fs::write(project.join(".resolute/project.toml"), "[project]\nname = \"worked-in\"\nsummary = \"a ledger\"\n").unwrap();
    let project = std::fs::canonicalize(&project).unwrap();
    let session = fixture.home().join("sessions/s_worked");
    std::fs::create_dir_all(&session).unwrap();
    let event = serde_json::json!({"seq": 1, "ts": resolute::events::clock::now_iso8601(), "session": "s_worked", "type": "session_start", "payload": {"project_path": project, "model_id": "test/model", "config_snapshot": {}, "pid": 1}});
    std::fs::write(session.join("events.jsonl"), format!("{event}\n")).unwrap();
    std::fs::write(fixture.home().join("record"), b"saved bytes").unwrap();
    project
}

fn listed(fixture: &common::Fixture) -> Vec<String> {
    let run = fixture.cli(&["project", "list", "--json"]);
    let rows: serde_json::Value = serde_json::from_str(&run.stdout).unwrap_or_else(|err| panic!("project list --json is not JSON: {err}: {}", run.all()));
    rows["projects"].as_array().into_iter().flatten().filter_map(|row| row["path"].as_str().map(str::to_string)).collect()
}

fn a_root_that_only_listed_its_projects(tag: &str) -> common::Fixture {
    let fresh = common::Fixture::new(tag);
    assert!(fresh.cli(&["project", "list"]).ok, "the control failed: `project list` on a fresh data root failed");
    let held: Vec<String> = common::reads::absent_or_list(&fresh.home()).into_iter().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    assert!(held.iter().any(|name| name == "projects.json"), "the control failed: `project list` wrote no list of projects, so this root is empty and the gate measures nothing: {held:?}");
    fresh
}

fn a_snapshot_with_sessions_and_no_list(tag: &str) -> (common::Fixture, PathBuf, String, PathBuf) {
    let source = common::Fixture::new(tag);
    let data = source.home();
    resolute::daemon::credentials::set_the_password(&data, PASSWORD).unwrap();
    let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: source.root.join("copies"), max_size: None };
    initialize_backup_folder(&data, &plan.folder, PASSWORD, "this machine").unwrap();
    resolute::daemon::backups::configure_operator_backup(&data, &plan, PASSWORD, "this machine").unwrap();
    let project = a_project_a_session_ran_in(&source);
    let made = source.cli(&["backup", "now"]);
    assert!(made.ok, "{}", made.all());
    assert!(!data.join("projects.json").exists(), "the control failed: the snapshot holds a list of projects, so it does not show a list being given after the restore");
    let snapshot = source.cli(&["backup", "list"]).stdout.trim().to_string();
    assert!(!snapshot.is_empty(), "the control failed: no snapshot was listed");
    let folder = plan.folder.clone();
    (source, folder, snapshot, project)
}

#[test]
fn a_restore_goes_into_a_root_that_only_listed_its_projects_and_the_snapshot_gives_its_own_ids() {
    let (_source, folder, snapshot, project) = a_snapshot_with_sessions_and_no_list("bookkeeping-restore-source");
    let fresh = a_root_that_only_listed_its_projects("bookkeeping-restore-into");
    let restored = fresh.cli_stdin(&["backup", "restore", &snapshot, "--folder", folder.to_str().unwrap()], &format!("{PASSWORD}\n"));
    assert!(restored.ok, "a data root holding only the list `project list` wrote was refused as not empty: {}", restored.all());
    assert_eq!(common::reads::must_read_bytes(&fresh.home().join("record")), b"saved bytes".to_vec(), "the snapshot's files are not there after the restore");
    assert!(listed(&fresh).contains(&project.display().to_string()), "after the restore the project the snapshot's session ran in is not listed: the empty list written before the restore was kept, so the snapshot's projects were never given their ids");
}

#[test]
fn a_restore_into_a_root_a_daemon_ran_in_is_still_refused() {
    let (_source, folder, snapshot, _project) = a_snapshot_with_sessions_and_no_list("bookkeeping-daemon-source");
    let used = common::Fixture::new("bookkeeping-daemon-into");
    let daemon = used.start_daemon();
    used.stop_daemon();
    drop(daemon);
    let refused = used.cli_stdin(&["backup", "restore", &snapshot, "--folder", folder.to_str().unwrap()], &format!("{PASSWORD}\n"));
    assert!(!refused.ok && refused.all().contains("empty destination"), "a data root a daemon ran in was restored over: {}", refused.all());
    assert!(!used.home().join("record").exists(), "a refused restore wrote the snapshot's files");
}

#[test]
fn an_import_goes_into_a_root_that_only_listed_its_projects_and_the_archive_gives_its_own_ids() {
    let source = common::Fixture::new("bookkeeping-import-source");
    let project = a_project_a_session_ran_in(&source);
    let archive = source.root.join("moved.tar.gz");
    let exported = source.cli(&["export", archive.to_str().unwrap()]);
    assert!(exported.ok, "{}", exported.all());
    let fresh = a_root_that_only_listed_its_projects("bookkeeping-import-into");
    let imported = fresh.cli_stdin(&["import", archive.to_str().unwrap(), "--into", fresh.home().to_str().unwrap()], "");
    assert!(imported.ok, "a data root holding only the list `project list` wrote was refused as not empty: {}", imported.all());
    assert_eq!(common::reads::must_read_bytes(&fresh.home().join("record")), b"saved bytes".to_vec(), "the archive's files are not there after the import");
    let aside: Vec<String> = [&fresh.root, &fresh.home()].iter().flat_map(|folder| common::reads::absent_or_list(folder)).map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.contains("before-import") || name.contains("set-aside")).collect();
    assert!(aside.is_empty(), "the import left a set-aside copy of a root that held only bookkeeping: {aside:?}");
    assert!(listed(&fresh).contains(&project.display().to_string()), "after the import the project the archive's session ran in is not listed");
}

#[test]
fn a_list_left_set_aside_in_a_data_root_does_not_travel_in_its_archive() {
    let source = common::Fixture::new("bookkeeping-leftover-source");
    a_project_a_session_ran_in(&source);
    let leftover = source.home().join(".projects-set-aside-for-a-restore");
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("projects.json"), "{\"projects\":[]}").unwrap();
    let archive = source.root.join("moved.tar.gz");
    let exported = source.cli(&["export", archive.to_str().unwrap()]);
    assert!(exported.ok, "the control failed: the archive was not made: {}", exported.all());
    let empty = common::Fixture::new("bookkeeping-leftover-into");
    let into = empty.root.join("new-home");
    let imported = empty.cli_stdin(&["import", archive.to_str().unwrap(), "--into", into.to_str().unwrap()], "");
    assert!(imported.ok, "the control failed: the import into a new folder did not finish: {}", imported.all());
    assert_eq!(common::reads::must_read_bytes(&into.join("record")), b"saved bytes".to_vec(), "the control failed: the archive's files are not there after the import");
    assert!(!into.join(".projects-set-aside-for-a-restore").exists(), "a list left set aside by an earlier restore traveled in the archive and came back with the import");
}

#[test]
fn a_root_holding_a_pasted_text_beside_its_list_of_projects_is_not_empty_for_a_restore_or_an_import() {
    let (_source, folder, snapshot, _project) = a_snapshot_with_sessions_and_no_list("bookkeeping-pastes-source");
    let fresh = a_root_that_only_listed_its_projects("bookkeeping-pastes-into");
    std::fs::create_dir_all(fresh.home().join("pastes")).unwrap();
    std::fs::write(fresh.home().join("pastes").join("paste_1.txt"), "text the operator pasted").unwrap();
    let refused = fresh.cli_stdin(&["backup", "restore", &snapshot, "--folder", folder.to_str().unwrap()], &format!("{PASSWORD}\n"));
    assert!(!refused.ok && refused.all().contains("empty destination"), "a data root holding a pasted text was restored over: {}", refused.all());
    assert!(!fresh.home().join("record").exists(), "a refused restore wrote the snapshot's files");
    assert!(fresh.home().join("pastes").join("paste_1.txt").exists(), "the pasted text was moved or deleted");
    assert!(fresh.home().join("projects.json").exists(), "a refused restore set the list of projects aside");
    let source = common::Fixture::new("bookkeeping-pastes-import-source");
    a_project_a_session_ran_in(&source);
    let archive = source.root.join("moved.tar.gz");
    assert!(source.cli(&["export", archive.to_str().unwrap()]).ok, "the control failed: the archive was not made");
    let refused = fresh.cli_stdin(&["import", archive.to_str().unwrap(), "--into", fresh.home().to_str().unwrap()], "");
    assert!(!refused.ok, "an import went into a data root holding a pasted text without --force: {}", refused.all());
    assert!(fresh.home().join("pastes").join("paste_1.txt").exists(), "a refused import moved the pasted text");
}

#[test]
fn a_restore_does_not_need_the_folder_holding_the_data_root_to_be_writable() {
    use std::os::unix::fs::PermissionsExt;
    let (_source, folder, snapshot, project) = a_snapshot_with_sessions_and_no_list("bookkeeping-parent-source");
    let fresh = a_root_that_only_listed_its_projects("bookkeeping-parent-into");
    std::fs::set_permissions(&fresh.root, std::fs::Permissions::from_mode(0o500)).unwrap();
    let restored = fresh.cli_stdin(&["backup", "restore", &snapshot, "--folder", folder.to_str().unwrap()], &format!("{PASSWORD}\n"));
    std::fs::set_permissions(&fresh.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(restored.ok, "a restore into a data root holding only its list was refused because the folder holding the data root is not writable: {}", restored.all());
    assert!(listed(&fresh).contains(&project.display().to_string()), "after the restore the snapshot's project is not listed");
}
