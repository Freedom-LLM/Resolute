mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

const ASKED: &str = "Read the file note.txt in this folder and tell me the word";

fn home_configured_with_key(fixture: &Fixture, provider: &FakeProvider, api_key: &str) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"{api_key}\"\n",
        provider.base_url()
    ));
}

fn a_run_in_its_own_folder(fixture: &Fixture, folder: &str, task: Option<&str>, piped: &str) -> std::path::PathBuf {
    let place = fixture.root.join(folder);
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join("note.txt"), "tangerine\n").unwrap();
    let mut args = vec!["run", "--no-setup", "--answers-on-stdin"];
    args.extend(task);
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "60", common::BIN])
            .args(&args)
            .current_dir(&place)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = held.typed_output(piped).unwrap();
    assert_ne!(out.status.code(), Some(124), "the control failed: the run did not end:\n{}", String::from_utf8_lossy(&out.stderr));
    place
}

fn the_session_asked(fixture: &Fixture, asked: &str) -> String {
    let events = fixture.events();
    let first = events
        .iter()
        .find(|event| event["type"] == "user_msg" && event["payload"]["content"].as_str().is_some_and(|said| said.starts_with(asked)))
        .unwrap_or_else(|| panic!("the control failed: no session recorded the words it was asked with: {asked}"));
    first["session"].as_str().unwrap().to_string()
}

fn listed_by_the_terminal(fixture: &Fixture, id: &str) -> Value {
    let run = fixture.cli(&["sessions", "--json", "--all"]);
    let document: Value = serde_json::from_str(&run.stdout).unwrap_or_else(|_| panic!("`resolute sessions --json` printed no document:\n{}", run.all()));
    document["sessions"].as_array().and_then(|rows| rows.iter().find(|row| row["id"] == id)).cloned().unwrap_or_else(|| panic!("session {id} is not listed: {document}"))
}

fn listed_for_the_dashboard(fixture: &Fixture, id: &str) -> Option<String> {
    let layout = resolute::storage::Layout::at(fixture.home());
    let (rows, unread) = resolute::daemon::sessionctl::scanned_rows(&layout);
    let row = rows.into_iter().find(|row| row.id == id).unwrap_or_else(|| panic!("session {id} is not in the dashboard's rows; unread: {unread:?}"));
    row.first_words
}

fn named_after_its_folder_is_gone(tag: &str, task: Option<&str>, piped: &str) -> (String, Value, Option<String>) {
    let provider = FakeProvider::start(vec![Reply::text("It holds tangerine.")]);
    let fixture = Fixture::new(tag);
    home_configured_with_key(&fixture, &provider, "test-key");
    let place = a_run_in_its_own_folder(&fixture, "drive", task, piped);
    let id = the_session_asked(&fixture, ASKED);
    let kept = listed_by_the_terminal(&fixture, &id);
    assert!(kept["first_words"].as_str().is_some_and(|words| words.starts_with("Read the file")), "the control failed: the session is not named by its first words while its folder is there: {kept}");
    std::fs::remove_dir_all(&place).unwrap();
    let terminal = listed_by_the_terminal(&fixture, &id);
    let dashboard = listed_for_the_dashboard(&fixture, &id);
    fixture.stop_daemon();
    (id, terminal, dashboard)
}

fn assert_named_by_what_it_was_asked(how: &str, terminal: &Value, dashboard: Option<&str>) {
    assert!(
        terminal["first_words"].as_str().is_some_and(|words| words.starts_with("Read the file note.txt")),
        "a session started by {how} lost its name once the folder it ran in was removed, so the list shows its start time: {terminal}"
    );
    assert!(
        dashboard.is_some_and(|words| words.starts_with("Read the file note.txt")),
        "the dashboard rail names a session started by {how} by its start time once the folder it ran in was removed: {dashboard:?}"
    );
}

#[test]
fn a_piped_run_whose_folder_was_removed_is_still_named_by_its_first_words() {
    let (_, terminal, dashboard) = named_after_its_folder_is_gone("piped-run-named", None, &format!("{ASKED}\n"));
    assert_named_by_what_it_was_asked("a piped prompt", &terminal, dashboard.as_deref());
}

#[test]
fn a_run_given_its_task_whose_folder_was_removed_is_still_named_by_its_first_words() {
    let (_, terminal, dashboard) = named_after_its_folder_is_gone("task-run-named", Some(ASKED), "");
    assert_named_by_what_it_was_asked("a task argument", &terminal, dashboard.as_deref());
}

#[test]
fn the_name_of_a_session_whose_folder_was_removed_is_redacted_by_the_home_configuration() {
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    let fixture = Fixture::new("gone-folder-redacted");
    home_configured_with_key(&fixture, &provider, "test-key");
    let phrase: String = ["orchard", "glass", "pebble", "lantern"].concat();
    let place = a_run_in_its_own_folder(&fixture, "drive", None, &format!("Read the file {phrase} please\n"));
    let id = the_session_asked(&fixture, "Read the file");
    fixture.stop_daemon();
    std::fs::remove_dir_all(&place).unwrap();
    home_configured_with_key(&fixture, &provider, &phrase);
    let terminal = listed_by_the_terminal(&fixture, &id);
    let dashboard = listed_for_the_dashboard(&fixture, &id);
    fixture.stop_daemon();
    for (where_, words) in [("terminal", terminal["first_words"].as_str().map(str::to_string)), ("dashboard", dashboard)] {
        let words = words.unwrap_or_else(|| panic!("the control failed: the {where_} list did not name the session at all"));
        assert!(words.starts_with("Read the file"), "the control failed: the {where_} name is not the first words: {words}");
        assert!(words.chars().count() < 48, "the control failed: the {where_} name was cut, so it cannot show whether the value is redacted: {words}");
        assert!(!words.contains(&phrase), "the {where_} names a session whose folder is gone with a value the home configuration now redacts: {words}");
    }
}
