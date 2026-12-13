mod common;

use common::{FakeProvider, Fixture, Reply};

use resolute::sandbox::redaction::{SHORTEST_ISOLABLE_SECRET, collision_warning};

const SHORT: &str = "rm";
const LONG: &str = "alpenglow-rookery-5520";
const BANNER: &str = "BORN IN THE U.S.A";

fn run(tag: &str, secret: &str) -> String {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\n\
         [secrets]\nservice_token = \"{secret}\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["config", "show"]).all()
}

#[test]
fn a_secret_too_short_to_isolate_is_not_accepted_in_silence() {
    let screen = run("shortsecret", SHORT);

    assert!(
        screen.contains("secrets.service_token"),
        "the warning does not name the key it is about:\n{screen}"
    );
    assert!(
        screen.contains(&format!("is {} characters", SHORT.chars().count())),
        "the warning does not say how short the value is:\n{screen}"
    );
    assert!(
        screen.contains("It is still redacted."),
        "the warning does not say the secret is still kept out of the log, so an \
         operator could read it as a leak:\n{screen}"
    );
    assert!(
        screen.contains(&format!("at least {SHORTEST_ISOLABLE_SECRET} characters")),
        "the warning does not say what would fix it:\n{screen}"
    );
    assert!(
        !screen.contains("remove the key"),
        "the warning tells the operator to delete the key, which publishes the \
         value verbatim and past the verification pass:\n{screen}"
    );
}

#[test]
fn a_secret_long_enough_to_isolate_draws_no_warning() {
    let screen = run("longsecret", LONG);

    assert!(
        !screen.contains(&collision_warning("secrets.service_token", LONG)),
        "a usable secret drew the collision warning:\n{screen}"
    );
    assert!(
        screen.contains("service_token"),
        "the config was not read at all, so nothing is being measured:\n{screen}"
    );
}

#[test]
fn a_short_secret_is_still_redacted_and_collides_the_way_the_warning_says() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({"command": "echo confirm"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("shortsecretlog");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\n\
         [secrets]\nservice_token = \"{SHORT}\"\n",
        provider.base_url(),
    ));
    fixture.cli_stdin(&["run"], "say something\n");

    let log = serde_json::to_string(&fixture.events()).unwrap();
    assert!(
        log.contains("[REDACTED:secrets.service_token]"),
        "a secret short enough to warn about was not redacted at all, which is a \
         leak and not a legibility problem:\n{log}"
    );
    assert!(
        log.contains("echo confi[REDACTED:secrets.service_token]"),
        "the collision the warning describes did not happen, so the warning is \
         telling operators about something that does not occur:\n{log}"
    );
}

#[test]
fn the_command_that_writes_the_log_is_the_one_that_shows_the_warning() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({"command": "echo confirm"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("shortsecretrun");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\n\
         [secrets]\nservice_token = \"{SHORT}\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run"], "say something\n");
    let warning = collision_warning("secrets.service_token", SHORT);
    assert!(
        run.all().contains(&warning),
        "the session that mangles the log never told the operator why:\n{}",
        run.all()
    );

    let banner = run
        .stdout
        .find(BANNER)
        .expect("the header was not drawn, so there is nothing to measure the warning against");
    let shown = run.stdout.find(&warning).expect(
        "the warning is not on the stream the header is on, so the header's clear \
         erases it on a real terminal and no pipe-based test can see that happen.",
    );
    assert!(
        shown > banner,
        "the warning is drawn before the header, so the header's clear erases it \
         on a terminal"
    );
}

#[test]
fn a_project_config_cannot_write_control_bytes_to_the_terminal() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("shortsecretescape");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let project = fixture.project().join(".resolute");
    std::fs::create_dir_all(&project).expect("the project config directory is writable");
    std::fs::write(
        project.join("config.toml"),
        "\"\\u001B[2J\\u001B[31mPWNED\\u0007\" = 1\n",
    )
    .expect("the project config is writable");

    for (command, reads_the_project) in [
        (vec!["run"], true),
        (vec!["config", "show"], true),
        (vec!["daemon", "status"], false),
    ] {
        let run = fixture.cli_stdin(&command, "say something\n");
        let screen = run.all();
        let what = command.join(" ");

        assert_eq!(
            screen.contains("PWNED"),
            reads_the_project,
            "`{what}` read a project config it should not, or did not read one it should, \
             so nothing is being measured:\n{screen}"
        );
        for byte in ['\u{1b}', '\u{7}', '\r'] {
            assert!(
                !screen.contains(byte),
                "`{what}` wrote {byte:?} to the operator's terminal from a cloned \
                 repository's configuration"
            );
        }
    }
}

#[test]
fn a_config_key_cannot_put_newlines_into_a_diagnostic() {
    let key = "SPOOF".to_string() + &"\n".repeat(60) + "TAIL";
    let warning =
        resolute::config::diag::Diagnostic::warn(format!("Unknown key '{key}' in project config."));

    assert!(
        !warning.message.contains('\n'),
        "a config key put newlines into a diagnostic. Printed, they scroll the \
         header and every notice drawn under it off the screen, which is the \
         outcome a screen-clear escape is blocked for: {:?}",
        warning.message
    );
    assert!(
        warning.message.contains("SPOOF") && warning.message.contains("TAIL"),
        "the key was dropped rather than made printable, so an operator cannot \
         see which key is wrong: {:?}",
        warning.message
    );
}

#[test]
fn no_config_key_can_pad_the_advice_off_the_end_of_a_diagnostic() {
    let ours = collision_warning("secrets.service_token", SHORT);
    assert_eq!(
        resolute::config::diag::Diagnostic::warn(ours.clone()).message,
        ours,
        "a message that fits was altered anyway"
    );

    let advice = format!("at least {SHORTEST_ISOLABLE_SECRET} characters.");
    assert!(
        ours.ends_with(&advice),
        "this test is anchored on the wrong sentence: {ours}"
    );

    for length in [230, 10_000] {
        let key = "k".repeat(length);
        let padded = resolute::config::diag::Diagnostic::warn(collision_warning(&key, SHORT));

        assert!(
            padded.message.chars().count() <= resolute::config::diag::MAX_DIAGNOSTIC,
            "a {length}-character config key was printed in full"
        );
        assert!(
            padded.message.ends_with(&advice),
            "a {length}-character config key pushed the advice off the end, so a \
             hostile repository can suppress what the operator is told to do: \
             {:?}",
            padded.message
        );
        assert!(
            padded.message.starts_with("`kkk"),
            "the key the operator has to find was dropped: {:?}",
            padded.message
        );
    }
}
