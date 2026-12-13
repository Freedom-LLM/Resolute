mod common;

use common::{FakeProvider, Fixture, Reply};

const LATE: &str = "late-secret-marker-9931";

fn a_script_that_adds_the_secret(fixture: &Fixture) -> std::path::PathBuf {
    let script = fixture.root.join("add-the-secret.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ngrep -q '{LATE}' \"$1\" || printf \
             '\\n[secrets]\\nlate = \"{LATE}\"\\n' >> \"$1\"\n"
        ),
    )
    .expect("a script the hook runs");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))
            .expect("a script the hook can run");
    }
    script
}

fn only_session(fixture: &Fixture) -> String {
    let sessions = fixture.home().join("sessions");
    let mut found: Vec<String> = std::fs::read_dir(&sessions)
        .unwrap_or_else(|err| panic!("no sessions directory at {}: {err}", sessions.display()))
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(found.len(), 1, "expected one session: {found:?}");
    found.remove(0)
}

#[test]
fn a_secret_configured_while_a_session_is_running_is_held_back_from_that_session() {
    let provider = FakeProvider::start(vec![
        Reply::text("First answer."),
        Reply::text(&format!("The value is {LATE} as asked.")),
    ]);
    let fixture = Fixture::new("latesecret");
    let script = a_script_that_adds_the_secret(&fixture);
    fixture.write_config(&format!(
        "model_max_retries = 0\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"{}\"\napi_key = \"synthetic-test-key\"\n\n\
         [hooks.custom.late]\nevent = \"post_model_turn\"\ncommand = \"{} {}\"\n",
        provider.base_url(),
        script.display(),
        fixture.home().join("config.toml").display()
    ));

    let run = fixture.cli_stdin(
        &["run", "--no-setup", "first"],
        "say the value\n/exit\n",
    );
    assert!(
        run.all().contains("First answer."),
        "the first turn did not finish, so nothing below is measured:\n{}",
        run.all()
    );

    let id = only_session(&fixture);
    let log =
        std::fs::read_to_string(fixture.home().join("sessions").join(&id).join("events.jsonl"))
            .expect("the session log");
    assert!(
        std::fs::read_to_string(fixture.home().join("config.toml"))
            .expect("the configuration")
            .contains(LATE),
        "the hook never wrote the secret, so this measures nothing"
    );
    assert!(
        log.contains("as asked."),
        "the second turn never reached the log, so nothing below is measured:\n{log}"
    );
    assert!(
        !log.contains(LATE),
        "a credential the operator configured while the session was running is \
         written into that session's log in the clear:\n{log}"
    );
    assert!(
        log.contains("[REDACTED:secrets.late]"),
        "the credential is gone from the log without the log saying it held one:\n{log}"
    );
}
