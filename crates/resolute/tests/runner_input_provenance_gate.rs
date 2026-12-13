use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

#[test]
fn process_input_cannot_become_a_literal_replacement_marker() {
    let command = "xargs -I{input} env <(cat commands)";
    for (policy, expected) in [
        (Allowlist::parse(&["example.com:443".into()]).unwrap(), Some(BashRefusal::Unreadable)),
        (Allowlist::from_unreadable_configuration(), Some(BashRefusal::UnreadableConfiguration)),
        (Allowlist::from_handover("unconfigured").unwrap(), None),
    ] {
        let found = check_bash_in(command, &Redactor::new(), &policy, None);
        eprintln!("{command:?}: {found:?}");
        assert_eq!(found, expected);
    }
}

#[test]
fn literal_replacement_marker_keeps_local_suffix_quiet() {
    let command = "xargs -a /dev/null -I{input} env {input} echo local";
    for policy in [
        Allowlist::parse(&["example.com:443".into()]).unwrap(),
        Allowlist::from_unreadable_configuration(),
        Allowlist::from_handover("unconfigured").unwrap(),
    ] {
        let found = check_bash_in(command, &Redactor::new(), &policy, None);
        eprintln!("{command:?}: {found:?}");
        assert_eq!(found, None);
    }
}
