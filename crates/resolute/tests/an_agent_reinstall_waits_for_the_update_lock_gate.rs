mod common;

use common::Fixture;

const SESSION: &str = "s_0123456789abcdef0123456789abcdef";

fn package(fixture: &Fixture, name: &str, version: &str) -> String {
    let dir = fixture.project().join(format!("pkg-{name}-{version}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[contribution]\ntype = \"agent\"\nname = \"{name}\"\nversion = \"{version}\"\nsummary = \"a stand-in for a gate\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
             [agent]\nname = \"{name}\"\nversion = \"{version}\"\nsummary = \"a stand-in for a gate\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"stand-in\"\npersona = \"a stand-in for a gate\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("AGENT.md"), format!("# {name} {version}\n")).unwrap();
    let packaged = fixture.cli(&["package", dir.to_str().unwrap()]);
    assert!(packaged.ok, "the control failed: the package could not be made: {}", packaged.all());
    dir.display().to_string()
}

fn install(fixture: &Fixture, path: &str) -> common::Run {
    fixture.cli_stdin(&["agent", "install", path, "--allow-unverified"], "scout\n")
}

fn installed_version(fixture: &Fixture, name: &str) -> String {
    let text = common::reads::absent_or_read(&fixture.home().join("agents").join(name).join("resolute.toml"));
    text.lines().find(|line| line.starts_with("version")).unwrap_or_default().to_string()
}

fn a_session_of_scout_running(fixture: &Fixture) {
    let dir = fixture.home().join("sessions").join(SESSION);
    std::fs::create_dir_all(&dir).unwrap();
    let project = fixture.project().display().to_string();
    let events = [
        serde_json::json!({"payload": {"agent": "scout", "model_id": "test/model", "project_path": project, "pid": 1}, "seq": 0, "session": SESSION, "ts": &resolute::events::clock::iso8601(1_601_510_400), "type": "session_start"}),
        serde_json::json!({"payload": {"from_state": "created", "reason": "operator_initiated", "to_state": "running"}, "seq": 1, "session": SESSION, "ts": &resolute::events::clock::iso8601(1_601_510_401), "type": "session_state_change"}),
    ];
    std::fs::write(dir.join("events.jsonl"), events.iter().map(|event| format!("{event}\n")).collect::<String>()).unwrap();
}

#[test]
fn gate_a_reinstall_is_refused_while_a_session_of_the_agent_runs_and_names_it() {
    let fixture = Fixture::new("reinstall-session");
    let first = install(&fixture, &package(&fixture, "scout", "1.0.0"));
    assert!(first.ok, "the control failed: the first install: {}", first.all());
    a_session_of_scout_running(&fixture);
    let second = install(&fixture, &package(&fixture, "scout", "2.0.0"));
    let said = second.all();
    assert!(!second.ok, "a reinstall went ahead under a running session: {said}");
    assert!(said.contains(SESSION), "the refusal does not name the session: {said}");
    assert!(installed_version(&fixture, "scout").contains("1.0.0"), "the folder was swapped under the running session");
}

#[test]
fn gate_a_reinstall_waits_for_the_update_lock_the_updater_takes() {
    let fixture = Fixture::new("reinstall-lock");
    let first = install(&fixture, &package(&fixture, "scout", "1.0.0"));
    assert!(first.ok, "the control failed: the first install: {}", first.all());
    let layout = resolute::storage::Layout::at(fixture.home());
    let held = resolute::agents::index::update_lock(&layout, "scout").expect("the lock is taken");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        drop(held);
    });
    let started = std::time::Instant::now();
    let second = install(&fixture, &package(&fixture, "scout", "2.0.0"));
    let waited = started.elapsed();
    releaser.join().unwrap();
    assert!(second.ok, "{}", second.all());
    assert!(waited >= std::time::Duration::from_millis(1000), "the reinstall swapped the folder while the update lock was held ({waited:?})");
    assert!(installed_version(&fixture, "scout").contains("2.0.0"), "the control failed: the reinstall did not land after the lock was let go");
}
