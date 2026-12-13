mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn install_mode(fixture: &Fixture, name: &str, policy: &str) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n\
             [policy]\nenforce_gates = []\n{policy}"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn retry_after_a_failed_write(tag: &str, mode: Option<&str>) -> (bool, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"adir\",\"content\":\"x\"}"),
        Reply::tool("Write", "{\"path\":\"adir\",\"content\":\"y\"}"),
        Reply::text("Both attempts are done."),
    ]);
    let fixture = Fixture::new(tag);
    std::fs::create_dir_all(fixture.project().join("adir")).unwrap();
    let default_mode = match mode {
        Some(policy) => {
            install_mode(&fixture, "careful", policy);
            "default_mode = \"careful\"\n"
        }
        None => "",
    };
    fixture.write_config(&format!(
        "{default_mode}[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "write the file twice"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    let writes: Vec<String> = results
        .iter()
        .filter(|e| e["payload"]["tool"] == "Write")
        .map(|e| e.to_string())
        .collect();
    assert_eq!(writes.len(), 2, "two writes were not both answered: {events:#?}");
    assert!(
        writes[0].contains("\"success\":false"),
        "the first write did not fail, so nothing here tests recovery: {}",
        writes[0]
    );
    (writes[1].contains("locked"), writes[1].clone())
}

#[test]
fn a_session_with_no_mode_is_not_put_through_recovery() {
    let (locked, second) = retry_after_a_failed_write("recovery-modeless", None);
    assert!(
        !locked,
        "a session with no mode locked the retry of a failed write, and nothing ever \
         told it how to unlock: {second}"
    );
}

#[test]
fn a_mode_that_turns_recovery_off_is_not_put_through_it() {
    let (locked, second) =
        retry_after_a_failed_write("recovery-off", Some("failure_recovery = false\n"));
    assert!(!locked, "a mode that declares failure_recovery = false was locked anyway: {second}");
}

#[test]
fn control_a_mode_that_leaves_recovery_on_locks_the_retry() {
    let (locked, second) = retry_after_a_failed_write("recovery-on", Some(""));
    assert!(
        locked,
        "a mode with recovery on did not lock the retry, so the two gates above say \
         nothing: {second}"
    );
}

fn child_retry_after_a_failed_write(tag: &str, policy: &str) -> (bool, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"write the file\",\"mode\":\"careful\"}"),
        Reply::tool("Write", "{\"path\":\"adir\",\"content\":\"x\"}"),
        Reply::tool("Write", "{\"path\":\"adir\",\"content\":\"y\"}"),
        Reply::text("REPORT: both attempts are done."),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    std::fs::create_dir_all(fixture.project().join("adir")).unwrap();
    install_mode(&fixture, "careful", policy);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "delegate the write"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    let mut writes = Vec::new();
    for entry in common::reads::absent_or_list(&fixture.home().join("sessions")) {
        let log = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        for line in log.lines().filter(|l| l.contains("\"tool_result\"") && l.contains("\"Write\"")) {
            writes.push(line.to_string());
        }
    }
    assert_eq!(writes.len(), 2, "the child did not answer both writes: {writes:#?}");
    assert!(
        writes[0].contains("\"success\":false"),
        "the child's first write did not fail, so nothing here tests recovery: {}",
        writes[0]
    );
    (writes[1].contains("locked"), writes[1].clone())
}

#[test]
fn a_child_under_a_mode_that_turns_recovery_off_is_not_put_through_it() {
    let (locked, second) =
        child_retry_after_a_failed_write("child-recovery-off", "failure_recovery = false\n");
    assert!(!locked, "a child whose mode turns recovery off was locked anyway: {second}");
}

#[test]
fn control_a_child_under_a_mode_that_leaves_recovery_on_locks_the_retry() {
    let (locked, second) = child_retry_after_a_failed_write("child-recovery-on", "");
    assert!(locked, "a child with recovery on did not lock the retry, so the gate above says nothing: {second}");
}
