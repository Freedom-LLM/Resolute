mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

#[test]
fn undoing_a_write_restores_the_file_and_logs_a_file_restored_read_back_whole() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", r#"{"path":"notes.md","content":"allowed"}"#),
        Reply::text("overwrote notes.md"),
    ]);
    let fixture = Fixture::new("undolog");
    let notes = fixture.project().join("notes.md");
    std::fs::write(&notes, "early").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));

    let said = fixture.cli(&["run", "overwrite the notes"]).all();
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "allowed",
        "the session did not overwrite notes.md: {said}"
    );

    let before = fixture.events();
    let overwrite = before
        .iter()
        .filter(|e| e["type"].as_str() == Some("tool_result"))
        .find(|e| {
            let result = &e["payload"]["result"];
            result["after_hash"].is_string()
                && result["before_hash"].as_str().is_some_and(|h| !h.is_empty())
        })
        .unwrap_or_else(|| panic!("no overwrite tool_result with a before_hash: {before:#?}"));
    let seq = overwrite["seq"].as_u64().expect("a tool_result has a seq");

    let session_id = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .expect("a session directory named s_...");

    let undone = fixture.cli(&["undo", &seq.to_string(), "--session", &session_id]);
    assert!(undone.ok, "undo failed: {}", undone.all());

    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "early",
        "undo did not restore the file to its pre-write bytes: {}",
        undone.all()
    );

    let after = fixture.events();
    let restored = events_of(&after, "file_restored");
    assert_eq!(
        restored.len(),
        1,
        "the file was restored and exactly one file_restored was not logged: {after:#?}"
    );
    let payload = &restored[0]["payload"];
    assert!(
        payload["path"].as_str().is_some_and(|p| p.ends_with("notes.md")),
        "file_restored does not name the file it restored: {payload}"
    );
    assert_eq!(
        payload["restored_from_seq"].as_u64(),
        Some(seq),
        "file_restored does not carry the write seq it undid: {payload}"
    );
    assert!(
        payload["before_hash"].is_string() && payload["after_hash"].is_string(),
        "file_restored dropped the hashes that make the restore auditable: {payload}"
    );
}

#[test]
fn a_file_a_shell_command_overwrote_is_undone_like_any_other_write() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", r#"{"command":"echo replaced > notes.md"}"#),
        Reply::text("overwrote notes.md"),
    ]);
    let fixture = Fixture::new("undoshell");
    let notes = fixture.project().join("notes.md");
    std::fs::write(&notes, "early\n").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));

    let said = fixture.cli(&["run", "overwrite the notes"]).all();
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "replaced\n",
        "the session did not overwrite notes.md: {said}"
    );
    let before = fixture.events();
    let overwrite = before
        .iter()
        .filter(|e| e["type"].as_str() == Some("tool_result"))
        .find(|e| e["payload"]["result"]["files_written"].is_array())
        .unwrap_or_else(|| panic!("the shell write recorded no files_written: {before:#?}"));
    let seq = overwrite["seq"].as_u64().expect("a tool_result has a seq");
    let session_id = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .expect("a session directory named s_...");

    let undone = fixture.cli(&["undo", &seq.to_string(), "--session", &session_id]);
    assert!(undone.ok, "undo failed: {}", undone.all());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "early\n");
    assert_eq!(events_of(&fixture.events(), "file_restored").len(), 1);
}
