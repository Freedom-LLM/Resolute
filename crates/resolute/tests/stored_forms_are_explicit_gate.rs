mod common;

#[test]
fn an_unrelated_log_is_refused_with_a_remedy() {
    let fixture = common::Fixture::new("log-marker");
    let path = fixture.home().join("daemon.log");
    std::fs::write(&path, "operator notes\n").unwrap();
    let error = resolute::daemon::pidfile::check_path(&path, "daemon.log_path").expect_err("unmarked log was accepted").to_string();
    assert!(error.contains("move") && error.contains("daemon.log_path"), "{error}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "operator notes\n");
}

#[test]
fn an_email_agent_configuration_is_refused() {
    let fixture = common::Fixture::new("mail-schema");
    fixture.write_config("[agent_email]\naddress = \"agent@example.test\"\n");
    let said = fixture.cli(&["config", "check"]).all();
    assert!(said.contains("agent_email_") && said.contains("secrets.toml"), "{said}");
}

#[test]
fn a_session_without_a_format_version_is_not_current_metadata() {
    let raw = r#"{"session_id":"s_example","state":"running","project_path":"/p","model_id":"test/model","last_seq":0}"#;
    assert!(resolute::session::Meta::from_json(raw).is_none());
}

#[test]
fn a_task_deadline_requires_the_stored_numeric_form() {
    let raw = r#"{"task_id":"t_example","assigner":"operator","assignee":"scout","deadline":"2126-07-18T17:00:00Z"}"#;
    assert!(resolute::agents::tasks::TaskRecord::from_json(raw).is_none());
}

#[test]
fn a_drawer_without_its_path_key_is_refused() {
    use resolute::{context::cabinet::{Cabinet, Which}, storage::{Layout, perms::Policy}};
    let fixture = common::Fixture::new("drawer-key");
    let layout = Layout::at(fixture.home());
    let result = Cabinet::open(&layout, Which::Project("project".into()), Policy::default());
    let said = result.err().expect("a drawer without a path key opened").to_string();
    assert!(said.contains("move") || said.contains("Move"), "{said}");
}

#[test]
fn an_additive_prompt_database_migrates_without_losing_its_format() {
    let fixture = common::Fixture::new("prompt-schema");
    let path = fixture.home().join("prompts.db");
    drop(resolute::storage::prompts::Library::open_at(&path, resolute::storage::perms::Policy::default()).unwrap());
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version = 1;").unwrap();
    drop(conn);
    assert!(resolute::storage::prompts::Library::open_at(&path, resolute::storage::perms::Policy::default()).is_ok());
    let conn = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(conn.query_row("SELECT version FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), resolute::storage::prompts::SCHEMA_VERSION);
}

#[test]
fn a_permission_frame_must_carry_its_whole_question() {
    let raw = r#"{"type":"perm.request","session_id":"s_example","call_id":"c_example","tool":"Write","summary":"write a","classification":"write","sandbox":"workspace","grant_scope":"a","facts":[],"details":[],"kind":"single","heading":"","confirm":false}"#;
    assert!(resolute::daemon::protocol::ServerMessage::parse(raw).is_err(), "a question with no whole text was accepted");
}

#[test]
fn a_prompt_database_at_an_unsupported_location_is_not_moved() {
    let fixture = common::Fixture::new("prompt-location");
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = layout.prompts_db_at_home_root();
    drop(resolute::storage::prompts::Library::open_at(&path, resolute::storage::perms::Policy::default()).unwrap());
    assert!(resolute::storage::prompts::Library::open(&layout, resolute::storage::perms::Policy::default()).is_err());
    assert!(path.exists());
}

#[test]
fn an_automation_database_requires_the_current_schema() {
    let fixture = common::Fixture::new("automation-schema");
    drop(resolute::storage::automations::Automations::at(fixture.home(), resolute::storage::perms::Policy::default()).unwrap());
    let path = fixture.home().join(resolute::storage::stores::AUTOMATIONS_FILE);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version = 1;").unwrap();
    drop(conn);
    assert!(resolute::storage::automations::Automations::at(fixture.home(), resolute::storage::perms::Policy::default()).is_err());
}

#[test]
fn a_project_memory_directory_is_never_renamed_on_read() {
    let fixture = common::Fixture::new("memory-location");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = "/home/user/My-Project";
    let unkeyed = layout.memory().join("home-user-my-project");
    std::fs::create_dir_all(&unkeyed).unwrap();
    std::fs::write(unkeyed.join("MEMORY.md"), "retained").unwrap();
    let _ = resolute::memory::project_dir(&layout, project);
    assert!(unkeyed.exists(), "reading memory moved an unsupported directory");
    assert!(!layout.memory().join(resolute::memory::legacy_project_path_key(project)).exists());
}

#[test]
fn a_run_does_not_accept_a_switch_that_changes_nothing() {
    assert!(resolute::cli::run::parse(&["--new", "task"]).is_err());
}

#[test]
fn a_schedule_missing_columns_is_not_upgraded_on_open() {
    let fixture = common::Fixture::new("schedule-shape");
    drop(resolute::storage::schedule::Schedule::at(fixture.home(), resolute::storage::perms::Policy::default()).unwrap());
    let path = fixture.home().join(resolute::storage::stores::SCHEDULE_FILE);
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute("ALTER TABLE events DROP COLUMN location", []).unwrap();
    drop(conn);
    assert!(resolute::storage::schedule::Schedule::at(fixture.home(), resolute::storage::perms::Policy::default()).is_err());
}

#[test]
fn the_configuration_check_does_not_rename_keys() {
    let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/update/config_check.rs")).unwrap();
    assert!(!source.contains("pub fn apply_rename"));
}

#[test]
fn resuming_an_unversioned_metadata_file_is_refused() {
    let fixture = common::Fixture::new("resume-format");
    let layout = resolute::storage::Layout::at(fixture.home());
    let session = resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, "/project", "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
    let id = session.id().to_string();
    drop(session);
    let path = layout.session_meta(&id);
    let mut meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    meta.as_object_mut().unwrap().remove("log_version");
    std::fs::write(&path, meta.to_string()).unwrap();
    assert!(resolute::session::live::LiveSession::resume(&layout, resolute::storage::perms::Policy::default(), 4096, &id).is_err());
}

#[test]
fn a_store_with_no_format_version_is_refused() {
    let fixture = common::Fixture::new("store-version");
    let path = fixture.home().join("prompts.db");
    drop(resolute::storage::prompts::Library::open_at(&path, resolute::storage::perms::Policy::default()).unwrap());
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute("INSERT INTO prompts (name, category, body, created_at, updated_at) VALUES ('kept', '', 'data', 1, 1)", []).unwrap();
    conn.execute("DELETE FROM schema_version", []).unwrap();
    drop(conn);
    assert!(resolute::storage::prompts::Library::open_at(&path, resolute::storage::perms::Policy::default()).is_err());
}

#[test]
fn the_model_timeout_is_only_read_from_its_declared_key() {
    let fixture = common::Fixture::new("timeout-key");
    fixture.write_config("[model]\nmodel_timeout_sec = 1\n");
    assert!(resolute::config::load_for_the_daemon(&fixture.home()).is_err());
}

#[test]
fn a_hook_requires_its_declared_position_name() {
    let fixture = common::Fixture::new("hook-position");
    fixture.write_config("[hooks.custom]\nprobe = { event = \"pre_tool_use\", command = \"true\", scope = \"project\" }\n");
    assert!(resolute::config::load_for_the_daemon(&fixture.home()).is_err(), "an undeclared hook position was accepted");
}

#[test]
fn a_settings_notice_requires_its_keys() {
    assert!(resolute::daemon::protocol::ServerMessage::parse(r#"{"type":"settings.changed"}"#).is_err());
}

#[test]
fn a_reminder_carries_an_explicit_snooze_choice() {
    let raw = r#"{"type":"reminder","event_id":1,"title":"meeting","location":"desk","fires_at":10,"starts_at":20}"#;
    assert!(resolute::daemon::protocol::ServerMessage::parse(raw).is_err());
}

#[test]
fn listing_an_unversioned_session_reports_the_refusal() {
    let fixture = common::Fixture::new("list-format");
    let layout = resolute::storage::Layout::at(fixture.home());
    let session = resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, "/project", "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
    let id = session.id().to_string();
    drop(session);
    let path = layout.session_meta(&id);
    let mut meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    meta.as_object_mut().unwrap().remove("log_version");
    std::fs::write(&path, meta.to_string()).unwrap();
    let (rows, unread) = resolute::cli::sessions_cmd::scan_and_unread(&layout);
    assert!(rows.is_empty() && unread.iter().any(|why| why.contains("move") && why.contains(&id)), "{} readable, unread: {unread:?}", rows.len());
}
