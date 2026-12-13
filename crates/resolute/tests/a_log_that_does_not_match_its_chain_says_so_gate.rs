mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_session(tag: &str) -> (Fixture, String) {
    let provider = FakeProvider::start(vec![Reply::text("The first answer."), Reply::text("The second answer.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    std::mem::forget(provider);
    let first = fixture.cli_stdin(&["run", "--no-setup"], "first\n");
    fixture.stop_daemon();
    let id = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .unwrap_or_else(|| panic!("the control failed: no session:\n{}", first.all()));
    (fixture, id)
}

fn edit_an_answer(fixture: &Fixture, id: &str) {
    let path = fixture.home().join("sessions").join(id).join("events.jsonl");
    let body = common::reads::must_read(&path);
    assert!(body.contains("The first answer."), "the control failed: the answer is not in the log to edit");
    std::fs::write(&path, body.replace("The first answer.", "An edited answer.")).unwrap();
}

#[test]
fn the_control_an_untouched_log_says_nothing_about_its_chain() {
    let (fixture, id) = a_session("chain-untouched");
    let shown = fixture.cli(&["log", &id]).all();
    assert!(!shown.contains("does not match its chain"), "an untouched log was said not to match:\n{shown}");
}

#[test]
fn a_log_edited_since_it_was_written_says_so_when_it_is_shown() {
    let (fixture, id) = a_session("chain-log");
    edit_an_answer(&fixture, &id);
    let shown = fixture.cli(&["log", &id]).all();
    assert!(shown.contains("An edited answer."), "the control failed: the edit is not what `log` read:\n{shown}");
    assert!(
        shown.contains("does not match its chain"),
        "`resolute log` showed an edited event as written, with nothing said:\n{shown}"
    );
}

#[test]
fn an_edited_log_is_refused_before_any_resume_write() {
    let (fixture, id) = a_session("chain-resume");
    edit_an_answer(&fixture, &id);
    let events = fixture.home().join("sessions").join(&id).join("events.jsonl");
    let before = std::fs::read(&events).unwrap();
    let chain = events.with_file_name("events.chain");
    let before_chain = std::fs::read(&chain).unwrap();
    let resumed = fixture.cli_stdin(&["resume", &id, "--no-setup"], "second\n");
    let said = resumed.all();
    assert!(!resumed.ok && said.contains("Resume refused") && said.contains("does not match the chain") && said.contains("Manual:"), "an edited log was not refused with a recovery procedure:\n{said}");
    assert_eq!(std::fs::read(&events).unwrap(), before, "a refused resume changed the edited log");
    assert_eq!(std::fs::read(&chain).unwrap(), before_chain, "a refused resume signed the edited log");
}

#[test]
fn a_removed_chain_is_not_recreated_by_resume() {
    let (fixture, id) = a_session("chain-removed");
    let before = fixture.cli(&["sessions", "verify", &id]);
    assert!(before.ok, "the control failed: the session did not verify before its chain was removed:\n{}", before.all());
    let events = fixture.home().join("sessions").join(&id).join("events.jsonl");
    let before_log = std::fs::read(&events).unwrap();
    let chain = events.with_file_name("events.chain");
    std::fs::remove_file(&chain).unwrap();
    let resumed = fixture.cli_stdin(&["resume", &id, "--no-setup"], "second\n");
    let said = resumed.all();
    assert!(!resumed.ok && said.contains("no chain") && said.contains("Manual:"), "a session whose chain was removed was not refused:\n{said}");
    assert!(!chain.exists(), "resume silently created a new chain for unverified history");
    assert_eq!(std::fs::read(&events).unwrap(), before_log, "resume changed an unverified log");
    let verified = fixture.cli(&["sessions", "verify", &id]);
    assert!(!verified.ok && verified.all().contains("no chain"), "a log whose chain was removed verifies:\n{}", verified.all());
}
