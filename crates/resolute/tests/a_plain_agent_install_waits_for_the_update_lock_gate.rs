mod common;

use common::Fixture;

const SESSION: &str = "s_0123456789abcdef0123456789abcdef";

fn plain_directory(fixture: &Fixture, name: &str, version: &str) -> String {
    let dir = fixture.project().join(format!("plain-{version}")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"{version}\"\nsummary = \"a stand-in for a gate\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"stand-in\"\npersona = \"a stand-in for a gate\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    dir.display().to_string()
}

fn install(fixture: &Fixture, path: &str) -> common::Run {
    fixture.cli_stdin(&["agent", "install", path], "scout\n")
}

fn installed_version(fixture: &Fixture, name: &str) -> String {
    let text = common::reads::absent_or_read(&fixture.home().join("agents").join(name).join("resolute.toml"));
    text.lines().find(|line| line.starts_with("version")).unwrap_or_default().to_string()
}

#[test]
fn gate_a_plain_directory_install_waits_for_the_update_lock_the_updater_takes() {
    let fixture = Fixture::new("plain-install-lock");
    let first = install(&fixture, &plain_directory(&fixture, "scout", "1.0.0"));
    assert!(first.ok, "the control failed: the first install: {}", first.all());
    assert!(installed_version(&fixture, "scout").contains("1.0.0"), "the control failed: the first install did not land");
    let layout = resolute::storage::Layout::at(fixture.home());
    let held = resolute::agents::index::update_lock(&layout, "scout").expect("the lock is taken");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        drop(held);
    });
    let started = std::time::Instant::now();
    let second = install(&fixture, &plain_directory(&fixture, "scout", "2.0.0"));
    let waited = started.elapsed();
    releaser.join().unwrap();
    assert!(second.ok, "{}", second.all());
    assert!(waited >= std::time::Duration::from_millis(1000), "the install wrote in place while the update lock was held ({waited:?})");
    assert!(installed_version(&fixture, "scout").contains("2.0.0"), "the control failed: the install did not land after the lock was let go");
}

#[test]
fn gate_a_plain_directory_install_is_refused_while_a_session_of_the_agent_runs_and_names_it() {
    let fixture = Fixture::new("plain-install-session");
    let first = install(&fixture, &plain_directory(&fixture, "scout", "1.0.0"));
    assert!(first.ok, "the control failed: the first install: {}", first.all());
    let dir = fixture.home().join("sessions").join(SESSION);
    std::fs::create_dir_all(&dir).unwrap();
    let project = fixture.project().display().to_string();
    let events = [
        serde_json::json!({"payload": {"agent": "scout", "model_id": "test/model", "project_path": project, "pid": 1}, "seq": 0, "session": SESSION, "ts": resolute::events::clock::iso8601(1_000_000_000), "type": "session_start"}),
        serde_json::json!({"payload": {"from_state": "created", "reason": "operator_initiated", "to_state": "running"}, "seq": 1, "session": SESSION, "ts": resolute::events::clock::iso8601(1_000_000_001), "type": "session_state_change"}),
    ];
    std::fs::write(dir.join("events.jsonl"), events.iter().map(|event| format!("{event}\n")).collect::<String>()).unwrap();
    let second = install(&fixture, &plain_directory(&fixture, "scout", "2.0.0"));
    let said = second.all();
    assert!(!second.ok, "an install went ahead in place under a running session: {said}");
    assert!(said.contains(SESSION), "the refusal does not name the session: {said}");
    assert!(installed_version(&fixture, "scout").contains("1.0.0"), "the folder was rewritten under the running session");
}

#[test]
fn gate_a_migration_script_past_the_ceiling_is_refused_at_install_and_named() {
    let fixture = Fixture::new("plain-install-big-migrate");
    let dir = plain_directory(&fixture, "scout", "1.0.0");
    std::fs::write(std::path::Path::new(&dir).join("migrate.sh"), vec![b'#'; 200 * 1024]).unwrap();
    let run = install(&fixture, &dir);
    let said = run.all();
    assert!(!run.ok, "an install carried a migration script no update could run: {said}");
    assert!(said.contains("migrate.sh"), "the refusal does not name the file: {said}");
    assert!(!fixture.home().join("agents").join("scout").exists(), "the refused install left a folder behind");
}
