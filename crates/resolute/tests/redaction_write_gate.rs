mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn keyed_config(provider: &FakeProvider, api_key: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"{api_key}\"\n",
        provider.base_url()
    )
}

const SECRET: &str = "hunter2xyzzy";
const CONTROL: &str = "truffle3plugh";

#[test]
fn gate_a_configured_secret_in_tool_output_never_reaches_the_log() {
    let fixture = Fixture::new("verifyout");
    let path = fixture.project().join("notes.txt");
    std::fs::write(&path, format!("the key is {SECRET} and that is all\n")).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&keyed_config(&provider, SECRET));

    let run = fixture.cli(&["run", "read the notes"]);
    assert!(
        run.all().contains("Read it."),
        "the turn did not finish, so nothing was tested: {}",
        run.all()
    );

    let events = fixture.events();
    let raw = serde_json::to_string(&events).unwrap();
    assert!(!raw.contains(SECRET), "the secret is in the event log");
    assert_eq!(events_of(&events, "tool_result").len(), 1);
    assert!(
        raw.contains("[REDACTED:model.api_key]"),
        "the secret vanished with no record that anything was hidden, so the log \
         does not say a redaction happened"
    );
}

#[test]
fn control_an_ordinary_session_carrying_a_similar_token_is_untouched() {
    let fixture = Fixture::new("verifyctl");
    let path = fixture.project().join("data.txt");
    std::fs::write(&path, format!("the marker is {CONTROL} and that is all\n")).unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&keyed_config(&provider, SECRET));

    let run = fixture.cli(&["run", "read the data"]);
    assert!(
        run.all().contains("Read it."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let raw = serde_json::to_string(&events).unwrap();
    assert!(
        raw.contains(CONTROL),
        "an ordinary token-shaped string was redacted out of the log"
    );
    assert_eq!(
        events_of(&events, "tool_result").len(),
        1,
        "the tool_result was refused: the second pass is over-refusing and \
         ordinary sessions are losing events"
    );
}

#[test]
fn control_a_tool_calls_arguments_survive_the_second_pass() {
    let fixture = Fixture::new("verifyargs");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo marker-9f2c\"}"),
        Reply::text("Ran it."),
    ]);
    fixture.write_config(&keyed_config(&provider, SECRET));

    let run = fixture.cli(&["run", "run the command"]);
    assert!(
        run.all().contains("Ran it."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let calls = events_of(&events, "tool_call");
    assert_eq!(
        calls.len(),
        1,
        "the tool_call event was refused, so the command ran and the log does \
         not say it did — the worst shape an audit trail can take"
    );
    assert!(
        serde_json::to_string(&calls[0])
            .unwrap()
            .contains("marker-9f2c"),
        "the command text did not survive into its own event: {:#?}",
        calls[0]
    );
}

#[test]
fn gate_a_command_mentioning_a_token_is_redacted_and_the_turn_is_still_recorded() {
    let fixture = Fixture::new("verifybearer");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            "{\"command\":\"echo Bearer abcdefghijklmnopqrstuvwxyz012345\"}",
        ),
        Reply::text("Ran it."),
    ]);
    fixture.write_config(&keyed_config(&provider, SECRET));

    let run = fixture.cli(&["run", "run the command"]);
    assert!(
        run.all().contains("Ran it."),
        "the turn did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    assert_eq!(
        events_of(&events, "model_turn").len(),
        2,
        "an assistant turn is missing from the log, so a resume would replay a \
         conversation with a hole in it: {:#?}",
        events
            .iter()
            .map(|e| e["event_type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );
    assert_eq!(events_of(&events, "tool_call").len(), 1);

    let raw = serde_json::to_string(&events).unwrap();
    assert!(
        raw.contains("[REDACTED:bearer_token]"),
        "the token was written to the log unredacted"
    );
    assert!(
        !raw.contains("abcdefghijklmnopqrstuvwxyz012345"),
        "the token is in the log"
    );
    assert!(
        raw.contains("echo [REDACTED:bearer_token]"),
        "the whole command was scrubbed, so the log no longer says what ran"
    );
    assert!(
        !run.all().contains("This is a daemon bug"),
        "the second pass still refused an event: {}",
        run.all()
    );
}

#[test]
fn an_unresolvable_secret_reference_does_not_read_as_configured() {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-empty-secret-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[model]\napi_key = \"${RESOLUTE_GATE_UNSET_VARIABLE}\"\n\n\
         [secrets]\nservice_token = \"real-value-marker-3312\"\n",
    )
    .unwrap();

    let run = |args: &[&str], exported: Option<&str>| -> String {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"));
        command
            .args(args)
            .env("RESOLUTE_HOME", &dir)
            .env("NO_COLOR", "1");
        match exported {
            Some(value) => command.env("RESOLUTE_GATE_UNSET_VARIABLE", value),
            None => command.env_remove("RESOLUTE_GATE_UNSET_VARIABLE"),
        };
        let out = command.output().expect("the binary did not run");
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    };

    let empty = run(&["config", "get", "model.api_key"], None);
    assert!(
        !empty.contains("<configured, value hidden>"),
        "an unset `${{VAR}}` reads as a configured credential:\n{empty}"
    );
    assert!(
        empty.contains("RESOLUTE_GATE_UNSET_VARIABLE"),
        "`config get` does not name the variable nothing exported, so the operator \
         cannot tell what to set:\n{empty}"
    );
    assert!(
        !empty.contains("real-value-marker-3312"),
        "a refusal printed a credential that was not even the one it refused:\n{empty}"
    );

    let exported = "exported-value-marker-7741";
    let real = run(&["config", "get", "secrets.service_token"], Some(exported));
    assert!(
        real.contains("<configured, value hidden>"),
        "a genuinely configured secret no longer reads as configured:\n{real}"
    );
    assert!(
        !real.contains("real-value-marker-3312"),
        "`config get` printed a credential:\n{real}"
    );

    let shown = run(&["config", "show"], Some(exported));
    assert!(
        shown.contains("[REDACTED:secrets.service_token]"),
        "`config show` stopped masking a real credential:\n{shown}"
    );
    assert!(
        shown.contains("${RESOLUTE_GATE_UNSET_VARIABLE}"),
        "`config show` does not show the reference the operator wrote, so they \
         cannot see where the value comes from:\n{shown}"
    );
    assert!(
        !shown.contains("real-value-marker-3312") && !shown.contains(exported),
        "`config show` printed a credential:\n{shown}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_show_secrets_names_the_keys_and_prints_no_value() {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-config-secrets-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("config.toml"),
        "[model]\napi_key = \"sk-live-CANARY-ONE\"\n\n\
         [platforms.telegram]\ntoken = \"7654321:CANARYTWO\"\n\n\
         [display]\ncode_theme = \"base16-ocean.dark\"\n",
    )
    .unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["config", "show", "--secrets"])
        .env("HOME", &dir)
        .env("RESOLUTE_HOME", &dir)
        .env("NO_COLOR", "1")
        .output()
        .expect("the binary did not run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{stdout}");

    assert!(stdout.contains("model.api_key"), "{stdout}");
    assert!(stdout.contains("platforms.telegram.token"), "{stdout}");
    assert!(
        !stdout.contains("CANARY-ONE") && !stdout.contains("CANARYTWO"),
        "a secret value reached the terminal: {stdout}"
    );
    assert!(stdout.contains("[REDACTED]"), "{stdout}");
    assert!(
        !stdout.contains("code_theme"),
        "a setting that is not a credential was listed as one: {stdout}"
    );

    let empty = resolute::storage::scratch::root().join(format!(
        "resolute-config-nosecrets-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&empty);
    std::fs::create_dir_all(&empty).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["config", "show", "--secrets"])
        .env("HOME", &empty)
        .env("RESOLUTE_HOME", &empty)
        .env("NO_COLOR", "1")
        .output()
        .expect("the binary did not run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        stdout.contains("No secret values configured"),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&empty);
}
