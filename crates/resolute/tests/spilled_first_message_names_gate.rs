mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

fn space_for_session_fixtures() -> bool {
    if let Some(why) = enforcement::scratch_short_of(256 * 1024) {
        enforcement::stood_down("spilled first-message naming", Some(&why), "cargo test --test spilled_first_message_names_gate -- --nocapture");
        return false;
    }
    true
}

fn sessions(f: &Fixture) -> (Layout, String, String) {
    let layout = Layout::at(f.home());
    resolute::storage::tree::ensure(&layout).unwrap();
    let message = |threshold| {
        let mut session = resolute::session::live::LiveSession::start(
            &layout, Policy::default(), threshold, &f.project().display().to_string(),
            "test/model", Default::default(), None, None,
            Some(resolute::agents::schedule::Wake::PLATFORM_MESSAGE), None,
        ).unwrap();
        let words = resolute::agents::connector::platform_message_data(
            resolute::agents::connector::Platform::Telegram, Some("1001"),
            &format!("please tidy the build scripts today {}", "x".repeat(5000)),
        );
        session.said_to_the_model(&words, resolute::session::live::FROM_ELSEWHERE).unwrap();
        session.id().to_string()
    };
    let inline = message(16384);
    let spilled = message(4096);
    let raw = std::fs::read_to_string(layout.session_events(&spilled)).unwrap();
    assert!(raw.contains("\"storage\":\"spilled\""), "the control did not spill: {raw}");
    (layout, inline, spilled)
}

fn same_name(rows: &[Value], key: &str, inline: &str, spilled: &str) {
    let row = |id| rows.iter().find(|row| row[key] == id).unwrap();
    for field in ["first_words", "first_words_from", "first_words_via"] {
        assert!(row(inline)[field].is_string(), "the inline control has no {field}: {}", row(inline));
        assert_eq!(row(spilled)[field], row(inline)[field], "spilled message lost {field}");
    }
    assert_eq!(row(spilled)["first_words_via"], "Telegram");
}

#[test]
fn the_terminal_lists_a_spilled_first_message_with_its_words_and_platform() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("spilled-terminal-name");
    let (_, inline, spilled) = sessions(&f);
    let run = f.cli(&["sessions", "--json"]);
    assert!(run.ok, "{}", run.all());
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    same_name(document["sessions"].as_array().unwrap(), "id", &inline, &spilled);
    let table = f.cli(&["sessions"]).all();
    let line = |id: &str| table.lines().find(|line| line.contains(id)).unwrap();
    assert!(line(&inline).contains("(via Telegram) please tidy the build scripts today"), "{table}");
    assert!(line(&spilled).contains("(via Telegram) please tidy the build scripts today"), "{table}");
    eprintln!("Terminal spill naming measured in {:?}", began.elapsed());
}

#[test]
fn the_dashboard_rail_rows_keep_a_spilled_first_messages_words_and_platform() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("spilled-rail-name");
    let (layout, inline, spilled) = sessions(&f);
    let registry = resolute::daemon::registry::Registry::new(f.home().to_path_buf(), resolute::daemon::perm::Broker::new());
    let (rows, unread) = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
    assert!(unread.is_empty(), "{unread:?}");
    same_name(&rows, "session_id", &inline, &spilled);
    eprintln!("Dashboard/sessionctl spill naming measured in {:?}", began.elapsed());
}

#[test]
fn the_rendered_dashboard_rail_names_a_spilled_first_message_with_its_platform() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("spilled-rendered-rail-name");
    let (layout, _, spilled) = sessions(&f);
    let registry = resolute::daemon::registry::Registry::new(f.home().to_path_buf(), resolute::daemon::perm::Broker::new());
    let (rows, unread) = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
    let row = rows.into_iter().find(|row| row["session_id"] == spilled).unwrap();
    let input = f.home().join("rail-rows.json");
    std::fs::write(&input, json!({"sessions": [row], "unreadable": unread}).to_string()).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let held = common::processes::Owned::adopt(Command::new("timeout").args(["--kill-after=2", "120", "node", "dashboard/tests/page-level.cjs", "spilled-first-words-name"])
        .arg(&input).current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let run = held.output().unwrap();
    assert!(run.status.success(), "{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(String::from_utf8_lossy(&run.stdout).contains("PASS"));
    eprintln!("Rendered dashboard spill naming measured in {:?}", began.elapsed());
}

#[test]
fn an_unreadable_first_message_spill_is_named_with_a_repair_in_every_listing() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("spilled-name-unreadable");
    let (layout, _, spilled) = sessions(&f);
    let events = resolute::session::reading::of_session(&layout, &spilled).unwrap().events;
    let first = events.iter().find(|event| event.event_type == "user_msg").unwrap();
    let hash = first.payload["blob_hash"].as_str().unwrap();
    std::fs::write(layout.session_cache(&spilled).join(hash), b"damaged").unwrap();
    let name = resolute::cli::sessions_cmd::first_words(&layout, &spilled, &events).unwrap_or_default();
    assert_eq!(name, "Unreadable first message; use sessions verify");
    assert!(name.chars().count() <= resolute::cli::sessions_cmd::FIRST_WORDS_CHARS);
    assert!(!name.contains(hash));
    assert_eq!(resolute::session::describe::describe(&layout, &spilled, &events), name);
    let registry = resolute::daemon::registry::Registry::new(f.home().to_path_buf(), resolute::daemon::perm::Broker::new());
    {
        let (rows, _) = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
        let row = rows.iter().find(|row| row["session_id"] == json!(spilled)).unwrap();
        assert_eq!(row["first_words"], name);
        assert_eq!(row["first_words_from"], "elsewhere");
    }
    let table = f.cli(&["sessions"]).all();
    assert!(table.contains("Unreadable first message; use sessions verify"), "{table}");
    eprintln!("Unreadable spill naming measured in {:?}", began.elapsed());
}

#[test]
fn a_missing_spill_or_reference_explains_why_the_first_message_cannot_name_the_session() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("spilled-name-missing");
    let (layout, _, spilled) = sessions(&f);
    let mut events = resolute::session::reading::of_session(&layout, &spilled).unwrap().events;
    let first = events.iter_mut().find(|event| event.event_type == "user_msg").unwrap();
    let hash = first.payload["blob_hash"].as_str().unwrap();
    std::fs::remove_file(layout.session_cache(&spilled).join(hash)).unwrap();
    let name = resolute::cli::sessions_cmd::first_words(&layout, &spilled, &events).unwrap_or_default();
    assert_eq!(name, "Unreadable first message; use sessions verify");
    let first = events.iter_mut().find(|event| event.event_type == "user_msg").unwrap();
    first.payload.remove("blob_hash");
    let name = resolute::cli::sessions_cmd::first_words(&layout, &spilled, &events).unwrap_or_default();
    assert_eq!(name, "Unreadable first message; use sessions verify");
    eprintln!("Missing spill naming measured in {:?}", began.elapsed());
}

#[test]
fn cleanup_descriptions_read_a_spilled_first_message_instead_of_naming_it_by_a_date() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("spilled-cleanup-description");
    let layout = Layout::at(f.home());
    resolute::storage::tree::ensure(&layout).unwrap();
    let mut descriptions = Vec::new();
    for threshold in [16384, 4096] {
        let mut session = resolute::session::live::LiveSession::start(&layout, Policy::default(), threshold, &f.project().display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap();
        session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
        session.user_msg(&format!("please tidy the build scripts today\n{}", "x".repeat(5000))).unwrap();
        session.end(resolute::session::state::State::Completed, resolute::session::state::Reason::TaskComplete).unwrap();
        let plan = resolute::cli::sessions_cmd::Cleaning::of_one_session(&layout, session.id(), Policy::default()).plan();
        descriptions.push(plan.candidates.first().unwrap().description.clone());
    }
    assert_eq!(descriptions[0], "please tidy the build scripts today");
    assert_eq!(descriptions[1], descriptions[0], "cleanup lost the spilled session description");
    eprintln!("Cleanup spill naming measured in {:?}", began.elapsed());
}

#[test]
fn clearing_a_first_message_names_the_clearing_instead_of_damaged_history() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("cleared-first-message-name");
    let (layout, inline, spilled) = sessions(&f);
    let registry = resolute::daemon::registry::Registry::new(f.home().to_path_buf(), resolute::daemon::perm::Broker::new());
    let (before, _) = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
    assert!(before.iter().find(|row| row["session_id"] == spilled).unwrap()["first_words"].as_str().unwrap().starts_with("please tidy"));
    let cabinets = resolute::context::cabinet::all(&layout, Policy::default()).unwrap();
    let cleared = resolute::context::clearing::clear(&layout, &cabinets, std::slice::from_ref(&spilled));
    assert!(cleared.problems.is_empty(), "{cleared:?}");
    assert_eq!(cleared.removed, 1, "the control did not clear the spill: {cleared:?}");
    let events = resolute::session::reading::of_session(&layout, &spilled).unwrap().events;
    let hash = events.iter().find(|event| event.event_type == "user_msg").unwrap().payload["blob_hash"].as_str().unwrap();
    assert!(!layout.session_cache(&spilled).join(hash).exists());
    let note = resolute::context::clearing::cleared_note(&layout, &spilled, hash).unwrap();
    assert!(note.contains(" by ") && note.contains(" on "), "{note}");
    let described = resolute::session::describe::describe(&layout, &spilled, &events);
    assert!(described.contains(&note), "{described}");
    let run = f.cli(&["sessions", "--json"]);
    assert!(run.ok, "{}", run.all());
    let document: Value = serde_json::from_str(&run.stdout).unwrap();
    let rows = document["sessions"].as_array().unwrap();
    assert!(rows.iter().find(|row| row["id"] == inline).unwrap()["first_words"].as_str().unwrap().starts_with("please tidy"));
    let (daemon, _) = resolute::daemon::sessionctl::session_rows_and_unread(&layout, &registry, true);
    let names = [
        rows.iter().find(|row| row["id"] == spilled).unwrap()["first_words"].as_str().unwrap(),
        daemon.iter().find(|row| row["session_id"] == spilled).unwrap()["first_words"].as_str().unwrap(),
    ];
    for name in names {
        assert!(name.contains("cleared") && name.contains(" by "), "{name}");
        let date = note.split(" on ").nth(1).unwrap().split_whitespace().next().unwrap();
        assert!(name.contains(date), "{name}");
        assert!(!name.contains("restor") && !name.contains("operator must"), "{name}");
        assert!(name.chars().count() <= resolute::cli::sessions_cmd::FIRST_WORDS_CHARS, "{name}");
    }
    let table = f.cli(&["sessions"]).all();
    assert!(table.lines().find(|line| line.contains(&spilled)).unwrap().contains("cleared"), "{table}");
    eprintln!("Cleared spill naming measured in {:?}: {note}", began.elapsed());
}

#[test]
fn inline_non_string_content_keeps_the_existing_unnamed_behavior() {
    if !space_for_session_fixtures() { return; }
    let began = std::time::Instant::now();
    let f = Fixture::new("non-string-first-message-name");
    let (layout, inline, _) = sessions(&f);
    let mut events = resolute::session::reading::of_session(&layout, &inline).unwrap().events;
    let without_message = events.iter().filter(|event| event.event_type != "user_msg").cloned().collect::<Vec<_>>();
    let fallback = resolute::session::describe::describe(&layout, &inline, &without_message);
    for content in [json!({"words": "not a string"}), json!(["not a string"]), json!(7), Value::Null] {
        events.iter_mut().find(|event| event.event_type == "user_msg").unwrap().payload.insert("content".into(), content);
        assert!(resolute::cli::sessions_cmd::first_words(&layout, &inline, &events).is_none());
        assert!(resolute::cli::sessions_cmd::first_words_via(&layout, &inline, &events).is_none());
        assert_eq!(resolute::session::describe::describe(&layout, &inline, &events), fallback);
    }
    eprintln!("Non-string inline naming measured in {:?}", began.elapsed());
}
