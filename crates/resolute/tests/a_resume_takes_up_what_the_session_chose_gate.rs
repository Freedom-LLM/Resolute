mod common;

use common::Fixture;

fn fixture(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n",
    );
    fixture
}

fn install_other_model(fixture: &Fixture) -> std::path::PathBuf {
    let dir = fixture.home().join("models").join("other_model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        "[model]\nid = \"other/model\"\nname = \"other\"\nbackend = \"openai_compat\"\n\
         license_class = \"open_weights\"\n\n[connection]\nconfig_key = \"otherprov\"\n\n\
         [context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n",
    )
    .unwrap();
    dir
}

fn the_session(fixture: &Fixture) -> String {
    let sessions: Vec<String> = std::fs::read_dir(fixture.home().join("sessions"))
        .expect("the sessions directory")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("s_"))
        .collect();
    assert_eq!(sessions.len(), 1, "one session was expected: {sessions:?}");
    sessions[0].clone()
}

fn log_of(fixture: &Fixture, session: &str) -> Vec<serde_json::Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(session).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn last_of<'a>(log: &'a [serde_json::Value], kind: &str) -> Option<&'a serde_json::Value> {
    log.iter().rev().find(|event| event["type"] == kind)
}

#[test]
fn a_resumed_session_runs_the_modes_its_log_names_and_restarts_their_gate_cycle() {
    let fixture = fixture("resume-modes");
    let first = fixture.cli_stdin(&["run", "--no-setup"], "/mode deep-reasoning\n");
    fixture.stop_daemon();
    let session = the_session(&fixture);
    let before = log_of(&fixture, &session);
    assert_eq!(
        last_of(&before, "mode_change").map(|e| e["payload"]["stack"].clone()),
        Some(serde_json::json!(["deep-reasoning"])),
        "the control failed: the first run did not record the mode:\n{}",
        first.all()
    );

    let resumed = fixture.cli_stdin(&["resume", &session, "--no-setup"], "/mode\n");
    assert!(
        resumed.all().contains("Modes active again, as before the resume: deep-reasoning."),
        "the resume did not say it took the modes up again:\n{}",
        resumed.all()
    );
    assert!(
        !resumed.all().contains("Active: none"),
        "the resumed session runs no mode while its log names deep-reasoning:\n{}",
        resumed.all()
    );
    assert!(
        resumed.all().contains("Gate: SCOPE"),
        "the resumed mode does not run its gates:\n{}",
        resumed.all()
    );
}

#[test]
fn a_gate_the_log_names_past_the_first_is_recorded_as_started_again() {
    let fixture = fixture("resume-gate");
    let _ = fixture.cli_stdin(&["run", "--no-setup"], "/mode deep-reasoning\n");
    fixture.stop_daemon();
    let session = the_session(&fixture);
    let seq = log_of(&fixture, &session).last().and_then(|e| e["seq"].as_u64()).unwrap_or(0) + 1;
    let event = resolute::events::Event::new(seq, resolute::events::clock::now_iso8601(), &session, "gate_change", serde_json::json!({"from_gate":"SCOPE", "to_gate":"INTEL", "mode":"deep-reasoning", "trigger":"mode_rule"}).as_object().unwrap().clone());
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::events::log::EventLog::open(&layout, &session, Default::default(), 4096).unwrap().append(event).unwrap();

    let resumed = fixture.cli_stdin(&["resume", &session, "--no-setup"], "");
    let after = log_of(&fixture, &session);
    let restarted = last_of(&after, "gate_change").map(|e| e["payload"].clone());
    assert_eq!(
        restarted,
        Some(serde_json::json!({"from_gate": "INTEL", "to_gate": "SCOPE", "mode": "deep-reasoning", "trigger": "mode_rule"})),
        "the resumed gate cycle starts at SCOPE and the log still says INTEL:\n{}",
        resumed.all()
    );
    assert!(
        resumed.all().contains("was at gate INTEL"),
        "the operator was not told the gate cycle starts again:\n{}",
        resumed.all()
    );
}

#[test]
fn rebel_mode_is_off_after_a_resume_and_the_log_records_its_end() {
    let fixture = fixture("resume-rebel");
    let first = fixture.cli_stdin(&["run", "--no-setup"], "/rebel\nREBEL\n");
    fixture.stop_daemon();
    let session = the_session(&fixture);
    let before = log_of(&fixture, &session);
    assert_eq!(
        last_of(&before, "mode_change").map(|e| e["payload"]["action"].clone()),
        Some(serde_json::json!("activate")),
        "the control failed: Rebel Mode was not turned on:\n{}",
        first.all()
    );

    let resumed = fixture.cli_stdin(&["resume", &session, "--no-setup"], "/rebel status\n");
    let after = log_of(&fixture, &session);
    let ended = last_of(&after, "mode_change").map(|e| e["payload"].clone());
    assert_eq!(
        ended,
        Some(serde_json::json!({"action": "deactivate", "mode": "rebel", "stack": []})),
        "Rebel Mode is off after the resume and the log still reads as if it were on:\n{}",
        resumed.all()
    );
    assert!(
        resumed.all().contains("Rebel Mode is off."),
        "Rebel Mode came back on without its typed confirmation:\n{}",
        resumed.all()
    );
}

#[test]
fn context_management_turned_off_stays_off_across_a_resume() {
    let fixture = fixture("resume-context");
    let _ = fixture.cli_stdin(&["run", "--no-setup"], "/context off\n");
    fixture.stop_daemon();
    let session = the_session(&fixture);
    let before = log_of(&fixture, &session);
    assert!(
        last_of(&before, "context_toggle").is_some(),
        "the control failed: /context off was not recorded"
    );
    let resumed = fixture.cli_stdin(&["resume", &session, "--no-setup"], "/context\n");
    assert!(
        resumed.all().contains("Context Management: OFF"),
        "`/context off` holds for the rest of the session, and a resume turned it back on:\n{}",
        resumed.all()
    );
}

#[test]
fn a_resumed_session_serves_the_model_it_was_switched_to() {
    let fixture = fixture("resume-model");
    install_other_model(&fixture);
    let first = fixture.cli_stdin(&["run", "--no-setup"], "/model other/model\n/model\n");
    fixture.stop_daemon();
    let session = the_session(&fixture);
    let before = log_of(&fixture, &session);
    assert_eq!(
        last_of(&before, "model_change").map(|e| e["payload"]["to_model"].clone()),
        Some(serde_json::json!("other/model")),
        "the control failed: the switch was not recorded:\n{}",
        first.all()
    );
    let resumed = fixture.cli_stdin(&["resume", &session, "--no-setup"], "/model\n");
    assert!(
        resumed.all().contains("Serving: other/model"),
        "the resumed session serves the configured default, not the model it was switched to:\n{}",
        resumed.all()
    );
    let after = log_of(&fixture, &session);
    assert_eq!(
        after.iter().filter(|e| e["type"] == "model_change").count(),
        1,
        "a resume that serves the recorded model recorded a switch it did not make"
    );
}

#[test]
fn a_model_the_machine_no_longer_has_is_recorded_as_left_behind() {
    let fixture = fixture("resume-model-gone");
    let installed = install_other_model(&fixture);
    let _ = fixture.cli_stdin(&["run", "--no-setup"], "/model other/model\n/model\n");
    fixture.stop_daemon();
    let session = the_session(&fixture);
    std::fs::remove_dir_all(installed).unwrap();
    let resumed = fixture.cli_stdin(&["resume", &session, "--no-setup"], "/model\n");
    assert!(
        resumed.all().contains("Serving: test/model"),
        "the control failed: the resume did not fall back to the configured model:\n{}",
        resumed.all()
    );
    let after = log_of(&fixture, &session);
    let switched = last_of(&after, "model_change").map(|e| e["payload"].clone()).unwrap_or_default();
    assert_eq!(
        (switched["from_model"].clone(), switched["to_model"].clone(), switched["operator_initiated"].clone()),
        (serde_json::json!("other/model"), serde_json::json!("test/model"), serde_json::json!(false)),
        "the resumed session serves test/model and the log still names other/model:\n{}",
        resumed.all()
    );
}
