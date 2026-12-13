mod common;

use common::Fixture;

fn timestamp(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> String {
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[test]
fn invalid_calendar_fields_are_refused() {
    let mut accepted = Vec::new();
    for (year, month, day, hour, minute, second) in [
        (2025, 2, 29, 0, 0, 0), (2024, 2, 30, 0, 0, 0),
        (1900, 2, 29, 0, 0, 0), (2000, 2, 31, 0, 0, 0),
        (2025, 4, 31, 0, 0, 0), (2025, 6, 31, 0, 0, 0),
        (2025, 9, 31, 0, 0, 0), (2025, 11, 31, 0, 0, 0),
        (2025, 1, 1, -1, 0, 0), (2025, 1, 1, 0, -1, 0),
        (2025, 1, 1, 0, 0, -1), (-1, 1, 1, 0, 0, 0),
        (2025, 0, 1, 0, 0, 0), (2025, 1, 0, 0, 0, 0),
        (2025, 1, 1, 24, 0, 0), (2025, 1, 1, 0, 60, 0),
        (2025, 1, 1, 0, 0, 61),
    ] {
        let text = timestamp(year, month, day, hour, minute, second);
        if let Some(epoch) = resolute::events::clock::epoch_from_iso8601(&text) {
            accepted.push((text, epoch));
        }
    }
    assert!(accepted.is_empty(), "invalid calendar fields were accepted: {accepted:?}");
    for (year, month, day) in [(2000, 2, 29), (2024, 2, 29), (1900, 2, 28), (2025, 4, 30), (2025, 12, 31)] {
        let text = timestamp(year, month, day, 23, 59, 59);
        let epoch = resolute::events::clock::epoch_from_iso8601(&text).unwrap();
        assert_eq!(resolute::events::clock::iso8601(epoch), text);
    }
}

#[test]
fn a_help_token_consumed_as_an_option_value_is_saved_as_text() {
    for body in ["--help", "-h"] {
        let fixture = Fixture::new("help-token-body");
        let created = fixture.cli(&["prompt", "new", "Example", "--category", "notes", "--body", body]);
        assert!(created.ok, "{}", created.all());
        let shown = fixture.cli(&["prompt", "show", "1", "--json"]);
        assert!(shown.ok, "an option value was treated as help instead of creating the prompt: {}\n{}", created.all(), shown.all());
        let document: serde_json::Value = serde_json::from_str(&shown.stdout).unwrap();
        assert_eq!(document["body"], body);
        let help = fixture.cli(&["prompt", "new", "--help"]);
        assert!(help.ok && help.all().contains("Usage:"), "{}", help.all());
    }
}

#[test]
fn an_automation_without_a_mode_shows_the_configured_default() {
    let fixture = Fixture::new("automation-default-mode");
    fixture.write_config("default_mode='deep-reasoning'\n[dashboard]\nenabled=false\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let store = resolute::storage::automations::Automations::at(layout.automations(), Default::default()).unwrap();
    let inherited = store.create(&resolute::storage::automations::Draft {
        name: "Inherited mode".into(), enabled: false, cron: "0 9 * * *".into(),
        instructions: "Report status".into(), delivery: "dashboard".into(), ..Default::default()
    }).unwrap();
    let explicit = store.create(&resolute::storage::automations::Draft {
        name: "Explicit mode".into(), enabled: false, cron: "0 9 * * *".into(),
        instructions: "Report status".into(), delivery: "dashboard".into(), mode: "standard".into(), ..Default::default()
    }).unwrap();
    let _daemon = fixture.start_daemon();
    let shown = fixture.cli(&["automations", "show", &inherited.to_string()]);
    assert!(shown.ok, "{}", shown.all());
    assert!(shown.stdout.contains("Mode        deep-reasoning"), "{}", shown.all());
    let other = fixture.root.join("other-project");
    std::fs::create_dir_all(other.join(".resolute")).unwrap();
    std::fs::write(other.join(".resolute/config.toml"), "default_mode='standard'\n").unwrap();
    let elsewhere = fixture.cli(&["--project", other.to_str().unwrap(), "automations", "show", &inherited.to_string()]);
    assert!(elsewhere.ok && elsewhere.stdout.contains("Mode        deep-reasoning"), "{}", elsewhere.all());
    let control = fixture.cli(&["automations", "show", &explicit.to_string()]);
    assert!(control.ok && control.stdout.contains("Mode        standard"), "{}", control.all());
    for configured in ["none", "absent-mode"] {
        fixture.write_config(&format!("default_mode='{configured}'\n[dashboard]\nenabled=false\n"));
        let inactive = fixture.cli(&["automations", "show", &inherited.to_string()]);
        assert!(inactive.ok && inactive.stdout.contains("Mode        none"), "{}", inactive.all());
    }
}

#[test]
fn the_configured_starting_model_is_listed_without_a_manifest() {
    let fixture = Fixture::new("configured-model-list");
    fixture.write_config("[model]\nbackend='custom'\nid='configured-example'\nlicense_class='own'\nbase_url='http://127.0.0.1:9/v1'\n");
    let default = fixture.cli(&["models", "default"]);
    assert!(default.ok && default.stdout.contains("configured-example"), "{}", default.all());
    let listed = fixture.cli(&["models", "list"]);
    assert!(listed.ok, "{}", listed.all());
    assert!(listed.stdout.contains("configured-example") && !listed.stdout.contains("No models configured"), "{}", listed.all());
    let json = fixture.cli(&["models", "list", "--json"]);
    assert!(json.ok, "{}", json.all());
    let document: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    assert!(document["models"].as_array().unwrap().iter().any(|model| model["id"] == "configured-example"), "{document}");
    assert_eq!(document["models"][0]["license_class"], "own");
    assert_eq!(document["models"][0]["adapter"], resolute::gateway::AdapterId::OpenAiCompat.as_str());
    let added = fixture.cli(&["models", "add", "--backend", "openai", "--id", "configured-example", "--name", "Stored", "--window", "8000"]);
    assert!(added.ok, "{}", added.all());
    let again = fixture.cli(&["models", "list", "--json"]);
    let document: serde_json::Value = serde_json::from_str(&again.stdout).unwrap();
    assert_eq!(document["models"].as_array().unwrap().len(), 1, "{document}");
    assert_eq!(document["models"][0]["name"], "Stored");
}

#[test]
fn an_unreadable_inherited_mode_keeps_the_automation_visible() {
    let fixture = Fixture::new("automation-unknown-mode");
    fixture.write_config("default_mode='deep-reasoning'\n[dashboard]\nenabled=false\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let store = resolute::storage::automations::Automations::at(layout.automations(), Default::default()).unwrap();
    let id = store.create(&resolute::storage::automations::Draft {
        name: "Visible record".into(), enabled: false, cron: "0 9 * * *".into(),
        instructions: "Keep these instructions visible".into(), delivery: "dashboard".into(), ..Default::default()
    }).unwrap();
    let _daemon = fixture.start_daemon();
    let project_config = fixture.project().join(".resolute/config.toml");
    std::fs::create_dir_all(project_config.parent().unwrap()).unwrap();
    std::fs::write(project_config, "[broken\n").unwrap();
    let elsewhere = fixture.root.join("reader-project");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let shown = fixture.cli(&["--project", elsewhere.to_str().unwrap(), "automations", "show", &id.to_string()]);
    assert!(shown.stdout.contains("Visible record") && shown.stdout.contains("Keep these instructions visible"), "{}", shown.all());
    assert!(shown.stdout.contains("Mode        unknown:"), "{}", shown.all());
    assert_eq!(shown.code(), 1, "{}", shown.all());
}
