mod common;

#[test]
fn session_metadata_requires_its_sequence() {
    let raw = r#"{"session_id":"s_test","state":"running","project_path":"/p","model_id":"test/model","log_version":1}"#;
    assert!(resolute::session::Meta::from_json(raw).is_none());
}

#[test]
fn a_contribution_requires_the_declared_manifest_without_filename_detection() {
    use resolute::contribution::{Header, HeaderError, Kind};
    let fixture = common::Fixture::new("contribution-file");
    for (kind, name) in [(Kind::Skill, "manifest.toml"), (Kind::Mode, "mode.toml"), (Kind::Agent, "agent.toml")] {
        let dir = fixture.home().join(kind.as_str());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), "name = \"test\"\n").unwrap();
        let err = Header::find(&dir, kind).unwrap_err();
        assert!(matches!(err, HeaderError::Missing { .. }), "{err}");
        assert!(err.to_string().contains("Add") && err.to_string().contains("resolute.toml"));
    }
}

#[test]
fn a_todo_file_with_other_field_names_is_refused_without_rewriting_it() {
    let fixture = common::Fixture::new("todo-fields");
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = layout.sessions().join("s_test").join("todo.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let raw = r#"[{"id":"t1","text":"retained","depends_on":[],"status":"pending"}]"#;
    std::fs::write(&path, raw).unwrap();
    let why = resolute::tools::todo::run(&layout, "s_test", serde_json::json!({"action":"read"}).as_object().unwrap()).unwrap_err();
    assert!(why.contains("todo.json") && why.contains("content") && why.contains("dependencies"), "{why}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
    assert!(resolute::tools::todo::still_pending(&layout, "s_test").is_some(), "an unread list was reported as no unfinished work");
}

#[test]
fn todo_input_refuses_second_spellings() {
    let fixture = common::Fixture::new("todo-input");
    let layout = resolute::storage::Layout::at(fixture.home());
    for task in [serde_json::json!({"text":"work"}), serde_json::json!({"task":"work"}), serde_json::json!({"content":"work","depends_on":[]})] {
        let why = resolute::tools::todo::run(&layout, "s_test", serde_json::json!({"action":"create","tasks":[task]}).as_object().unwrap()).unwrap_err();
        assert!(why.contains("content") && why.contains("dependencies"), "{why}");
    }
}

#[test]
fn fresh_stores_create_every_required_column() {
    let fixture = common::Fixture::new("fresh-columns");
    let policy = resolute::storage::perms::Policy::default();
    drop(resolute::storage::automations::Automations::at(fixture.home(), policy).unwrap());
    drop(resolute::storage::schedule::Schedule::at(fixture.home(), policy).unwrap());
    for (file, queries) in [(resolute::storage::stores::AUTOMATIONS_FILE, vec!["SELECT mode, destination FROM automations"]), (resolute::storage::stores::SCHEDULE_FILE, vec!["SELECT location, zone FROM events", "SELECT sent_at FROM reminder_notices"])] {
        let conn = rusqlite::Connection::open(fixture.home().join(file)).unwrap();
        for query in queries { conn.prepare(query).unwrap(); }
    }
}
