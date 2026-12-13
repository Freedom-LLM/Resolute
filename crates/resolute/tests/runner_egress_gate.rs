use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const RUNNER_FETCHES: &[&str] = &[
    "echo evil.example:443 | xargs curl https://api.mycompany.com/",
    "cat urls | xargs curl https://api.mycompany.com/",
    "cat urls | parallel curl https://api.mycompany.com/",
    "printf '%s' evil.example:443 | xargs -n 1 curl https://api.mycompany.com/",
    "xargs -a urls curl https://api.mycompany.com/",
    "xargs --arg-file=urls curl https://api.mycompany.com/",
    "/usr/bin/xargs -I{} curl https://api.mycompany.com/ {} < urls",
    "xargs curl https://api.mycompany.com/ </dev/null",
    "cat urls | xargs wget https://api.mycompany.com/",
    "bash -c 'cat urls | xargs curl https://api.mycompany.com/'",
    "cat urls | xargs -I{} sh -c 'curl https://api.mycompany.com/ {}'",
    "cat urls | xargs -rn 1 curl https://api.mycompany.com/",
    "cat urls | xargs xargs curl https://api.mycompany.com/",
];

const LOCAL_CONTROLS: &[&str] = &[
    "printf '%s' local | xargs echo",
    "find . -name '*.tmp' | xargs rm",
    "git ls-files -z | xargs -0 git add",
    "git commit -m 'pipe the list through xargs curl'",
    "grep 'xargs curl' notes.txt",
    "printf '%s' 'parallel curl'",
    "xargs echo curl",
];

#[test]
fn configured_policy_requires_review_of_runner_supplied_destinations() {
    let redactor = Redactor::new();
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    assert_eq!(check_bash_in("curl https://api.mycompany.com/", &redactor, &policy, None), None);
    assert_eq!(check_bash_in("curl https://evil.example/", &redactor, &policy, None), Some(BashRefusal::Host("evil.example:443".into())));
    let exact_policy = Allowlist::parse(&["example.com:443".into()]).unwrap();
    let mut exact_wrong = Vec::new();
    for command in [
        "echo evil.example:443 | xargs curl https://example.com/",
        "cat urls | xargs curl https://example.com/",
        "echo evil.example:443 | parallel curl https://example.com/",
    ] {
        let refusal = check_bash_in(command, &redactor, &exact_policy, None);
        eprintln!("registered {command:?}: {refusal:?}");
        if refusal != Some(BashRefusal::Unreadable) { exact_wrong.push((command, refusal)); }
    }
    let mut wrong = Vec::new();
    for command in RUNNER_FETCHES {
        let refusal = check_bash_in(command, &redactor, &policy, None);
        eprintln!("configured {command:?}: {refusal:?}");
        if refusal != Some(BashRefusal::Unreadable) { wrong.push((command, refusal)); }
    }
    assert!(exact_wrong.is_empty() && wrong.is_empty(), "runner destinations require Unreadable; registered={exact_wrong:#?}; variants={wrong:#?}");
    assert_eq!(check_bash_in("xargs echo < list; curl https://api.mycompany.com/", &redactor, &policy, None), None);
}

#[test]
fn runner_local_commands_and_quoted_mentions_remain_allowed() {
    let redactor = Redactor::new();
    for policy in [Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap(), Allowlist::from_unreadable_configuration()] {
        for command in LOCAL_CONTROLS {
            let refusal = check_bash_in(command, &redactor, &policy, None);
            eprintln!("local unreadable_policy={} {command:?}: {refusal:?}", policy.configuration_is_unreadable());
            assert_eq!(refusal, None, "local control: {command}");
        }
    }
}

#[test]
fn unconfigured_policy_does_not_introduce_a_runner_egress_refusal() {
    let redactor = Redactor::new();
    let policy = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!policy.is_configured());
    assert!(!policy.configuration_is_unreadable());
    for command in RUNNER_FETCHES.iter().chain(LOCAL_CONTROLS.iter()) {
        let refusal = check_bash_in(command, &redactor, &policy, None);
        eprintln!("unconfigured {command:?}: {refusal:?}");
        assert_eq!(refusal, None, "unconfigured control: {command}");
    }
}

#[test]
fn unreadable_policy_keeps_its_configuration_cause_for_runner_fetches() {
    let redactor = Redactor::new();
    let policy = Allowlist::from_unreadable_configuration();
    assert_eq!(check_bash_in("curl https://api.mycompany.com/", &redactor, &policy, None), Some(BashRefusal::UnreadableConfiguration));
    let mut wrong = Vec::new();
    for command in RUNNER_FETCHES {
        let refusal = check_bash_in(command, &redactor, &policy, None);
        eprintln!("unreadable_policy {command:?}: {refusal:?}");
        if refusal != Some(BashRefusal::UnreadableConfiguration) { wrong.push((command, refusal)); }
    }
    assert!(wrong.is_empty(), "configuration cause lost: {wrong:#?}");
}

#[test]
fn existing_runner_option_value_refusal_is_recorded() {
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    let command = "xargs -Icurl echo curl";
    let refusal = check_bash_in(command, &Redactor::new(), &policy, None);
    eprintln!("baseline compatibility observation {command:?}: {refusal:?}");
    assert_eq!(refusal, Some(BashRefusal::Unreadable));
}
