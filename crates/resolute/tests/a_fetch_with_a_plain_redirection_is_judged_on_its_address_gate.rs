use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

fn allowlist() -> Allowlist {
    Allowlist::parse(&["example.com:443".into()]).unwrap()
}

#[test]
fn a_fetch_to_a_listed_host_with_a_plain_redirection_runs() {
    let mut wrong = Vec::new();
    for command in [
        "curl https://example.com/x 2>/dev/null",
        "curl https://example.com/x 2>&1",
        "curl https://example.com/x >&2",
        "wget -q https://example.com/x 2>&1 | head",
        "curl https://example.com/x &>log",
        "curl https://example.com/x > out.html",
        "curl -s https://example.com/x >/dev/null 2>&1",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found.is_some() {
            wrong.push((command, found));
        }
    }
    assert!(wrong.is_empty(), "a fetch to an allowlisted host was refused because a plain redirection of its output was read as part of the address: {wrong:#?}");
}

#[test]
fn control_an_unlisted_host_is_still_refused_and_a_redirection_to_an_expansion_still_asks() {
    for command in ["curl https://unlisted.example.org/x 2>&1", "curl https://unlisted.example.org/x 2>/dev/null", "wget -q https://unlisted.example.org/x 2>&1 | head"] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        assert_eq!(found, Some(BashRefusal::Host("unlisted.example.org:443".into())), "the control failed: a fetch to an unlisted host behind a redirection was not refused on its host: {command}");
    }
    for command in ["curl https://example.com/x 2>\"$f\"", "curl https://example.com/x 2> \"$f\"", "curl https://example.com/x >$out", "curl https://example.com/x >`pick`"] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        assert!(found.is_some(), "the control failed: a redirection whose target is an expansion ran unasked: {command}");
    }
}
