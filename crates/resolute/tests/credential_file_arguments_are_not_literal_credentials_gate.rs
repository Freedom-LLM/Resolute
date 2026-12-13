mod common;

use common::Fixture;
use resolute::sandbox::redaction::Redactor;
use resolute::security::injection::{BashRefusal, check_bash_in};

#[test]
fn shell_credential_file_forms_are_allowed_while_literal_values_are_refused() {
    let empty = resolute::security::egress::Allowlist::nothing();
    let redactor = Redactor::new();
    for command in [
        "docker run -e POSTGRES_PASSWORD_FILE=/run/secrets/postgres_password postgres --version",
        "python3 guard.py --token_file=/etc/x/guard_token",
        "python3 guard.py --token-file=./private-credential-file",
    ] {
        assert!(check_bash_in(command, &redactor, &empty, None).is_none(), "a credential file was refused: {command}");
    }
    for command in ["echo password: hunter2hunter2hunter2", "echo PASSWORD_FILE=hunter2hunter2hunter2", "PASSWORD_FILE=/run/secrets/long_file;token=hunter2hunter2hunter2", "PASSWORD_FILE=/run/secrets/long_file&&password=hunter2hunter2hunter2"] {
        assert!(matches!(check_bash_in(command, &redactor, &empty, None), Some(BashRefusal::Secret(_))), "a literal value was permitted: {command}");
    }
}

#[test]
fn an_existing_file_value_is_allowed_without_a_file_suffix() {
    let fixture = Fixture::new("");
    let file = fixture.project().join("credential-value");
    std::fs::write(&file, "private file contents").unwrap();
    let command = format!("python3 guard.py --token='{}'", file.display());
    assert!(check_bash_in(&command, &Redactor::new(), &resolute::security::egress::Allowlist::nothing(), None).is_none(), "an existing file was refused");
}

#[test]
fn hooks_accept_a_credential_file_argument() {
    let fixture = Fixture::new("");
    fixture.write_config("[hooks.custom.guard]\nevent='pre_tool_call'\ncommand='python3 guard.py --token_file=/etc/x/guard_token'\nscope='global'\n");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert_eq!(resolute::hooks::runner::configured(&config).len(), 1, "the recommended credential-file hook was not loaded");
    assert!(resolute::hooks::runner::guards_that_did_not_load_in(&config, None).is_empty());
}

#[test]
fn configured_stdio_accepts_a_credential_file_argument() {
    let fixture = Fixture::new("");
    fixture.write_config("[mcp.servers.worker]\ncommand='python3'\nargs=['--token_file=/etc/x/guard_token']\n");
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let (servers, faults) = resolute::mcp::stdio::configured_with_faults(&config);
    assert_eq!(servers.len(), 1, "the recommended credential-file server was not configured: {faults:?}");
    assert!(faults.is_empty());
}

#[test]
fn file_exceptions_do_not_relax_known_values_or_general_redaction() {
    let plain = "PASSWORD_FILE=/run/secrets/postgres_password";
    let redactor = Redactor::new();
    assert!(redactor.survives(plain).is_some());
    assert!(!redactor.redact(plain).0.contains("/run/secrets/postgres_password"));
    assert!(redactor.argument_secret_in(plain, None).is_none());
    let known = Redactor::new().with_known("stored", "hunter2hunter2hunter2");
    assert!(known.argument_secret_in("PASSWORD_FILE=/tmp/hunter2hunter2hunter2", None).is_some());
    let refusal = check_bash_in("echo password: hunter2hunter2hunter2", &redactor, &resolute::security::egress::Allowlist::nothing(), None).unwrap();
    let message = refusal.message();
    assert!(!message.contains("[redaction]"));
    assert!(message.contains("Do not place the credential yourself"));
    assert_eq!(refusal.operator_notice(), Some("For a pattern false positive, the operator can add the exact matched text to [redaction] allow."));
}

#[test]
fn an_existing_relative_file_is_checked_in_the_commands_working_directory() {
    let fixture = Fixture::new("");
    std::fs::write(fixture.project().join("private-credential-file"), "private contents").unwrap();
    let redactor = Redactor::new();
    let empty = resolute::security::egress::Allowlist::nothing();
    assert!(resolute::security::injection::check_bash_in("python3 guard.py --token=./private-credential-file", &redactor, &empty, Some(&fixture.project())).is_none());
    assert!(matches!(resolute::security::injection::check_bash_in("python3 guard.py --token=./missing-credential-file", &redactor, &empty, Some(&fixture.project())), Some(BashRefusal::Secret(_))));
}
