mod common;

use common::{FakeProvider, Fixture, Reply};
#[path = "common/reads.rs"]
mod reads;

fn children(fixture: &Fixture) -> usize {
    reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .filter(|entry| {
            reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .next()
                .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .is_some_and(|start| start["payload"]["parent_session"].is_string())
        })
        .count()
}

fn install(fixture: &Fixture, name: &str, extra: &str) {
    let mode = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&mode).unwrap();
    std::fs::write(mode.join("full.md"), "Work briefly.\n").unwrap();
    std::fs::write(
        mode.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Short work\"\nlicense = \"AGPL-3.0\"\n\n\
             [layers]\nfull = \"full.md\"\n\n[policy]\nenforce_gates = []\n{extra}"
        ),
    )
    .unwrap();
}

fn spawned_in(tag: &str, mode: &str, wait: bool) -> (Fixture, Vec<serde_json::Value>, String) {
    let fixture = Fixture::new(tag);
    install(&fixture, "short", "");
    install(&fixture, "broken", "max_turns = 0\n");
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &{ let mut call = serde_json::json!({"goal": "look around", "mode": mode, "wait": wait}); if !wait { call["canary"] = serde_json::json!({"expected_sec": 60}); } call }.to_string()),
        Reply::text("REPORT: looked."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "--no-setup", "get a second opinion"]);
    let events = fixture.events();
    (fixture, events, run.all())
}

fn spawn_result(events: &[serde_json::Value]) -> serde_json::Value {
    events
        .iter()
        .find(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Spawn")
        .cloned()
        .unwrap_or_else(|| panic!("the Spawn call never answered, so nothing is measured: {events:#?}"))
}

#[test]
fn the_control_a_child_in_an_installed_mode_starts() {
    let (fixture, events, said) = spawned_in("spawnmode-control", "short", true);
    assert_eq!(children(&fixture), 1, "the control failed: no child started in an installed mode:\n{said}");
    assert_eq!(spawn_result(&events)["payload"]["success"], true, "{said}");
}

#[test]
fn a_spawn_naming_a_mode_that_is_not_installed_starts_nothing_and_says_so() {
    let (fixture, events, said) = spawned_in("spawnmode-typo", "shrot", true);
    let result = spawn_result(&events);
    assert_eq!(children(&fixture), 0, "a child started with no mode when the mode it named is not installed:\n{said}");
    assert_eq!(result["payload"]["success"], false, "{result:#}");
    assert!(result.to_string().contains("shrot"), "the refusal does not name the mode it could not find: {result:#}");
}

#[test]
fn a_spawn_naming_a_mode_that_does_not_load_starts_nothing_and_says_why() {
    let (fixture, events, said) = spawned_in("spawnmode-broken", "broken", true);
    let result = spawn_result(&events);
    assert_eq!(children(&fixture), 0, "a child started with no mode when its mode failed to load:\n{said}");
    assert_eq!(result["payload"]["success"], false, "{result:#}");
    assert!(result.to_string().contains("max_turns"), "the refusal does not say why the mode did not load: {result:#}");
}

#[test]
fn a_background_spawn_naming_a_mode_that_is_not_installed_starts_nothing_and_says_so() {
    let (fixture, events, said) = spawned_in("spawnmode-background", "shrot", false);
    let result = spawn_result(&events);
    assert_eq!(children(&fixture), 0, "a background child started with no mode when the mode it named is not installed:\n{said}");
    assert_eq!(result["payload"]["success"], false, "{result:#}");
    assert!(result.to_string().contains("shrot"), "the refusal does not name the mode it could not find: {result:#}");
}

#[test]
fn a_short_mode_name_is_not_answered_with_another_modes_load_fault() {
    let (_fixture, events, _said) = spawned_in("spawnmode-short", "ok", true);
    let result = spawn_result(&events);
    assert_eq!(result["payload"]["success"], false, "{result:#}");
    assert!(
        result.to_string().contains("no mode named `ok`") && !result.to_string().contains("max_turns"),
        "a Spawn naming `ok`, which is not installed, was answered with the load fault of `broken`, whose text holds the letters: {result:#}"
    );
}
