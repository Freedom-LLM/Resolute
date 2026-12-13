mod common;
use common::{FakeProvider, Fixture, Reply, events_of};

const SELF_SIGNAL: &str = "kill -SYS $$";
const BLOCKED_CALL: &str = "python3 -c \"import ctypes; ctypes.CDLL(None).unshare(0x00020000); print('survived')\"";
const SOFT_ERROR: &str = "python3 -c \"import ctypes; ctypes.CDLL(None).ptrace(16, 1, 0, 0); print('survived')\"";

fn run(tag: &str, commands: &[&str]) -> (String, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let calls = commands.iter().map(|command| ("Bash", serde_json::json!({"command":command,"timeout":10}).to_string())).collect::<Vec<_>>();
    let replies = vec![Reply::tools(&calls), Reply::text("Done.")];
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-sigsys-fixture-key\"\n",provider.base_url()));
    let input = "y\n".repeat(commands.len());
    let result = fixture.cli_stdin(&["run","--no-setup","run the command"],&input);
    assert!(result.ok,"{}",result.all());
    (result.all(),fixture.events())
}

fn no_waiver(events: &[serde_json::Value]) {
    assert!(!events_of(events,"perm_grant").iter().any(|e|e["payload"]["decision"]=="granted_session"),"unconfirmed SIGSYS granted a filter waiver: {events:?}");
}

fn no_filter_attribution(text: &str) {
    let lower = text.to_ascii_lowercase();
    for claim in ["killed by the syscall filter", "the filter killed", "filter attribution", "kernel evidence"] {
        assert!(!lower.contains(claim), "unconfirmed signal was attributed to the filter: {text}");
    }
}

fn survived(events: &[serde_json::Value]) -> bool {
    events_of(events,"tool_result").iter().any(|e|e["payload"]["result"].to_string().contains("survived"))
}

#[test]
fn a_self_sent_sigsys_cannot_grant_itself_a_filter_waiver() {
    let (screen,events)=run("signal-ui",&[SELF_SIGNAL]);
    no_waiver(&events);
    assert!(screen.contains("SIGSYS")&&screen.contains("not confirmed"),"{screen}");
    assert!(screen.contains("TOOL ENDED BY SIGSYS") && screen.contains("A per-tool waiver is your choice"), "{screen}");
    assert!(screen.contains("Type Bash to lift"), "{screen}");
    no_filter_attribution(&screen);
    let questions = events_of(&events, "perm_request");
    assert_eq!(questions.iter().filter(|event| event["payload"]["classifier_layer"] == "sigsys_exit").count(), 1, "{events:?}");
    assert!(!questions.iter().any(|event| event["payload"]["classifier_layer"] == "confinement_kill"), "the retired confinement_kill layer was revived: {events:?}");
    let offered_at = events.iter().position(|event| event["type"] == "perm_request" && event["payload"]["classifier_layer"] == "sigsys_exit").unwrap();
    assert!(!events[offered_at + 1..].iter().any(|event| event["type"] == "perm_grant" && event["payload"]["decision"].as_str().is_some_and(|decision| decision.starts_with("granted"))), "the unanswered waiver offer granted access: {events:?}");
    assert_eq!(events_of(&events,"tool_result").len(),1,"the tool was automatically retried");
}

#[test]
fn an_ordinary_failed_command_does_not_request_a_filter_waiver() {
    let (_,events)=run("exit-ui",&["exit 3"]);no_waiver(&events);
}

#[test]
fn repeat_self_signals_do_not_create_a_session_waiver() {
    let (_,events)=run("repeat-ui",&[SELF_SIGNAL,"kill -SYS $$; :"]);no_waiver(&events);
    assert_eq!(events_of(&events,"tool_result").len(),2,"{events:?}");
}

#[test]
fn a_real_blocked_syscall_is_still_blocked_without_a_waiver_offer() {
    let (_,events)=run("blocked-ui",&[BLOCKED_CALL]);no_waiver(&events);assert!(!survived(&events));
}

#[test]
fn distinct_blocked_calls_keep_their_filters() {
    let (_,events)=run("blocked-twice-ui",&[BLOCKED_CALL,"python3 -c \"import ctypes; ctypes.CDLL(None).unshare(0x00020000); print('survived later')\""]);no_waiver(&events);assert!(!survived(&events));
    assert_eq!(events_of(&events,"tool_result").len(),2,"{events:?}");
}

#[test]
fn an_unconfirmed_signal_prompt_does_not_claim_filter_attribution() {
    let prompt=resolute::cli::ui::permission::Prompt::ConfinementWaiver {tool:"Bash".into(),summary:"ended process".into()};
    let text=prompt.details().join("\n");
    assert!(text.contains("not confirmed"),"{text}");
    no_filter_attribution(&text);
}

#[test]
fn a_soft_refusal_still_allows_the_process_to_report_its_error() {
    let (_,events)=run("soft-ui",&[SOFT_ERROR]);no_waiver(&events);assert!(survived(&events));
}

#[test]
fn an_operator_can_waive_a_tool_after_an_unconfirmed_sigsys_death() {
    let fixture=Fixture::new("operator-sigsys-waiver");
    let provider=FakeProvider::start(vec![Reply::tool("Bash",&serde_json::json!({"command":BLOCKED_CALL,"timeout":10}).to_string()),Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-test-key\"\n",provider.base_url()));
    let result=fixture.cli_stdin(&["run","--no-setup","drive the blocked call"],"y\nBash\n");
    let events=fixture.events();
    assert!(result.ok,"{}",result.all());
    assert!(survived(&events),"the operator's per-tool waiver did not retry without the filter: {}",result.all());
    assert!(result.all().contains("cause is not confirmed"),"{}",result.all());
    assert!(events_of(&events,"perm_grant").iter().any(|event|event["payload"]["decision"]=="granted_session"),"{events:?}");
}

#[test]
fn a_bash_waiver_leaves_another_tools_filter_in_place() {
    let fixture=Fixture::new("waiver-per-tool");
    std::fs::write(fixture.project().join("thing.py"),"x=1\n").unwrap();
    let bin=fixture.project().join("fakebin");std::fs::create_dir_all(&bin).unwrap();
    let ruff=bin.join("ruff");std::fs::write(&ruff,"#!/bin/sh\nexec python3 -c \"import ctypes; ctypes.CDLL(None).unshare(0x00020000); print('[]')\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&ruff,std::fs::Permissions::from_mode(0o755)).unwrap();
    let provider=FakeProvider::start(vec![Reply::tools(&[("Bash",serde_json::json!({"command":BLOCKED_CALL,"timeout":10}).to_string()),("Scan",serde_json::json!({"path":".","analyzers":["ruff"]}).to_string())]),Reply::text("Done.")]);
    fixture.write_config(&format!("[[grants]]\ntool=\"Scan\"\nscope=\"execute:./**\"\n[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-test-key\"\n",provider.base_url()));
    let result=fixture.cli_stdin_with_path(&["run","--no-setup","drive both tools"],"y\nBash\nn\n",&bin);
    let events=fixture.events();assert!(result.ok,"{}",result.all());
    assert!(survived(&events),"{}",result.all());
    assert!(events_of(&events,"perm_request").iter().any(|event|event["payload"]["tool"]=="Scan" && event["payload"]["classifier_layer"]=="sigsys_exit"),"Scan lost its filter: {events:?}");
    assert!(!events_of(&events,"perm_grant").iter().any(|event|event["payload"]["tool"]=="Scan" && event["payload"]["decision"]=="granted_session"),"{events:?}");
}

#[test]
fn an_explicit_filter_waiver_denial_is_remembered_for_the_tool_in_this_session() {
    let fixture=Fixture::new("waiver-denial-memory");
    let calls=[("Bash",serde_json::json!({"command":SELF_SIGNAL,"timeout":10}).to_string()),("Bash",serde_json::json!({"command":"kill -SYS $$; :","timeout":10}).to_string())];
    let provider=FakeProvider::start(vec![Reply::tools(&calls),Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-test-key\"\n",provider.base_url()));
    let result=fixture.cli_stdin(&["run","--no-setup","drive repeated signal deaths"],"y\nn\ny\nn\n");
    assert!(result.ok,"{}",result.all());
    let events=fixture.events();
    let questions=events_of(&events,"perm_request").into_iter().filter(|event|event["payload"]["classifier_layer"]=="sigsys_exit").count();
    assert_eq!(questions,1,"an explicit denial repeated its question: {events:?}");
    assert_eq!(events_of(&events,"tool_result").len(),2,"ordinary tool results stopped after a denial");
    no_waiver(&events);
}

#[test]
fn a_self_signal_is_executed_once_when_its_waiver_is_denied() {
    let fixture = Fixture::new("self-signal-execution-count");
    let command = "printf attempt >> attempts; kill -SYS $$";
    let provider = FakeProvider::start(vec![Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()), Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url={:?}\napi_key='local-test-key'\n", provider.base_url()));
    let result = fixture.cli_stdin(&["run", "--no-setup", "perform the call"], "y\nn\n");
    assert!(result.ok, "{}", result.all());
    assert_eq!(std::fs::read(fixture.project().join("attempts")).unwrap(), b"attempt", "the denied waiver retried the command: {}", result.all());
    let events = fixture.events();
    no_waiver(&events);
    assert_eq!(events_of(&events, "perm_request").iter().filter(|event| event["payload"]["classifier_layer"] == "sigsys_exit").count(), 1, "{events:?}");
    let offered_at = events.iter().position(|event| event["type"] == "perm_request" && event["payload"]["classifier_layer"] == "sigsys_exit").unwrap();
    assert_eq!(events_of(&events, "perm_request").len(), 2, "the Bash approval and waiver denial did not each have a question: {events:?}");
    let bash_at = events[..offered_at].iter().rposition(|event| event["type"] == "perm_request" && event["payload"]["tool"] == "Bash").expect("the command must ask before its waiver");
    assert!(events[bash_at + 1..offered_at].iter().any(|event| event["type"] == "perm_grant" && event["payload"]["call_id"] == events[bash_at]["payload"]["call_id"] && event["payload"]["decision"] == "granted"), "the Bash question was not approved: {events:?}");
    assert!(events[offered_at + 1..].iter().any(|event| event["type"] == "perm_grant" && event["payload"]["call_id"] == events[offered_at]["payload"]["call_id"] && event["payload"]["decision"] == "denied"), "the waiver denial was not recorded: {events:?}");
}
