mod common;

use common::Fixture;

const VALUE: &str = "tk-or-v1-marker-9931";

fn a_home(fixture: &Fixture, config: &str, secrets: &str) {
    fixture.write_config(config);
    std::fs::write(fixture.home().join("secrets.toml"), secrets).expect("a secrets file");
}

#[test]
fn a_secret_written_as_a_reference_is_shown_as_the_reference() {
    let fixture = Fixture::new("secret-reference");
    a_home(
        &fixture,
        "[model]\napi_key = \"secrets:openrouter.api_key\"\n",
        &format!("[openrouter]\napi_key = \"{VALUE}\"\n"),
    );

    let shown = fixture.cli(&["config", "show"]).all();
    assert!(
        shown.contains("\"secrets:openrouter.api_key\""),
        "`config show` does not say which secret the key comes from, so an operator \
         rotating it has nowhere to look:\n{shown}"
    );
    assert!(
        !shown.contains(VALUE),
        "`config show` printed the value:\n{shown}"
    );

    let asked = fixture.cli(&["config", "get", "model.api_key"]).all();
    assert!(
        asked.contains("secrets:openrouter.api_key"),
        "`config get` does not name the reference:\n{asked}"
    );
    assert!(
        !asked.contains(VALUE),
        "`config get` printed the value:\n{asked}"
    );
}

#[test]
fn a_secret_taken_from_the_environment_is_shown_as_the_variable() {
    let fixture = Fixture::new("secret-variable");
    a_home(
        &fixture,
        "[model]\napi_key = \"${RESOLUTE_GATE_KEY_9931}\"\n",
        "",
    );

    let run = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["config", "show"])
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env("RESOLUTE_GATE_KEY_9931", VALUE)
        .current_dir(fixture.project())
        .output()
        .expect("the binary did not run");
    let shown =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);

    assert!(
        shown.contains("\"${RESOLUTE_GATE_KEY_9931}\""),
        "`config show` does not name the variable the key is read from:\n{shown}"
    );
    assert!(
        !shown.contains(VALUE),
        "`config show` printed the value:\n{shown}"
    );
}

#[test]
fn control_a_secret_written_into_the_file_is_still_shown_redacted() {
    let fixture = Fixture::new("secret-literal");
    a_home(&fixture, &format!("[model]\napi_key = \"{VALUE}\"\n"), "");

    let shown = fixture.cli(&["config", "show"]).all();
    assert!(
        shown.contains("[REDACTED:model.api_key]"),
        "a key written into the file as a literal is printed as something other than \
         a redaction, and the only thing there to print is the value:\n{shown}"
    );
    assert!(
        !shown.contains(VALUE),
        "`config show` printed the value:\n{shown}"
    );

    let asked = fixture.cli(&["config", "get", "model.api_key"]).all();
    assert!(
        asked.contains("<configured, value hidden>"),
        "a literal reads as something other than configured:\n{asked}"
    );
    assert!(
        !asked.contains(VALUE),
        "`config get` printed the value:\n{asked}"
    );
}

#[test]
fn a_reference_that_resolves_to_nothing_says_so_and_still_names_itself() {
    let fixture = Fixture::new("secret-missing");
    a_home(
        &fixture,
        "[model]\napi_key = \"secrets:openrouter.api_key\"\n",
        "[openrouter]\nother_key = \"unrelated\"\n",
    );

    let asked = fixture.cli(&["config", "get", "model.api_key"]).all();
    assert!(
        asked.contains("secrets:openrouter.api_key"),
        "a reference that names nothing is not named back, so an operator cannot see \
         which secret is missing:\n{asked}"
    );
    assert!(
        asked.contains("empty"),
        "a reference that names nothing reads as a configured credential:\n{asked}"
    );
    assert!(
        !asked.contains("<configured, value hidden>"),
        "a reference that names nothing reads as a configured credential:\n{asked}"
    );
}

#[test]
fn a_secret_reference_in_an_ordinary_key_is_named_without_its_value() {
    let fixture = Fixture::new("ordinary-secret-reference");
    a_home(&fixture, "[model]\nid = \"secrets:model_name\"\n", &format!("model_name = \"{VALUE}\"\n"));
    for args in [vec!["config", "show"], vec!["config", "get", "model.id"]] {
        let shown = fixture.cli(&args).all();
        assert!(!shown.contains(VALUE), "a resolved secret reached {args:?}: {shown}");
        assert!(shown.contains("secrets:model_name"), "the reference location disappeared: {shown}");
    }
}

#[test]
fn a_secret_reference_inside_an_array_is_not_shown() {
    let fixture = Fixture::new("array-secret-reference");
    a_home(&fixture, "[platforms]\nallowed_chat_ids = [\"secrets:chat\"]\n", &format!("chat = \"{VALUE}\"\n"));
    let shown = fixture.cli(&["config", "show"]).all();
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let settings = resolute::config::settings_document(&config).to_string();
    assert!(!shown.contains(VALUE) && !settings.contains(VALUE), "an array reference reached a display: config={shown}; settings={settings}");
}

#[test]
fn a_refused_secret_reference_is_not_echoed_by_config_check() {
    let fixture = Fixture::new("invalid-secret-reference");
    a_home(&fixture, "[model]\nbackend = \"secrets:backend\"\n", "backend = \"opaque0invalid0backend0042\"\n");
    let shown = fixture.cli(&["config", "check"]).all();
    assert!(!shown.contains("opaque0invalid0backend0042"), "the refused secret reached a configuration diagnostic: {shown}");
    assert!(shown.contains("model.backend"), "the error lost its repair location: {shown}");
}

#[test]
fn setting_an_ordinary_field_does_not_echo_a_known_secret() {
    let fixture = Fixture::new("secret-setting-echo");
    a_home(&fixture, "[model]\napi_key = \"secrets:probe\"\n", "probe = \"opaque0setter0probe0042\"\n");
    let shown = fixture.cli(&["config", "set", "model.id", "opaque0setter0probe0042"]).all();
    assert!(!shown.contains("opaque0setter0probe0042"), "a setting acknowledgment echoed a configured credential: {shown}");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert_eq!(config.get("model.id").unwrap().node.as_str(), Some("opaque0setter0probe0042"), "the write was silently refused instead of its acknowledgment being redacted");
}
