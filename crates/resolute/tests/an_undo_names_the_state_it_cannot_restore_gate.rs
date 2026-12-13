mod common;

use common::{FakeProvider, Fixture, Reply};
use resolute::events::{ActionClass, Event};
use serde_json::json;

#[test]
fn a_git_write_without_before_state_names_git_and_the_reflog_road() {
    let fixture = Fixture::new("git-undo-refusal");
    let layout = resolute::storage::Layout::at(fixture.home());
    for command in ["add", "commit", "checkout", "merge", "stash"] {
        let mut call = Event::new(9, "t", "s_test", "tool_call", json!({"tool":"Git","call_id":"c9","args":{"command":command,"args":[]}}).as_object().unwrap().clone());
        call.context.action_class = Some(ActionClass::Write);
        let mut result = Event::new(10, "t", "s_test", "tool_result", json!({"tool":"Git","call_id":"c9","success":true,"result":{"output":"done"}}).as_object().unwrap().clone());
        result.context.action_class = Some(ActionClass::Write);
        let events = [call, result];
        for seq in [9, 10] {
            let why = resolute::session::history::undo_one(&layout, "s_test", &events, seq, false).unwrap_err().to_string();
            assert!(why.contains(&format!("git {command}")), "{why}");
            assert!(why.contains("no before-state") && why.contains("git reflog"), "{why}");
            assert!(!why.contains("not a write"), "{why}");
            assert!(why.contains("Nothing was restored"), "{why}");
        }
    }
    let read = Event::new(11, "t", "s_test", "tool_call", json!({"tool":"Git","call_id":"c11","args":{"command":"status"}}).as_object().unwrap().clone());
    assert!(resolute::session::history::undo_one(&layout, "s_test", &[read], 11, false).unwrap_err().to_string().contains("not a write"));
}

#[test]
fn a_conversion_with_a_derived_target_keeps_the_original_for_undo() {
    let fixture = Fixture::new("derived-conversion-undo");
    fixture.write_config("[dashboard]\nenabled=false\n");
    std::fs::write(fixture.project().join("rows.csv"), "name,value\nitem,7\n").unwrap();
    let target = fixture.project().join("rows.json");
    std::fs::write(&target, "{\"kept\":true}").unwrap();
    let provider = FakeProvider::start(vec![Reply::tool("Convert", "{\"source\":\"rows.csv\",\"target_format\":\"json\"}"), Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Convert'\nscope='write:./**'\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "convert the file"], "");
    let events: Vec<Event> = fixture.events().iter().map(|event| Event::from_json(&event.to_string()).unwrap()).collect();
    let result = events.iter().find(|event| event.event_type == "tool_result" && event.payload["tool"] == "Convert").expect("conversion result");
    assert_eq!(result.payload["success"], true, "{}", run.all());
    assert_ne!(std::fs::read_to_string(&target).unwrap(), "{\"kept\":true}");
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::session::history::undo_one(&layout, &result.session, &events, result.seq, false).unwrap();
    assert_eq!(std::fs::read_to_string(target).unwrap(), "{\"kept\":true}");
}

#[test]
fn a_cascade_refuses_an_unrecorded_git_write_before_restoring_other_files() {
    let call = Event::new(9, "t", "s_test", "tool_call", json!({"tool":"Git","call_id":"c9","args":{"command":"checkout","args":[]}}).as_object().unwrap().clone());
    let result = Event::new(10, "t", "s_test", "tool_result", json!({"tool":"Git","call_id":"c9","success":true,"result":{"output":"done"}}).as_object().unwrap().clone());
    let events = [call, result];
    let targets = resolute::session::history::cascade_targets(&events, 9);
    assert_eq!(targets, vec![10], "the Git write vanished from the cascade");
    let why = resolute::session::history::changed_outside_the_log(&events, &targets, true, true).unwrap_err().to_string();
    assert!(why.contains("git checkout") && why.contains("no before-state"), "{why}");
}

#[test]
fn a_git_result_that_does_record_before_content_can_restore_it() {
    let fixture = Fixture::new("recorded-git-undo");
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = fixture.project().join("tracked.txt");
    std::fs::write(&path, "changed").unwrap();
    let before = resolute::session::history::cache_before_content(&layout, "s_test", b"original", resolute::storage::perms::Policy::default()).unwrap();
    let call = Event::new(9, "t", "s_test", "tool_call", json!({"tool":"Git","call_id":"c9","args":{"command":"checkout"}}).as_object().unwrap().clone());
    let result = Event::new(10, "t", "s_test", "tool_result", json!({"tool":"Git","call_id":"c9","success":true,"result":{"files_written":[{"path":path,"before_hash":before,"after_hash":resolute::events::log::sha256_hex(b"changed")}]}}).as_object().unwrap().clone());
    let events = [call, result];
    resolute::session::history::undo_one(&layout, "s_test", &events, 9, false).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
}
