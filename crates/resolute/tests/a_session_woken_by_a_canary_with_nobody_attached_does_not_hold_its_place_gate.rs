mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

const WAKE_WORDS: &str = "A canary you set has reported";

fn waited_for(seconds: u64, done: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if done() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    done()
}

fn a_detached_session(fixture: &Fixture, config: &str) -> String {
    fixture.write_config(config);
    let first = fixture.cli_stdin(&["run", "--no-setup"], "first\n");
    fixture.stop_daemon();
    std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .unwrap_or_else(|| panic!("the control failed: no session:\n{}", first.all()))
}

fn a_canary_that_finishes_soon(fixture: &Fixture, session: &str) {
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::write(fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action".to_string(), json!("create")),
        ("name".to_string(), json!("build_watch")),
        ("target_type".to_string(), json!("file")),
        ("target".to_string(), json!(fixture.project().join("build.log").display().to_string())),
        ("interval_sec".to_string(), json!(5)),
        ("metrics".to_string(), json!(["size_bytes"])),
        ("alert_conditions".to_string(), json!([])),
        ("completion_criteria".to_string(), json!(["file_stalled=1"])),
    ]
    .into_iter()
    .collect();
    resolute::tools::canary::actions::run(&layout, resolute::storage::perms::Policy::default(), session, None, resolute::tools::canary::actions::By::Operator, &args)
        .expect("a canary for the session");
}

fn state_of(fixture: &Fixture, session: &str) -> String {
    resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), session).map(|meta| meta.state.as_str().to_string()).unwrap_or_default()
}

fn model(provider: &FakeProvider) -> String {
    format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url())
}

fn woken(provider: &FakeProvider) -> bool {
    provider.requests().iter().any(|request| request.to_string().contains(WAKE_WORDS))
}

#[test]
fn a_session_woken_to_hear_its_canary_with_nobody_attached_lets_go_of_its_place_when_its_question_lapses() {
    let provider = FakeProvider::start(vec![
        Reply::text("First."),
        Reply::tool("Write", r#"{"path":"notes.txt","content":"the build stalled"}"#),
        Reply::text("Noted: the write was not allowed."),
    ]);
    let fixture = Fixture::new("canary-woken-question-lapses");
    let session = a_detached_session(&fixture, &format!("{}\n[limits]\nquestion_timeout_minutes = 1\n", model(&provider)));
    a_canary_that_finishes_soon(&fixture, &session);

    let daemon = fixture.start_daemon();
    let heard = waited_for(60, || woken(&provider));
    let asked = waited_for(30, || state_of(&fixture, &session) == "waiting_permission");
    let settled = waited_for(150, || state_of(&fixture, &session) == "detached");
    let state_then = state_of(&fixture, &session);
    let log = common::reads::absent_or_try_read(&fixture.home().join("daemon.log")).expect("the daemon log is readable");
    fixture.stop_daemon();
    drop(daemon);

    assert!(heard && asked, "the control failed: the canary did not wake the session onto a permission question (woken: {heard}, asked: {asked}); state {}", state_of(&fixture, &session));
    assert!(settled, "a session woken to hear its canary, with nobody attached, still holds its place after its question's window lapsed: state {state_then}");
    assert!(
        log.lines().any(|line| line.contains(&session) && line.contains("`Write`") && line.contains("not answered")),
        "the daemon log does not say which question lapsed unanswered in the woken session:\n{log}"
    );
}

const SLOW_SERVER: &str = r#"import sys, json, time
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": "PROTOCOL", "capabilities": {}, "serverInfo": {"name": "builder", "version": "1.0.0"}}})
    elif method == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [{"name": "build", "description": "Builds, slowly", "inputSchema": {"type": "object", "properties": {}}}]}})
    elif method == "tools/call":
        time.sleep(120)
        send({"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": "built ok"}]}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

#[test]
fn a_session_woken_to_hear_its_canary_with_nobody_attached_does_not_stay_for_a_job_nothing_watches() {
    let provider = FakeProvider::start(vec![
        Reply::text("First."),
        Reply::tool("mcp__builder__build", "{}"),
        Reply::text("Started the build."),
    ]);
    let fixture = Fixture::new("canary-woken-unwatched-job");
    let script = fixture.root.join("slow_server.py");
    std::fs::write(&script, SLOW_SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
    let session = a_detached_session(
        &fixture,
        &format!("{}\n[mcp]\nlong_call_threshold = 1\n\n[mcp.servers.builder]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"trusted\"\n", model(&provider), script.display()),
    );
    a_canary_that_finishes_soon(&fixture, &session);

    let daemon = fixture.start_daemon();
    let heard = waited_for(60, || woken(&provider));
    let backgrounded = waited_for(30, || provider.requests().iter().any(|request| request.to_string().contains("This has taken more than")));
    let settled = waited_for(60, || state_of(&fixture, &session) == "detached");
    let state_then = state_of(&fixture, &session);
    let events = common::reads::absent_or_try_read(&fixture.home().join("sessions").join(&session).join("events.jsonl")).expect("the session log is readable");
    fixture.stop_daemon();
    drop(daemon);

    assert!(heard && backgrounded, "the control failed: the woken turn did not move an MCP call to the background (woken: {heard}, backgrounded: {backgrounded})");
    assert!(settled, "a session woken to hear its canary, with nobody attached, stayed live for a background call nothing watches: state {state_then}");
    assert!(events.contains("no longer waited on"), "the session's log does not say the unwatched call was given up when the session let go of its place");
}

#[test]
fn a_session_woken_to_hear_its_canary_leaves_the_containers_a_daemon_stop_stopped_for_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Heard it.")]);
    let fixture = Fixture::new("canary-woken-containers");
    let session = a_detached_session(&fixture, &model(&provider));
    let container = "5e7a1c3b9d2f4e6a8c0b1d3f5a7c9e2b4d6f8a0c1e3b5d7f9a2c4e6b8d0f1a3c";
    let record = fixture.home().join("sessions").join(&session).join("containers_stopped_at_shutdown");
    std::fs::write(&record, format!("{container}\n")).unwrap();
    let bin = fixture.root.join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = fixture.root.join("runtime-calls");
    std::fs::write(bin.join("docker"), format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n", calls.display())).unwrap();
    std::fs::set_permissions(bin.join("docker"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(bin.join("docker"), bin.join("podman")).unwrap();
    a_canary_that_finishes_soon(&fixture, &session);

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let daemon = fixture.start_daemon_with(&[("PATH", &path)]);
    let heard = waited_for(60, || woken(&provider));
    let settled = waited_for(60, || state_of(&fixture, &session) == "detached");
    let called = common::reads::absent_or_try_read(&calls).expect("the fake runtime's call record is readable");
    let kept = common::reads::absent_or_try_read(&record).expect("the record of stopped containers is readable");
    fixture.stop_daemon();
    drop(daemon);

    assert!(heard && settled, "the control failed: the canary did not wake the session and let it settle (woken: {heard}, settled: {settled})");
    assert!(!called.lines().any(|line| line.starts_with("start") && line.contains(container)), "a session resumed only to hear a canary, with nobody attached, started again the containers a daemon stop had stopped: {called}");
    assert!(kept.lines().any(|line| line == container), "the record of the stopped containers was not kept for the owner's own resume: {kept:?}");
}
