mod common;

use common::Fixture;

fn configured(tag: &str) -> (Fixture, std::path::PathBuf) {
    let fixture = Fixture::new(tag);
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"home/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"home-key-0001\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
    );
    let team = fixture.root.join("team.toml");
    std::fs::write(
        &team,
        "[model]\nbackend = \"custom\"\nid = \"team/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"team-key-0002\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
    )
    .unwrap();
    (fixture, team)
}

fn sessions(fixture: &Fixture) -> usize {
    common::reads::absent_or_list(&fixture.home().join("sessions")).len()
}

fn model_of(fixture: &Fixture, said: &str) -> String {
    let session = said
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("no session was named: {said}"))
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let log = common::reads::absent_or_read(&fixture.home().join("sessions").join(session).join("events.jsonl"));
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "session_start")
        .and_then(|event| event["payload"]["model_id"].as_str().map(str::to_string))
        .unwrap_or_default()
}

#[test]
fn a_run_given_a_file_the_running_daemon_does_not_read_is_refused_and_starts_nothing() {
    let (fixture, team) = configured("config-daemon-differs");
    let _daemon = fixture.start_daemon();
    let before = sessions(&fixture);
    let run = fixture.cli(&["run", "--detach", "--no-setup", "--config", team.to_str().unwrap()]);
    let said = run.all();
    let _ = fixture.cli(&["daemon", "stop"]);
    assert_eq!(run.code, Some(3), "a run whose configuration the daemon does not read was not refused as a configuration error: {said}");
    assert!(
        said.contains("team.toml") && said.contains("config.toml") && said.contains("resolute daemon stop"),
        "the refusal does not name both files and how to switch: {said}"
    );
    assert_eq!(sessions(&fixture), before, "a session was started under a configuration nobody asked for: {said}");
}

#[test]
fn a_plain_run_is_not_put_on_the_file_an_earlier_run_started_the_daemon_with() {
    let (fixture, team) = configured("config-daemon-sticky");
    let first = fixture.cli(&["run", "--detach", "--no-setup", "--config", team.to_str().unwrap()]);
    assert!(first.ok, "the control failed: a run that starts the daemon on its own file was refused: {}", first.all());
    assert_eq!(model_of(&fixture, &first.stdout), "team/model", "the control failed: the first run did not run under the file it was given");
    let plain = fixture.cli(&["run", "--detach", "--no-setup"]);
    let said = plain.all();
    let _ = fixture.cli(&["daemon", "stop"]);
    assert_eq!(plain.code, Some(3), "a plain run was put on the file an earlier run started the daemon with: {said}");
    assert!(said.contains("team.toml"), "the refusal does not name the file the daemon reads: {said}");
}

#[test]
fn control_a_run_asking_for_the_file_the_daemon_reads_starts() {
    let (fixture, _team) = configured("config-daemon-same");
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let said = run.all();
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(run.ok, "a run under the daemon's own configuration was refused: {said}");
    assert_eq!(model_of(&fixture, &run.stdout), "home/model", "{said}");
}
