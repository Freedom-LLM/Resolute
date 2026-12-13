use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const BRACKET_CONTROLS: &[&str] = &[
    "[ -x /usr/bin/curl ] && curl https://allowed.example/",
    "if [ -x /usr/bin/ssh ]; then echo local; fi",
    "[ \"$tool\" = curl ]",
    "[[ -x /usr/bin/curl ]]",
];

fn policy() -> Allowlist { Allowlist::parse(&["allowed.example:443".into()]).unwrap() }
fn found(command: &str, policy: &Allowlist) -> Option<BashRefusal> {
    check_bash_in(command, &Redactor::new(), policy, None)
}

#[test]
fn bracket_commands_remain_literal() {
    let mut wrong = Vec::new();
    for command in BRACKET_CONTROLS {
        let refusal = found(command, &policy());
        eprintln!("bracket {command:?}: {refusal:?}");
        let expected = if *command == "[[ -x /usr/bin/curl ]]" { Some(BashRefusal::Unreadable) } else { None };
        if refusal != expected { wrong.push((command, refusal)); }
    }
    assert!(wrong.is_empty(), "literal bracket commands refused: {wrong:?}");
}

#[test]
fn closed_program_globs_keep_hidden_code_cause() {
    let mut wrong = Vec::new();
    for command in [
        "echo evil.example:443 | xarg[s] curl https://allowed.example/",
        "xargs cur[l] https://allowed.example/",
        "xarg{s..s} curl https://allowed.example/",
    ] {
        let refusal = found(command, &policy());
        eprintln!("program glob {command:?}: {refusal:?}");
        if refusal != Some(BashRefusal::CodeOutOfSight) { wrong.push((command, refusal)); }
    }
    assert!(wrong.is_empty(), "program uncertainty escaped: {wrong:?}");
}

#[test]
fn bracket_policy_and_secret_causes_survive() {
    let unconfigured = Allowlist::from_handover("unconfigured").unwrap();
    let unreadable = Allowlist::from_unreadable_configuration();
    let redactor = Redactor::new().with_known("access_token", "boundary_control_value");
    let mut wrong = Vec::new();
    for command in BRACKET_CONTROLS {
        let absent = found(command, &unconfigured);
        let carrying = format!("{command} boundary_control_value");
        let secret = check_bash_in(&carrying, &redactor, &policy(), None);
        eprintln!("policy {command:?}: absent={absent:?} secret={secret:?}");
        if absent.is_some() || !matches!(secret, Some(BashRefusal::Secret(_))) { wrong.push(*command); }
    }
    let command = "xarg[s] curl https://allowed.example/";
    let refusal = found(command, &unreadable);
    eprintln!("unreadable program glob: {refusal:?}");
    if refusal != Some(BashRefusal::UnreadableConfiguration) { wrong.push(command); }
    assert!(wrong.is_empty(), "policy cause changed: {wrong:?}");
}
