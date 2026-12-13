mod common;

use common::Fixture;
use resolute::security::signing::{PublicKey, Verification};
use resolute::storage::{Layout, perms::Policy};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn shut(path: &Path) -> u32 {
    let kept = std::fs::metadata(path).expect("the thing being shut is there").permissions().mode();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).expect("shutting it");
    kept
}

fn open_again(path: &Path, mode: u32) {
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

#[test]
fn a_signature_that_cannot_be_read_is_not_reported_as_missing() {
    let fixture = Fixture::new("unreadable-signature");
    let exe = fixture.root.join("resolute");
    std::fs::write(&exe, b"binary").unwrap();
    let signature = resolute::cli::version_cmd::signature_path_for(&exe);
    std::fs::write(&signature, "untrusted comment: a stand-in\nRWQ\n").unwrap();
    let key = PublicKey::Embedded("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".to_string());
    let readable = resolute::cli::version_cmd::verify_binary_saying_why(&key, &exe, &signature).0;
    assert_eq!(readable, Verification::Failed, "the control failed: a readable stand-in signature was not checked and refused");
    let kept = shut(&signature);
    let result = resolute::cli::version_cmd::verify_binary_saying_why(&key, &exe, &signature).0;
    open_again(&signature, kept);
    assert_ne!(result, Verification::MissingSignature, "a signature file that is there and cannot be read was reported as no signature at all");
    assert!(!result.is_trustworthy());
    assert!(result.message().contains("could not be read"), "the operator is not told the signature could not be read: {}", result.message());
}

#[test]
fn undo_on_a_log_that_cannot_be_read_says_so_rather_than_no_event_log() {
    let fixture = Fixture::new("undo-unreadable-log");
    fixture.write_config("");
    let layout = Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::start(&layout, Policy::default(), 4096, fixture.project().to_str().unwrap(), "test-model", Default::default(), None, None, None, None).unwrap();
    session.record("tool_call", json!({"tool": "Write", "call_id": "one", "args": {"path": "account.txt"}, "budget_remaining": {}}).as_object().unwrap().clone()).unwrap();
    let id = session.id().to_string();
    drop(session);
    let log = layout.session_events(&id);
    let call_seq = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "tool_call")
        .and_then(|event| event["seq"].as_u64())
        .expect("the control failed: the recorded tool call is not in the log");
    let control = fixture.cli(&["undo", &call_seq.to_string(), "--session", &id]);
    assert!(!control.all().contains("could not be read") && !control.all().contains("No event log"), "the control failed: a readable log was not read:\n{}", control.all());
    assert!(
        control.all().contains(&format!("the event at seq {call_seq} is not a write")),
        "the control failed: undo did not find the event a readable log holds, so it did not read the log:\n{}",
        control.all()
    );
    let kept = shut(&log);
    let run = fixture.cli(&["undo", "999", "--session", &id]);
    open_again(&log, kept);
    let out = run.all();
    assert!(!out.contains("No event log"), "a log that is there and cannot be read was reported as no event log:\n{out}");
    assert!(out.contains("could not be read"), "the operator is not told the log could not be read:\n{out}");
    assert_ne!(run.code(), 0, "{out}");
}

#[test]
fn a_sub_agent_whose_memory_index_cannot_be_read_is_told_so_rather_than_given_none() {
    let fixture = Fixture::new("child-memory-unreadable");
    fixture.write_config("");
    let layout = Layout::at(fixture.home());
    let index = resolute::agents::Partitions::agent_dir(&layout, "scout").join(resolute::memory::INDEX_FILE);
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, "- remembered-marker-7c1\n").unwrap();
    let child = |agent| resolute::cli::agent::child_prefix(&layout, &fixture.project(), "test/model", &[], &[], &[], Some(agent), false).expect("the project configuration is readable");
    let readable = child("scout");
    assert!(readable.get(resolute::context::Slot::Memory).is_some_and(|said| said.contains("remembered-marker-7c1")), "the control failed: a readable index was not loaded: {:?}", readable.get(resolute::context::Slot::Memory));
    let kept = shut(&index);
    let shut_out = child("scout");
    open_again(&index, kept);
    let said = shut_out.get(resolute::context::Slot::Memory).unwrap_or_default().to_string();
    assert!(said.contains("could not be read"), "a sub-agent whose memory index could not be read started with an empty memory slot and no word of it: {said:?}");
}

fn a_log_with_a_line_that_cannot_be_read(layout: &Layout, id: &str, broken: bool) {
    let path = layout.session_events(id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let line = |seq: u64, kind: &str, said: &str| json!({"seq": seq, "ts": resolute::events::clock::iso8601(0), "session": id, "type": kind, "payload": {"content": said}}).to_string();
    let middle = if broken { "not json\n".to_string() } else { String::new() };
    std::fs::write(&path, format!("{}\n{}\n{middle}{}\n", line(0, "user_msg", "count the figures"), line(1, "model_turn", "the earlier answer"), line(3, "user_msg", "and again"))).unwrap();
}

#[test]
fn a_conversation_sent_from_a_partial_log_says_it_is_partial() {
    let fixture = Fixture::new("deploy-partial-log");
    let layout = Layout::at(fixture.home());
    a_log_with_a_line_that_cannot_be_read(&layout, "s_partial_deploy", false);
    let whole = match resolute::daemon::deploy::conversation(&layout, "s_partial_deploy") { Ok(said) => said, Err(_) => panic!("the control failed: a whole log could not be sent") };
    assert!(whole.contains("the earlier answer") && !whole.contains("could not be read"), "the control failed: {whole}");
    a_log_with_a_line_that_cannot_be_read(&layout, "s_partial_deploy", true);
    let partial = match resolute::daemon::deploy::conversation(&layout, "s_partial_deploy") { Ok(said) => said, Err(_) => panic!("a log with one unreadable line was refused instead of sent with its notice") };
    assert!(partial.contains("1 line(s) could not be read"), "a conversation from a log with a line that could not be read was sent as if whole:\n{partial}");
}

#[test]
fn an_automation_result_from_a_partial_log_says_it_is_partial() {
    let fixture = Fixture::new("automate-partial-log");
    let layout = Layout::at(fixture.home());
    a_log_with_a_line_that_cannot_be_read(&layout, "s_partial_run", false);
    let whole = resolute::daemon::automate::said_by(&layout, "s_partial_run").unwrap().unwrap_or_default();
    assert!(whole.contains("the earlier answer") && !whole.contains("could not be read"), "the control failed: {whole}");
    a_log_with_a_line_that_cannot_be_read(&layout, "s_partial_run", true);
    let partial = resolute::daemon::automate::said_by(&layout, "s_partial_run").unwrap().unwrap_or_default();
    assert!(partial.contains("1 line(s) could not be read"), "an automation result from a log with a line that could not be read was delivered as if whole:\n{partial}");
}
