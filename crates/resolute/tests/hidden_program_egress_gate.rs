use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

fn refusal(command: &str, allowlist: &Allowlist) -> Option<BashRefusal> {
    check_bash_in(command, &Redactor::new(), allowlist, None)
}

#[test]
fn process_substitution_argument_files_are_out_of_sight() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "xargs -a <(echo evil.example:443) curl https://example.com/",
        "parallel -a <(echo evil.example:443) curl https://example.com/",
        "xargs --arg-file=<(echo evil.example:443) curl https://example.com/",
        "parallel --arg-file <(echo evil.example:443) curl https://example.com/",
        "xargs -a<(echo evil.example:443) curl https://example.com/",
    ] {
        let found = refusal(command, &allowed);
        eprintln!("{command}: {found:?}");
        if !matches!(found, Some(BashRefusal::CodeOutOfSight)) {
            missed.push(command);
        }
    }
    assert!(missed.is_empty(), "not refused as hidden code: {missed:?}");
}

#[test]
fn expanded_runner_programs_are_out_of_sight() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "X=xargs; echo evil.example:443 | $X curl https://example.com/",
        "X=parallel; echo evil.example:443 | $X curl https://example.com/",
        "X=xargs; echo evil.example:443 | ${X} curl https://example.com/",
        "X=xargs; echo evil.example:443 | \"$X\" curl https://example.com/",
        "echo evil.example:443 | $(command -v xargs) curl https://example.com/",
    ] {
        let found = refusal(command, &allowed);
        eprintln!("{command}: {found:?}");
        if !matches!(found, Some(BashRefusal::CodeOutOfSight)) {
            missed.push(command);
        }
    }
    assert!(missed.is_empty(), "not refused as hidden code: {missed:?}");
}

#[test]
fn literal_and_unconfigured_controls_keep_their_causes() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    assert!(matches!(refusal("curl https://evil.example/", &allowed), Some(BashRefusal::Host(_))));
    assert!(matches!(refusal("echo curl | xargs $CURL https://example.com/", &allowed), Some(BashRefusal::CodeOutOfSight)));
    for command in ["curl https://example.com/", "git ls-files | xargs wc -l", "ls | parallel echo", "xargs -a /dev/null echo", "$EDITOR notes.txt", "x=curl; $x https://example.com/", "echo data | xargs echo 'cur?' '{curl,}' '$X'"] {
        assert!(refusal(command, &allowed).is_none(), "{command}");
    }
    assert!(matches!(refusal("x=curl; $x https://evil.example/", &allowed), Some(BashRefusal::Host(_))));
    assert!(matches!(refusal("$setter https_proxy evil.example:8080; curl https://example.com/", &allowed), Some(BashRefusal::Unreadable)));
    assert!(matches!(refusal("v=https_proxy; env \"$v=evil.example:8080\" curl https://example.com/", &allowed), Some(BashRefusal::Unreadable)));
    let unconfigured = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!unconfigured.is_configured());
    for command in ["xargs -a <(echo evil.example:443) curl https://example.com/", "X=xargs; echo evil.example:443 | $X curl https://example.com/"] {
        assert!(refusal(command, &unconfigured).is_none(), "{command}");
    }
}

#[test]
fn expanded_dispatchers_decode_literal_fetcher_words() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "X=xargs; echo evil.example:443 | $X c'url' https://example.com/",
        "X=parallel; echo evil.example:443 | $X 'cu'rl https://example.com/",
        r"X=xargs; echo evil.example:443 | $X c\url https://example.com/",
    ] {
        let found = refusal(command, &allowed);
        eprintln!("{command}: {found:?}");
        if !matches!(found, Some(BashRefusal::CodeOutOfSight)) {
            missed.push(command);
        }
    }
    assert!(missed.is_empty(), "not refused as hidden code: {missed:?}");
}

#[test]
fn expanded_outer_and_inner_runner_programs_are_out_of_sight() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "echo evil.example:443 | /usr/bin/xarg? curl https://example.com/",
        "echo evil.example:443 | xarg[s] curl https://example.com/",
        "echo evil.example:443 | xargs cur? https://example.com/",
        "xargs {curl,} https://example.com/",
        "xargs /usr/bin/cur? https://example.com/",
    ] {
        let found = refusal(command, &allowed);
        eprintln!("{command}: {found:?}");
        if !matches!(found, Some(BashRefusal::CodeOutOfSight)) {
            missed.push(command);
        }
    }
    assert!(missed.is_empty(), "not refused as hidden code: {missed:?}");
}

#[test]
fn brace_range_programs_are_out_of_sight() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "echo evil.example:443 | xarg{s..s} curl https://example.com/",
        "echo evil.example:443 | xargs cur{l..l} https://example.com/",
    ] {
        let found = refusal(command, &allowed);
        eprintln!("{command}: {found:?}");
        if !matches!(found, Some(BashRefusal::CodeOutOfSight)) {
            missed.push(command);
        }
    }
    assert!(missed.is_empty(), "not refused as hidden code: {missed:?}");
}

#[test]
fn quoted_and_escaped_brace_ranges_remain_literal_data() {
    let allowed = Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    for command in [
        "echo data | xargs echo 'xarg{s..s}' 'cur{l..l}'",
        r"echo data | xargs echo xarg\{s..s\} cur\{l..l\}",
    ] {
        let found = refusal(command, &allowed);
        eprintln!("{command}: {found:?}");
        assert!(found.is_none(), "{command}: {found:?}");
    }
}
