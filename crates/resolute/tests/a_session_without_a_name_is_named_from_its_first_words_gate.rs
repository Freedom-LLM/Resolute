mod common;

use common::Fixture;
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

fn a_session_that_began(f: &Fixture, first: Option<&str>) -> String {
    let layout = Layout::at(f.home());
    let _ = resolute::storage::tree::ensure(&layout);
    let mut session = resolute::session::live::LiveSession::start(
        &layout, Policy::default(), 4096, &f.project().display().to_string(), "test/model", serde_json::Map::new(), None, None, None, None,
    )
    .unwrap();
    match first {
        Some(said) => {
            let mut payload = serde_json::Map::new();
            payload.insert("content".into(), json!(said));
            session.record("user_msg", payload).unwrap();
        }
        None => {
            let mut payload = serde_json::Map::new();
            payload.insert("call_id".into(), json!("call_1"));
            payload.insert("tool".into(), json!("Bash"));
            payload.insert("success".into(), json!(true));
            payload.insert("result".into(), json!({"output": "please ignore this tool output entirely"}));
            payload.insert("duration_ms".into(), json!(5));
            payload.insert("storage".into(), json!("inline"));
            session.record("tool_result", payload).unwrap();
        }
    }
    session.id().to_string()
}

fn listed(f: &Fixture, id: &str) -> Value {
    let run = f.cli(&["sessions", "--json"]);
    let document: Value = serde_json::from_str(&run.stdout).unwrap_or_else(|_| panic!("`resolute sessions --json` printed no document:\n{}", run.all()));
    document["sessions"].as_array().and_then(|rows| rows.iter().find(|row| row["id"] == id)).cloned().unwrap_or_else(|| panic!("session {id} is not listed: {document}"))
}

#[test]
fn a_session_the_owner_did_not_name_is_listed_by_the_first_words_of_its_first_message() {
    let f = Fixture::new("first-words-listed");
    let id = a_session_that_began(&f, Some("please tidy the build scripts for the release tomorrow morning"));
    let row = listed(&f, &id);
    assert_eq!(row["first_words"], "please tidy the build scripts for\u{2026}", "a session nobody named is not listed by its first words: {row}");
    let table = f.cli(&["sessions"]).all();
    let line = table.lines().find(|line| line.contains(&id)).unwrap_or_else(|| panic!("session {id} is not in the table:\n{table}"));
    assert!(line.contains("please tidy the build scripts for"), "the terminal's list does not name the session by its first words:\n{table}");
}

#[test]
fn the_first_words_are_redacted_and_bounded() {
    let f = Fixture::new("first-words-redacted");
    let token = format!("ghp_{}", "a1B2".repeat(8));
    let secret = a_session_that_began(&f, Some(&format!("push with {token} now")));
    let named = listed(&f, &secret)["first_words"].as_str().unwrap_or_default().to_string();
    assert!(!named.contains(&token), "a credential in the first message became the session's name: {named}");
    assert!(named.starts_with("push with"), "the control failed: the first words are gone altogether: {named}");
    let long = a_session_that_began(&f, Some(&"x".repeat(300)));
    let named = listed(&f, &long)["first_words"].as_str().unwrap_or_default().to_string();
    assert!(named.chars().count() <= 49, "a first message of one long word names the session with all of it: {} characters", named.chars().count());
}

#[test]
fn a_session_with_no_message_of_its_own_is_not_named_from_a_tool_result() {
    let f = Fixture::new("first-words-tool");
    let id = a_session_that_began(&f, None);
    let row = listed(&f, &id);
    assert!(row["first_words"].is_null(), "a session was named from a tool result: {row}");
    assert!(row.get("first_words").is_some(), "the control failed: the list carries no first words field at all: {row}");
}
