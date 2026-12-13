mod common;

use common::{FakeProvider, Fixture, Reply};

fn two_writes(tag: &str) -> (Fixture, String, Vec<u64>) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"first, written by the session\"}"),
        Reply::tool("Write", "{\"path\":\"second.txt\",\"content\":\"second, written by the session\"}"),
        Reply::text("Both written."),
    ]);
    let fixture = Fixture::new(tag);
    std::fs::write(fixture.project().join("first.txt"), "first, as the operator left it").unwrap();
    std::fs::write(fixture.project().join("second.txt"), "second, as the operator left it").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write both files"], "");
    assert!(run.all().contains("Both written."), "the session did not write, so nothing is measured:\n{}", run.all());
    let events = fixture.events();
    let results: Vec<u64> = events
        .iter()
        .filter(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Write")
        .filter_map(|e| e["seq"].as_u64())
        .collect();
    assert_eq!(results.len(), 2, "the session did not make both writes: {events:#?}");
    let session = events[0]["session"].as_str().unwrap().to_string();
    (fixture, session, results)
}

fn read(fixture: &Fixture, name: &str) -> String {
    std::fs::read_to_string(fixture.project().join(name)).unwrap()
}

#[test]
fn the_control_an_untouched_write_is_undone() {
    let (fixture, session, results) = two_writes("undo-untouched");
    let undone = fixture.cli(&["undo", &results[0].to_string(), "--session", &session]);
    assert_eq!(read(&fixture, "first.txt"), "first, as the operator left it", "{}", undone.all());
}

#[test]
fn an_undo_over_a_change_from_outside_the_log_restores_nothing_and_says_why() {
    let (fixture, session, results) = two_writes("undo-outside");
    std::fs::write(fixture.project().join("first.txt"), "first, changed by a background job").unwrap();
    let undone = fixture.cli(&["undo", &results[0].to_string(), "--session", &session]);
    println!("{}", undone.all());
    assert_eq!(
        read(&fixture, "first.txt"),
        "first, changed by a background job",
        "the undo overwrote a change its session's log does not hold, and that change is gone:\n{}",
        undone.all()
    );
    assert!(
        undone.all().contains("first.txt") && undone.all().contains("Nothing was restored"),
        "the refusal does not name the file or say nothing was restored:\n{}",
        undone.all()
    );
}

#[test]
fn the_refusal_says_when_the_file_changed_and_force_overwrites_it_when_asked() {
    let (fixture, session, results) = two_writes("undo-force");
    std::fs::write(fixture.project().join("first.txt"), "first, changed by a background job").unwrap();
    let refused = fixture.cli(&["undo", &results[0].to_string(), "--session", &session]);
    assert!(
        refused.all().contains("--force") && refused.all().contains("last changed at"),
        "the refusal does not say when the file changed or how to overwrite it anyway:\n{}",
        refused.all()
    );
    let forced = fixture.cli(&["undo", &results[0].to_string(), "--session", &session, "--force"]);
    assert!(forced.ok, "the undo the operator forced was refused:\n{}", forced.all());
    assert_ne!(
        read(&fixture, "first.txt"),
        "first, changed by a background job",
        "`--force` restored nothing:\n{}",
        forced.all()
    );
}

#[test]
fn a_cascade_over_a_change_from_outside_the_log_restores_none_of_it() {
    let (fixture, session, results) = two_writes("undo-cascade-outside");
    std::fs::write(fixture.project().join("first.txt"), "first, changed by another session").unwrap();
    let undone = fixture.cli(&["undo", &results[0].to_string(), "--session", &session, "--cascade"]);
    println!("{}", undone.all());
    assert_eq!(read(&fixture, "first.txt"), "first, changed by another session", "{}", undone.all());
    assert_eq!(
        read(&fixture, "second.txt"),
        "second, written by the session",
        "the cascade restored a later write and then stopped at the outside change, leaving the tree half undone:\n{}",
        undone.all()
    );
}

fn written_then_edited_by_the_shell(tag: &str, command: &str, answers: &str) -> (Fixture, String, u64) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"first, written by the session\"}"),
        Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()),
        Reply::text("Both done."),
    ]);
    let fixture = Fixture::new(tag);
    std::fs::write(fixture.project().join("first.txt"), "first, as the operator left it").unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write then edit"], answers);
    assert!(run.all().contains("Both done."), "the session did not run:\n{}", run.all());
    assert_eq!(read(&fixture, "first.txt"), "first, rewritten by the session", "the control failed: the shell edit did not happen:\n{}", run.all());
    let events = fixture.events();
    let write = events
        .iter()
        .find(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Write")
        .and_then(|e| e["seq"].as_u64())
        .expect("the write's result");
    let session = events[0]["session"].as_str().unwrap().to_string();
    (fixture, session, write)
}

#[test]
fn an_undo_of_a_write_a_later_logged_write_changed_again_says_so_and_restores_nothing() {
    let (fixture, session, write) = written_then_edited_by_the_shell("undo-later-logged", "sed -i s/written/rewritten/ first.txt", "");
    let undone = fixture.cli(&["undo", &write.to_string(), "--session", &session]);
    println!("{}", undone.all());
    assert_eq!(
        read(&fixture, "first.txt"),
        "first, rewritten by the session",
        "undoing the first write threw away the later write to the same file without a word:\n{}",
        undone.all()
    );
    assert!(undone.all().contains("--cascade"), "the refusal does not say how to undo both:\n{}", undone.all());
}

#[test]
fn an_undo_over_the_sessions_own_unnamed_shell_write_names_that_call_and_not_an_outsider() {
    let (fixture, session, write) = written_then_edited_by_the_shell("undo-own-shell", "sed -i s/written/rewritten/ $(echo first.txt)", "y\n");
    let undone = fixture.cli(&["undo", &write.to_string(), "--session", &session]);
    println!("{}", undone.all());
    assert_eq!(read(&fixture, "first.txt"), "first, rewritten by the session", "the undo overwrote the shell's edit");
    assert!(
        undone.all().contains("Bash") && !undone.all().contains("background job"),
        "the refusal blames an outsider for a change this session's own shell call made:\n{}",
        undone.all()
    );
}
