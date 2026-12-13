mod common;

use common::{FakeProvider, Fixture, Reply};

fn root_key(key: &str, value: &str, provider: &FakeProvider) -> String {
    format!("{key} = \"{value}\"\n{}", model_config(provider))
}

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_mode(fixture: &Fixture, name: &str, extra: &str) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n\
             [layers]\nfull = \"full.md\"\n\
             [policy]\nenforce_gates = []\n{extra}"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn install_conflicting_mode(fixture: &Fixture, name: &str, temperature: f64) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n\
             touched_fields = [\"temperature\"]\n\
             [layers]\nfull = \"full.md\"\n\
             [sampling]\ntemperature = {temperature}\n\
             [policy]\nenforce_gates = []\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

#[test]
fn a_modes_temperature_reaches_the_provider() {
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    let fixture = Fixture::new("sampling-control");
    fixture.write_config(&model_config(&provider));
    install_mode(&fixture, "careful", "[sampling]\ntemperature = 0.2\n");

    fixture.cli(&["run", "--mode", "careful", "say something"]);

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    assert_eq!(
        sent[0]["temperature"].as_f64(),
        Some(0.2),
        "the mode's temperature never reached the wire: {}",
        sent[0]
    );
}

#[test]
fn a_temperature_nobody_declared_is_not_sent_at_all() {
    let provider = FakeProvider::start(vec![Reply::text("Understood.")]);
    let fixture = Fixture::new("sampling-absent");
    fixture.write_config(&root_key("default_mode", "none", &provider));

    fixture.cli(&["run", "say something"]);

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    assert!(
        sent[0].get("temperature").is_none() || sent[0]["temperature"].is_null(),
        "a temperature nobody declared was sent: {}",
        sent[0]
    );
}

#[test]
fn on_a_bare_config_no_sampling_value_ships_at_all() {
    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-bare-config");
    fixture.write_config(&model_config(&provider));

    fixture.cli(&["run", "say something"]);

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    assert_eq!(
        sent[0]["temperature"].as_f64(),
        None,
        "no mode is active on a bare config and nothing else sets a sampling \
         value, so a temperature nobody chose reached the model"
    );
}

#[test]
fn the_precedence_chain_holds_end_to_end() {
    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-config");
    fixture.write_config(&format!("{}temperature = 0.9\n", model_config(&provider)));
    fixture.cli(&["run", "say something"]);
    assert_eq!(
        provider.requests()[0]["temperature"].as_f64(),
        Some(0.9),
        "config's temperature did not reach the wire"
    );

    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-modewins");
    fixture.write_config(&format!("{}temperature = 0.9\n", model_config(&provider)));
    install_mode(&fixture, "careful", "[sampling]\ntemperature = 0.2\n");
    fixture.cli(&["run", "--mode", "careful", "say something"]);
    assert_eq!(
        provider.requests()[0]["temperature"].as_f64(),
        Some(0.2),
        "the mode did not take precedence over config"
    );
}

#[test]
fn a_default_mode_does_not_override_the_operators_own_config() {
    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-default");
    install_mode(&fixture, "careful", "[sampling]\ntemperature = 0.35\n");
    fixture.write_config(&format!(
        "{}temperature = 0.9\n",
        root_key("default_mode", "careful", &provider)
    ));

    fixture.cli(&["run", "say something"]);

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    assert_eq!(
        sent[0]["temperature"].as_f64(),
        Some(0.9),
        "a mode active only by default overrode the operator's own config"
    );
}

#[test]
fn a_default_mode_is_actually_activated() {
    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-active");
    install_mode(&fixture, "careful", "[sampling]\ntemperature = 0.35\n");
    fixture.write_config(&root_key("default_mode", "careful", &provider));

    let out = fixture.cli(&["run", "say something"]);

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    assert_eq!(
        sent[0]["temperature"].as_f64(),
        Some(0.35),
        "the default mode never activated: {}",
        out.all()
    );
}

#[test]
fn an_explicitly_chosen_mode_still_beats_config() {
    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-explicit");
    install_mode(&fixture, "careful", "[sampling]\ntemperature = 0.35\n");
    fixture.write_config(&format!(
        "{}temperature = 0.9\n",
        root_key("default_mode", "careful", &provider)
    ));

    fixture.cli(&["run", "--mode", "careful", "say something"]);

    assert_eq!(
        provider.requests()[0]["temperature"].as_f64(),
        Some(0.35),
        "an explicitly chosen mode must still take precedence over config"
    );
}

#[test]
fn a_modes_reasoning_effort_is_mapped_rather_than_passed_through() {
    let provider = FakeProvider::start(vec![Reply::text("ok")]);
    let fixture = Fixture::new("sampling-effort");
    fixture.write_config(&model_config(&provider));
    install_mode(
        &fixture,
        "thoughtful",
        "[sampling]\nreasoning_effort = \"high\"\n",
    );

    fixture.cli(&["run", "--mode", "thoughtful", "say something"]);

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    assert_eq!(
        sent[0]["reasoning_effort"].as_str(),
        Some("high"),
        "the mode's reasoning effort never reached the wire: {}",
        sent[0]
    );
}

#[test]
fn a_modes_per_turn_budget_narrows_the_turn_and_never_widens_it() {
    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            ("Read", r#"{"path":"a.txt"}"#.to_string()),
            ("Read", r#"{"path":"b.txt"}"#.to_string()),
            ("Read", r#"{"path":"c.txt"}"#.to_string()),
        ]),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("sampling-budget");
    fixture.write_config(&model_config(&provider));
    install_mode(&fixture, "frugal", "per_turn_budget = 2\n");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(fixture.project().join(name), "x\n").unwrap();
    }

    let run = fixture.cli(&["run", "--mode", "frugal", "read the three files"]);
    let events = fixture.events();
    let exceeded = events
        .iter()
        .filter(|e| e["type"].as_str() == Some("tool_budget_exceeded"))
        .count();
    assert!(
        exceeded > 0,
        "the mode's per-turn budget never bound; the turn ran to {} calls. {}",
        events
            .iter()
            .filter(|e| e["type"].as_str() == Some("tool_call"))
            .count(),
        run.all()
    );
}

#[test]
fn a_modes_turn_limit_stops_the_session_and_a_wider_one_does_not_lift_the_operators() {
    let reads = || {
        let mut replies: Vec<Reply> = (0..6).map(|_| Reply::tool("Read", r#"{"path":"a.txt"}"#)).collect();
        replies.push(Reply::text("Done."));
        replies
    };
    let count = |fixture: &Fixture| fixture.events().iter().filter(|e| e["type"].as_str() == Some("tool_call")).count();

    let provider = FakeProvider::start(reads());
    let fixture = Fixture::new("mode-turns");
    fixture.write_config(&model_config(&provider));
    install_mode(&fixture, "brief", "max_turns = 2\n");
    std::fs::write(fixture.project().join("a.txt"), "x\n").unwrap();
    let run = fixture.cli(&["run", "--mode", "brief", "read it over and over"]);
    assert_eq!(count(&fixture), 2, "the mode's turn limit never bound: {}", run.all());
    assert!(run.all().contains("an active mode's"), "the stop does not say where the limit came from: {}", run.all());

    let provider = FakeProvider::start(reads());
    let fixture = Fixture::new("mode-turns-wide");
    fixture.write_config(&format!("max_turns = 3\n\n{}", model_config(&provider)));
    install_mode(&fixture, "roomy", "max_turns = 50\n");
    std::fs::write(fixture.project().join("a.txt"), "x\n").unwrap();
    let run = fixture.cli(&["run", "--mode", "roomy", "read it over and over"]);
    assert_eq!(count(&fixture), 3, "a mode widened the operator's own turn limit: {}", run.all());
}

#[test]
fn a_resolved_conflict_puts_the_operators_choice_on_the_wire() {
    let provider = FakeProvider::start(vec![
        Reply::text("one"),
        Reply::text("two"),
        Reply::text("three"),
    ]);
    let fixture = Fixture::new("sampling-conflict");
    fixture.write_config(&model_config(&provider));
    install_conflicting_mode(&fixture, "cool", 0.2);
    install_conflicting_mode(&fixture, "warm", 0.8);

    let run = fixture.cli_stdin(
        &["run", "--mode", "cool", "first"],
        "/mode warm\n1\nsecond\n/mode off warm\nthird\n",
    );

    let sent = provider.requests();
    assert_eq!(
        sent.len(),
        3,
        "expected three turns, got {}. {}",
        sent.len(),
        run.all()
    );
    assert_eq!(
        sent[0]["temperature"].as_f64(),
        Some(0.2),
        "the first turn should carry cool's temperature: {}",
        sent[0]
    );
    assert_eq!(
        sent[1]["temperature"].as_f64(),
        Some(0.8),
        "the resolved value never reached the wire: {}",
        sent[1]
    );
    assert_eq!(
        sent[2]["temperature"].as_f64(),
        Some(0.2),
        "deactivating the mode did not restore the other's value: {}",
        sent[2]
    );

    let events = fixture.events();
    let typed = |ty: &str| -> Vec<serde_json::Value> {
        events
            .iter()
            .filter(|e| e["type"].as_str() == Some(ty))
            .cloned()
            .collect()
    };
    let prompts = typed("mode_conflict_prompt");
    assert_eq!(
        prompts.len(),
        1,
        "the conflict was not logged: {}",
        run.all()
    );
    assert_eq!(prompts[0]["payload"]["target_mode"], "warm");
    assert_eq!(prompts[0]["payload"]["conflicting_mode"], "cool");

    let resolutions = typed("mode_resolution");
    assert_eq!(resolutions.len(), 1, "the ruling was not logged");
    assert_eq!(resolutions[0]["payload"]["chosen_mode"], "warm");
    assert_eq!(resolutions[0]["payload"]["field"], "temperature");

    let parked = typed("session_state_change")
        .iter()
        .any(|e| e["payload"]["to_state"] == "waiting_mode_resolution");
    assert!(parked, "the session never entered waiting_mode_resolution");
}

#[test]
fn choosing_the_active_mode_keeps_its_value_while_both_are_stacked() {
    let provider = FakeProvider::start(vec![Reply::text("one"), Reply::text("two")]);
    let fixture = Fixture::new("sampling-conflict-other-way");
    fixture.write_config(&model_config(&provider));
    install_conflicting_mode(&fixture, "cool", 0.2);
    install_conflicting_mode(&fixture, "warm", 0.8);

    let run = fixture.cli_stdin(
        &["run", "--mode", "cool", "first"],
        "/mode warm\n2\nsecond\n",
    );

    let sent = provider.requests();
    assert_eq!(sent.len(), 2, "expected two turns. {}", run.all());
    assert_eq!(
        sent[1]["temperature"].as_f64(),
        Some(0.2),
        "the operator's answer was ignored and the newer mode won: {}",
        sent[1]
    );
    let resolved = fixture
        .events()
        .iter()
        .filter(|e| e["type"].as_str() == Some("mode_resolution"))
        .map(|e| {
            e["payload"]["chosen_mode"]
                .as_str()
                .unwrap_or("")
                .to_string()
        })
        .collect::<Vec<String>>();
    assert_eq!(resolved, vec!["cool".to_string()]);
}

#[test]
fn declining_to_answer_leaves_the_stack_alone() {
    let provider = FakeProvider::start(vec![Reply::text("one"), Reply::text("two")]);
    let fixture = Fixture::new("sampling-conflict-declined");
    fixture.write_config(&model_config(&provider));
    install_conflicting_mode(&fixture, "cool", 0.2);
    install_conflicting_mode(&fixture, "warm", 0.8);

    let run = fixture.cli_stdin(
        &["run", "--mode", "cool", "first"],
        "/mode warm\n\nsecond\n",
    );

    let sent = provider.requests();
    assert_eq!(sent.len(), 2, "expected two turns. {}", run.all());
    assert_eq!(
        sent[1]["temperature"].as_f64(),
        Some(0.2),
        "an abandoned resolution changed the session anyway: {}",
        sent[1]
    );
    let events = fixture.events();
    assert!(
        events
            .iter()
            .all(|e| e["type"].as_str() != Some("mode_resolution")),
        "an abandoned question recorded a ruling"
    );
    let activations = events
        .iter()
        .filter(|e| e["type"].as_str() == Some("mode_change"))
        .filter(|e| e["payload"]["mode"] == "warm")
        .count();
    assert_eq!(
        activations,
        0,
        "`warm` was logged as activated after the operator declined to resolve the \
         conflict. The mode_change events written were: {:?}",
        events
            .iter()
            .filter(|e| e["type"].as_str() == Some("mode_change"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_mode_that_does_not_declare_what_it_sets_says_so_at_activation() {
    let provider = FakeProvider::start(vec![Reply::text("one")]);
    let fixture = Fixture::new("sampling-undeclared");
    fixture.write_config(&model_config(&provider));
    install_mode(&fixture, "quiet", "[sampling]\ntemperature = 0.2\n");

    let run = fixture.cli_stdin(&["run"], "/mode quiet\n");

    assert!(
        run.all().contains("may miss overlaps"),
        "activating a mode with an incomplete declaration said nothing: {}",
        run.all()
    );
    assert!(
        run.all().contains("Mode quiet on."),
        "the warning became a refusal: {}",
        run.all()
    );
}

#[test]
fn a_third_mode_is_put_to_the_operator_against_every_mode_it_overlaps() {
    let provider = FakeProvider::start(vec![Reply::text("one"), Reply::text("two")]);
    let fixture = Fixture::new("sampling-third");
    fixture.write_config(&model_config(&provider));
    install_conflicting_mode(&fixture, "cool", 0.2);
    install_conflicting_mode(&fixture, "mild", 0.5);
    install_conflicting_mode(&fixture, "warm", 0.8);

    let run = fixture.cli_stdin(
        &["run", "--mode", "cool", "first"],
        "/mode mild\n1\n/mode warm\n1\n1\nsecond\n",
    );
    let sent = provider.requests();
    let prompts: Vec<serde_json::Value> = fixture
        .events()
        .into_iter()
        .filter(|e| e["type"].as_str() == Some("mode_conflict_prompt"))
        .collect();
    let asked: Vec<(String, String)> = prompts
        .iter()
        .map(|p| (p["payload"]["target_mode"].as_str().unwrap_or_default().to_string(), p["payload"]["conflicting_mode"].as_str().unwrap_or_default().to_string()))
        .collect();
    assert_eq!(sent.len(), 2, "expected two turns: {}", run.all());
    assert!(asked.contains(&("mild".into(), "cool".into())), "the control failed: the second mode was not put to the operator: {asked:?}");
    assert!(
        asked.contains(&("warm".into(), "mild".into())),
        "warm was put to the operator against cool only, and its overlap with mild was settled without a question: {asked:?}"
    );
    assert_eq!(sent[1]["temperature"].as_f64(), Some(0.8), "the operator chose warm over both and the wire carries: {}", sent[1]);
}

#[test]
fn the_mode_command_names_how_a_mode_goes_on_and_how_it_goes_off() {
    let fixture = Fixture::new("modeusage");
    let said = fixture.cli(&["mode", "show", "deep-reasoning"]).all();
    assert!(said.contains("`/mode <name>`"), "the control failed: the usage was not printed: {said}");
    assert!(
        said.contains("`/mode off <name>`") && !said.contains("toggles"),
        "the usage says `/mode <name>` toggles a mode, and it only turns one on: {said}"
    );
}
