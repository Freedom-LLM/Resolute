mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

#[test]
fn an_alert_queued_while_the_session_was_idle_is_logged_at_the_time_it_fired() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Second.")]);
    let fixture = Fixture::new("canary-sampled-time");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let first = fixture.cli_stdin(&["run", "--no-setup"], "first\n");
    fixture.stop_daemon();
    let id = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .unwrap_or_else(|| panic!("the control failed: no session:\n{}", first.all()));

    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::write(fixture.project().join("build.log"), "building").unwrap();
    let args: serde_json::Map<String, Value> = [
        ("action".to_string(), json!("create")),
        ("name".to_string(), json!("build_watch")),
        ("target_type".to_string(), json!("file")),
        ("target".to_string(), json!(fixture.project().join("build.log").display().to_string())),
        ("interval_sec".to_string(), json!(5)),
        ("metrics".to_string(), json!(["size_bytes"])),
        ("completion_criteria".to_string(), json!(["file_stalled=99"])),
    ]
    .into_iter()
    .collect();
    resolute::tools::canary::actions::run(&layout, resolute::storage::perms::Policy::default(), &id, None, resolute::tools::canary::actions::By::Operator, &args)
        .expect("a canary for the session");
    let mut canary = resolute::tools::canary::state::for_agent(&layout, None).into_iter().find(|canary| canary.name == "build_watch").expect("the canary");
    let fired = "2026-01-02T03:04:05Z";
    canary.pending.push(json!({
        "type": "canary_alert",
        "ts": fired,
        "payload": {"canary_id": canary.id, "canary_name": "build_watch", "alert": "file_stalled", "alert_value": "3"},
    }));
    resolute::tools::canary::state::save(&layout, resolute::storage::perms::Policy::default(), &canary).unwrap();

    let events = fixture.home().join("sessions").join(&id).join("events.jsonl");
    let daemon = fixture.start_daemon();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < until && !common::reads::must_read(&events).contains("\"canary_alert\"") {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    fixture.stop_daemon();
    drop(daemon);
    let second = common::reads::must_read(&events);
    let log: Vec<Value> = second
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let alert = log
        .iter()
        .find(|event| event["type"] == "canary_alert")
        .unwrap_or_else(|| panic!("the resumed turn did not take up the queued alert:\n{second}"));
    println!("alert logged with ts {}", alert["ts"]);
    assert_eq!(
        alert["ts"], fired,
        "the alert is logged at the time the session took it up, not the time it fired: {alert}"
    );
}
