mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

fn a_canary_watching(fixture: &Fixture, session: &str, name: &str) {
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::write(fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action".to_string(), json!("create")),
        ("name".to_string(), json!(name)),
        ("target_type".to_string(), json!("file")),
        ("target".to_string(), json!(fixture.project().join("build.log").display().to_string())),
        ("interval_sec".to_string(), json!(5)),
        ("metrics".to_string(), json!(["size_bytes"])),
        ("alert_conditions".to_string(), json!([])),
        ("completion_criteria".to_string(), json!(["file_stalled=100000"])),
    ]
    .into_iter()
    .collect();
    resolute::tools::canary::actions::run(&layout, resolute::storage::perms::Policy::default(), session, None, resolute::tools::canary::actions::By::Operator, &args)
        .expect("a canary for the session");
}

fn ask(socket: &std::path::Path, message: Value) -> Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    loop {
        let line = lines.next().expect("a reply").expect("a readable reply");
        let frame: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
}

fn listed<'a>(canaries: &'a Value, name: &str) -> &'a Value {
    canaries["data"]["canaries"].as_array().into_iter().flatten().find(|row| row["name"] == name).unwrap_or_else(|| panic!("no canary `{name}` listed: {canaries}"))
}

fn the_log_of(fixture: &Fixture, session: &str) -> String {
    common::reads::must_read(&fixture.home().join("sessions").join(session).join("events.jsonl"))
}

#[test]
fn the_canaries_view_says_which_sessions_are_live_so_a_stop_resumes_none() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Second.")]);
    let fixture = Fixture::new("canary-stop-parked");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let first = fixture.cli_stdin(&["run", "--no-setup"], "first\n");
    fixture.stop_daemon();
    let parked = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .unwrap_or_else(|| panic!("the control failed: no session:\n{}", first.all()));
    a_canary_watching(&fixture, &parked, "parked_watch");

    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let started = ask(&socket, json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true}));
    let live = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("the control failed: no live session: {started}")).to_string();
    a_canary_watching(&fixture, &live, "live_watch");

    let canaries = ask(&socket, json!({"type": "canaries"}));
    assert_eq!(listed(&canaries, "parked_watch")["state"], "active", "the control failed: the parked session's canary is not active: {canaries}");
    assert_eq!(
        listed(&canaries, "parked_watch")["session_live"], false,
        "the Canaries view does not say the canary's session has no live worker, so the page attaches to it, which resumes it, only to stop the canary: {canaries}"
    );
    assert_eq!(listed(&canaries, "live_watch")["session_live"], true, "a canary whose session is live is not said to be: {canaries}");

    let before = the_log_of(&fixture, &parked);
    let canary_id = listed(&canaries, "parked_watch")["canary_id"].as_str().unwrap().to_string();
    let stopped = ask(&socket, json!({"type": "canary.act", "canary_id": canary_id, "action": "stop"}));
    assert_eq!(stopped["type"], "reply", "a page that watches nothing was refused a stop on a canary whose session is not live: {stopped}");
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(the_log_of(&fixture, &parked), before, "stopping the canary of a session that is not live resumed that session");
    let meta = resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), &parked).map(|meta| meta.state.as_str());
    assert_eq!(meta, Some("detached"), "stopping the canary of a session that is not live moved the session");
    assert_eq!(provider.requests().len(), 1, "stopping the canary of a session that is not live sent the model a turn");
}
