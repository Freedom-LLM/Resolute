mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use serde_json::{Map, Value, json};
use resolute::storage::Layout;

fn memory_read(fixture: &Fixture, action: &str) -> Map<String, Value> {
    let layout = Layout::at(fixture.home());
    let args = json!({"action": action, "query": "unindexed fact"});
    resolute::memory::tool::run(&layout, &fixture.project().display().to_string(), "s_test", None, args.as_object().unwrap()).unwrap()
}

#[test]
fn stored_notes_remain_searchable_when_the_index_did_not_save() {
    let fixture = Fixture::new("memory-index-did-not-save");
    let layout = Layout::at(fixture.home());
    let dir = resolute::memory::project_dir(&layout, &fixture.project().display().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let topic = resolute::memory::TopicFile::create("orphan", "a saved note", "unindexed fact", &resolute::events::clock::iso8601(1_000_000_000), "s_test");
    std::fs::write(dir.join("orphan.md"), topic.render()).unwrap();
    let searched = memory_read(&fixture, "search");
    assert!(searched["results"].as_array().unwrap().iter().any(|row| row["topic"] == "orphan"), "a durable topic disappeared because its index entry was not saved: {searched:?}");
    assert_eq!(searched["index_stale"], true, "the search did not say its index was stale");
    let listed = memory_read(&fixture, "list");
    assert!(listed["results"].as_array().unwrap().iter().any(|row| row["topic"] == "orphan"), "the durable topic was absent from the list");
    assert_eq!(listed["index_stale"], true);
    let mut index = resolute::memory::Index::new();
    index.upsert("indexed", "a known note");
    std::fs::write(dir.join(resolute::memory::INDEX_FILE), index.render()).unwrap();
    std::fs::write(dir.join("indexed.md"), "unindexed fact in a known topic").unwrap();
    use std::os::unix::fs::PermissionsExt;
    let kept = std::fs::metadata(&dir).unwrap().permissions();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o111)).unwrap();
    let cannot_list = std::fs::read_dir(&dir).is_err();
    let args = json!({"action": "search", "query": "unindexed fact"});
    let partial = cannot_list.then(|| resolute::memory::tool::run(&layout, &fixture.project().display().to_string(), "s_test", None, args.as_object().unwrap()));
    std::fs::set_permissions(&dir, kept).unwrap();
    if let Some(partial) = partial {
        let partial = partial.expect("index recovery discarded readable indexed notes when only directory enumeration was refused");
        assert!(partial["results"].as_array().unwrap().iter().any(|row| row["topic"] == "indexed"));
        assert!(partial["warnings"].as_array().is_some_and(|warnings| !warnings.is_empty()), "the incomplete directory scan was not named");
    } else {
        enforcement::stood_down("memory directory-scan refusal control", Some("this process can list a directory whose read permission bits were removed"), "cargo test --test saved_notes_live_undo_and_remedies_gate stored_notes_remain_searchable_when_the_index_did_not_save as an unprivileged user on a Unix filesystem");
    }
    let outside = fixture.project().join("outside-notes");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("outside.md"), "unindexed fact from outside memory").unwrap();
    let kept_dir = dir.with_extension("held");
    std::fs::rename(&dir, &kept_dir).unwrap();
    std::os::unix::fs::symlink(&outside, &dir).unwrap();
    let linked = resolute::memory::tool::run(&layout, &fixture.project().display().to_string(), "s_test", None, args.as_object().unwrap());
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(&kept_dir, &dir).unwrap();
    if let Ok(linked) = linked {
        assert!(!linked["results"].as_array().unwrap().iter().any(|row| row["topic"] == "outside"), "index recovery followed a replaced partition link outside its memory root");
    }
}

#[test]
fn a_project_lock_timeout_says_busy_instead_of_blame_on_the_owner() {
    let fixture = Fixture::new("project-lock-is-busy");
    fixture.made_a_project(&fixture.project());
    let path = resolute::projects::log_file(&fixture.project());
    let held = resolute::storage::lock::exclusive(&path);
    assert!(held.was_taken(), "control: the first writer could not hold the log");
    let seal = resolute::projects::Seal::of_data_root(&fixture.home()).unwrap();
    let result = resolute::projects::append_record(&fixture.project(), &seal, &resolute::projects::Who::person("operator"), resolute::projects::Action::Add {
        card: String::new(), title: "held work".into(), parent: None, detail: String::new(), checks: vec![], blocks: vec![],
    }, 1_800_000_000);
    drop(held);
    let said = result.unwrap_err();
    assert!(said.contains("busy") && said.contains("Try again"), "the writer's timeout was not described as a busy lock: {said}");
    assert!(!said.contains("owns"), "the timeout blamed the owner: {said}");
}

#[test]
fn a_skills_new_remedy_names_the_actual_skills_directory() {
    let fixture = Fixture::new("skills-new-real-root");
    let result = fixture.cli(&["skills", "new", "fresh-skill"]);
    assert!(result.ok, "{}", result.all());
    let expected = Layout::at(fixture.home()).skills().display().to_string();
    assert!(result.all().contains(&expected), "the installation remedy named a different data root: {}", result.all());
}

#[test]
fn a_missing_model_endpoint_names_the_actual_config_file() {
    let fixture = Fixture::new("missing-model-endpoint-real-root");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let result = fixture.cli_stdin(&["run", "--no-setup", "hello"], "");
    assert!(!result.ok, "a missing endpoint did not refuse the run");
    let expected = Layout::at(fixture.home()).config().display().to_string();
    let displayed: String = result.all().chars().filter(|c| !c.is_whitespace() && *c != '|').collect();
    let expected: String = expected.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(displayed.contains(&expected), "the setup remedy named a different data root: {}", result.all());
}

#[test]
fn a_live_sessions_write_cannot_be_undone_until_its_writer_is_gone() {
    let fixture = Fixture::new("undo-live-writer");
    let layout = Layout::at(fixture.home());
    let policy = resolute::storage::perms::Policy::default();
    let mut session = resolute::session::live::LiveSession::start(&layout, policy, 4096, &fixture.project().display().to_string(), "test/model", Map::new(), None, None, None, None).unwrap();
    session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    let id = session.id().to_string();
    let path = fixture.project().join("written.txt");
    let before = resolute::session::history::cache_before_content(&layout, &id, b"before", policy).unwrap();
    let after = resolute::session::history::cache_before_content(&layout, &id, b"after", policy).unwrap();
    std::fs::write(&path, b"after").unwrap();
    let result = json!({"tool": "Write", "call_id": "one", "success": true, "duration_ms": 0, "result": {"files_written": [{"path": path.display().to_string(), "before_hash": before, "after_hash": after}]}});
    session.record("tool_result", result.as_object().unwrap().clone()).unwrap();
    let seq = fixture.events().last().unwrap()["seq"].as_u64().unwrap();
    let refused = resolute::cli::sessions_cmd::undo(&layout, &id, seq, false, false, policy, 4096);
    assert!(refused.is_err(), "undo changed a file while its session was still writing");
    assert_eq!(std::fs::read(&path).unwrap(), b"after");
    let said = refused.err().unwrap();
    assert!(said.contains("running") && said.contains("resolute end"), "the refusal does not explain how to stop the live writer: {said}");
    drop(session);
    resolute::cli::sessions_cmd::undo(&layout, &id, seq, false, false, policy, 4096).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"before", "control: an inactive writer still prevented undo");
}

fn undo_with_recorded_turn_activity(state: resolute::session::state::State, marker: Option<bool>, pending: bool, allowed: bool) {
    use resolute::session::state::{Reason, State};
    let fixture = Fixture::new(&format!("undo-turn-{}-{marker:?}-{pending}", state.as_str()));
    let layout = Layout::at(fixture.home());
    let policy = resolute::storage::perms::Policy::default();
    let mut session = resolute::session::live::LiveSession::start(&layout, policy, 4096, &fixture.project().display().to_string(), "test/model", Map::new(), None, None, None, None).unwrap();
    session.transition(State::Running, Reason::OperatorInitiated).unwrap();
    let id = session.id().to_string();
    let path = fixture.project().join("written.txt");
    let before = resolute::session::history::cache_before_content(&layout, &id, b"before", policy).unwrap();
    let after = resolute::session::history::cache_before_content(&layout, &id, b"after", policy).unwrap();
    std::fs::write(&path, b"after").unwrap();
    session.record("tool_result", json!({"tool":"Write","call_id":"written","success":true,"duration_ms":0,"result":{"files_written":[{"path":path,"before_hash":before,"after_hash":after}]}}).as_object().unwrap().clone()).unwrap();
    let seq = session.the_last_seq().unwrap();
    if let Some(working) = marker { session.record("session_state_change", json!({"from_state":"running","to_state":"running","reason":"operator_initiated","turn_in_progress":working}).as_object().unwrap().clone()).unwrap(); }
    if pending { session.record("tool_call", json!({"tool":"AskUser","call_id":"question","args":{},"budget_remaining":{}}).as_object().unwrap().clone()).unwrap(); }
    if state == State::WaitingUserInput { session.transition(state, Reason::WaitingForUser).unwrap(); }
    let outcome = resolute::cli::sessions_cmd::undo(&layout, &id, seq, false, false, policy, 4096);
    assert_eq!(outcome.is_ok(), allowed, "recorded turn activity was read incorrectly: state={state}, marker={marker:?}, pending={pending}, outcome={}", outcome.err().unwrap_or_default());
    assert_eq!(std::fs::read(&path).unwrap(), if allowed { b"before".as_slice() } else { b"after".as_slice() });
    if !allowed { assert!(resolute::cli::sessions_cmd::undo(&layout, &id, seq, false, true, policy, 4096).is_err(), "force bypassed an active turn"); }
}

#[test]
fn an_idle_live_agent_recorded_as_running_can_be_undone() {
    undo_with_recorded_turn_activity(resolute::session::state::State::Running, Some(false), false, true);
}

#[test]
fn an_open_question_does_not_make_a_working_turn_idle_for_undo() {
    undo_with_recorded_turn_activity(resolute::session::state::State::WaitingUserInput, None, true, false);
}

#[test]
fn a_recorded_working_turn_waiting_for_input_cannot_be_undone() {
    undo_with_recorded_turn_activity(resolute::session::state::State::WaitingUserInput, Some(true), false, false);
}
