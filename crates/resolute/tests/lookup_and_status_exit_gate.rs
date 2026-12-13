mod common;

use common::Fixture;

#[test]
fn an_absent_usage_session_exits_not_found() {
    let fixture = Fixture::new("usage-absent-exit");
    for args in [&["usage", "s_nosuchsession"][..], &["usage", "s_nosuchsession", "--json"][..]] {
        let run = fixture.cli(args);
        assert_eq!(run.code(), 5, "{}", run.all());
    }
}

#[test]
fn an_explicit_missing_configuration_exits_config_error() {
    let fixture = Fixture::new("explicit-config-exit");
    let missing = fixture.root.join("absent.toml");
    let run = fixture.cli(&["--config", missing.to_str().unwrap(), "config", "show"]);
    assert_eq!(run.code(), 3, "{}", run.all());
}

#[test]
fn undoing_in_a_session_this_machine_does_not_hold_exits_not_found_and_names_the_listing() {
    let fixture = Fixture::new("undo-absent-session-exit");
    let undone = fixture.cli(&["undo", "1", "--session", "s_not_on_this_machine"]);
    assert_eq!(undone.code(), 5, "an undo in a session that is not there exits as if something else went wrong: {}", undone.all());
    assert!(undone.all().contains("There is no session s_not_on_this_machine") && undone.all().contains("resolute sessions --all"), "{}", undone.all());
}

#[test]
fn removing_an_absent_memory_topic_exits_not_found() {
    let fixture = Fixture::new("memory-remove-exit");
    let show = fixture.cli(&["memory", "show", "absent"]);
    assert_eq!(show.code(), 5, "{}", show.all());
    let remove = fixture.cli(&["memory", "remove", "absent"]);
    assert_eq!(remove.code(), 5, "{}", remove.all());
    let invalid = fixture.cli(&["memory", "remove", "../invalid"]);
    assert_eq!(invalid.code(), 1, "{}", invalid.all());
}

fn status_fixture() -> Fixture {
    let fixture = Fixture::new("held-status-exit");
    let agent = fixture.home().join("agents/scout");
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(agent.join("resolute.toml"), "[agent]\nname='scout'\nversion='1.0.0'\nsummary='Reads sources.'\nlicense='AGPL-3.0'\n[identity]\nrole='helper'\npersona='Reads sources.'\n[runtime]\nmodel='test/model'\n[memory]\nscope='agent'\n[schedule]\ntype='event-driven'\n").unwrap();
    let clean = fixture.cli(&["agent", "status", "scout"]);
    assert_eq!(clean.code(), 0, "{}", clean.all());
    fixture
}

#[test]
fn unreadable_held_wakes_make_agent_status_fail() {
    let fixture = status_fixture();
    std::fs::create_dir(fixture.home().join("agents/scout/waiting_wakes.jsonl")).unwrap();
    let run = fixture.cli(&["agent", "status", "scout"]);
    assert!(run.all().contains("held wakes:       cannot be read"), "{}", run.all());
    assert_eq!(run.code(), 1, "{}", run.all());
}

#[test]
fn malformed_held_wakes_make_agent_status_fail() {
    let fixture = status_fixture();
    std::fs::write(fixture.home().join("agents/scout/waiting_wakes.jsonl"), "not a wake\n").unwrap();
    let run = fixture.cli(&["agent", "status", "scout"]);
    assert!(run.all().contains("do not read as a wake"), "{}", run.all());
    assert_eq!(run.code(), 1, "{}", run.all());
}

#[test]
fn removing_an_absent_signing_key_exits_not_found() {
    let fixture = Fixture::new("key-remove-exit");
    let run = fixture.cli(&["keys", "remove", "absent"]);
    assert_eq!(run.code(), 5, "{}", run.all());
    let invalid = fixture.cli(&["keys", "remove", "../invalid"]);
    assert_eq!(invalid.code(), 1, "{}", invalid.all());
}

#[test]
fn unreadable_memory_warnings_make_agent_status_fail() {
    let fixture = status_fixture();
    std::fs::create_dir(fixture.home().join("agents/updates.jsonl")).unwrap();
    let run = fixture.cli(&["agent", "status", "scout"]);
    assert!(run.all().contains("memory warning:   cannot be read"), "{}", run.all());
    assert_eq!(run.code(), 1, "{}", run.all());
}
