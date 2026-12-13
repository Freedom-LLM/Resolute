use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const REDIRECTS: &[&str] = &[
    "while read l; do echo \"$l\"; done < <(cat urls | xargs curl https://api.mycompany.com/)",
    "diff <(cat urls | xargs curl https://api.mycompany.com/) expected",
    "paste <(true; xargs curl https://api.mycompany.com/ < urls) x",
    "cat urls | tee >(xargs curl https://api.mycompany.com/)",
    "xargs < <(cat urls) curl https://api.mycompany.com/",
    "xargs -a <(cat urls) curl https://api.mycompany.com/",
    "xargs --arg-file=<(cat urls) curl https://api.mycompany.com/",
    "xargs <<<\"$(cat urls)\" curl https://api.mycompany.com/",
    "xargs <<EOF curl https://api.mycompany.com/\ninput\nEOF",
    "xargs <<-EOF curl https://api.mycompany.com/\n\tinput\nEOF",
    "cat urls | xargs {fd}<x curl https://api.mycompany.com/",
];

const LOCAL: &[&str] = &[
    "xargs --future-knob grep local",
    "diff <() expected",
    "xargs <<< \"$list\" wc -l",
    "xargs <<EOF rm\na\nEOF",
    "parallel --group gzip ::: *.log",
    "parallel --lb gzip ::: *.log",
    "parallel --plus gzip ::: *.log",
    "parallel --header : gzip ::: *.log",
    "parallel --files gzip ::: *.log",
    "parallel --group grep line ::: notes.txt",
    "xargs --open-tty vim",
    "find . | xargs grep line",
    "parallel --jobs 4 gzip ::: *.log",
    "printf '%s' local | xargs echo",
    "xargs < <(cat names)",
    "xargs < <(cat names) grep local",
    "xargs < <(cat names) echo curl",
];

const UNKNOWN_FETCHES: &[&str] = &[
    "xargs --future-knob python3 -c 'print(1)'",
    "xargs --future-knob node -e 'console.log(1)'",
    "parallel --future-knob ruby -e 'puts 1'",
    "parallel --future-knob perl -e 'print 1'",
    "parallel --future-knob gzip ::: *.log",
    "cat urls | parallel --future-knob 10 curl https://api.mycompany.com/",
    "cat urls | xargs --future-knob curl https://api.mycompany.com/",
    "cat urls | parallel --future-knob 10 env curl https://api.mycompany.com/",
    "cat urls | parallel --future-knob 10 sh -c 'curl https://api.mycompany.com/'",
    "cat urls | parallel --future-knob 10 $PROGRAM https://api.mycompany.com/",
    "cat urls | parallel --future-knob cur? https://api.mycompany.com/",
    "parallel --future-knob ::: $PROGRAM",
    "parallel --future-knob ::: cur?",
];

fn refusal(command: &str, policy: &Allowlist) -> Option<BashRefusal> {
    check_bash_in(command, &Redactor::new(), policy, None)
}

#[test]
fn remaining_runner_redirections_require_review() {
    let start = std::time::Instant::now();
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    let mut missed = Vec::new();
    for command in REDIRECTS {
        let found = refusal(command, &policy);
        eprintln!("redirect {command:?}: {found:?}");
        if found.is_none() { missed.push(command); }
    }
    eprintln!("redirect elapsed={:?}", start.elapsed());
    assert!(missed.is_empty(), "runner redirection was not reviewed: {missed:#?}");
}

#[test]
fn unknown_runner_options_keep_local_programs_quiet() {
    let mut wrong = Vec::new();
    for policy in [Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap(), Allowlist::from_unreadable_configuration()] {
        for command in LOCAL {
            let found = refusal(command, &policy);
            eprintln!("local unreadable={} {command:?}: {found:?}", policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found)); }
        }
    }
    assert!(wrong.is_empty(), "local runner commands refused: {wrong:#?}");
}

#[test]
fn a_parallel_long_option_no_table_names_exactly_is_reviewed() {
    let mut quiet = Vec::new();
    for policy in [Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap(), Allowlist::from_unreadable_configuration()] {
        for command in ["parallel --future-knob gzip ::: local.log", "parallel --gro gzip ::: *.log"] {
            let found = refusal(command, &policy);
            eprintln!("unnamed parallel option unreadable={} {command:?}: {found:?}", policy.configuration_is_unreadable());
            if found.is_none() { quiet.push(command); }
        }
    }
    assert!(quiet.is_empty(), "a parallel option the table does not name exactly ran quietly: {quiet:#?}");
}

#[test]
fn unknown_options_do_not_hide_later_fetchers_or_dispatchers() {
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    let mut missed = Vec::new();
    for command in UNKNOWN_FETCHES {
        let found = refusal(command, &policy);
        eprintln!("unknown fetch {command:?}: {found:?}");
        if found.is_none() { missed.push(command); }
    }
    assert!(missed.is_empty(), "unknown option hid fetch: {missed:#?}");
}

#[test]
fn absent_policy_keeps_runner_redirections_and_options() {
    let policy = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!policy.is_configured() && !policy.configuration_is_unreadable());
    let mut wrong = Vec::new();
    for command in REDIRECTS.iter().chain(LOCAL).chain(UNKNOWN_FETCHES) {
        let found = refusal(command, &policy);
        eprintln!("unconfigured {command:?}: {found:?}");
        if found.is_some() { wrong.push((command, found)); }
    }
    assert!(wrong.is_empty(), "absent policy refused: {wrong:#?}");
}

#[test]
fn unreadable_policy_is_the_cause_when_runner_input_requires_review() {
    let policy = Allowlist::from_unreadable_configuration();
    let mut wrong = Vec::new();
    for command in REDIRECTS.iter().chain(UNKNOWN_FETCHES) {
        let found = refusal(command, &policy);
        eprintln!("unreadable {command:?}: {found:?}");
        if found != Some(BashRefusal::UnreadableConfiguration) { wrong.push((command, found)); }
    }
    assert!(wrong.is_empty(), "configuration cause missing: {wrong:#?}");
}

#[test]
fn expanded_here_input_keeps_hidden_code_review() {
    for (policy, expected) in [(Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap(), BashRefusal::CodeOutOfSight), (Allowlist::from_unreadable_configuration(), BashRefusal::UnreadableConfiguration)] {
        assert_eq!(refusal("xargs <<<\"$files\" rm", &policy), Some(expected));
    }
}

#[test]
fn process_substitution_bodies_keep_runner_review() {
    let policy = Allowlist::parse(&["example.com:443".into()]).unwrap();
    for command in [
        "while read l; do echo \"$l\"; done < <(cat urls | xargs curl https://example.com/)",
        "diff <(cat urls | xargs curl https://example.com/) expected",
        "paste <(true; xargs curl https://example.com/ < urls) x",
        "cat urls | tee >(xargs curl https://example.com/)",
        "diff <(cat <(cat urls) | xargs curl https://example.com/) expected",
    ] {
        let found = refusal(command, &policy);
        eprintln!("process body {command:?}: {found:?}");
        assert_eq!(found, Some(BashRefusal::Unreadable));
    }
    for command in ["diff <(cat local) expected", "cat local | tee >(wc -l)"] {
        assert_eq!(refusal(command, &policy), None);
    }
}

#[test]
fn quoted_parallel_fetch_programs_require_review() {
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "cat urls | parallel --future-knob 'curl https://api.mycompany.com/'",
        "cat urls | parallel --future-knob 'wget -i -'",
        "parallel --future-knob ::: 'curl https://api.mycompany.com/x'",
        "cat urls | parallel -j4 'curl https://api.mycompany.com/'",
        "cat urls | parallel -j4 '/usr/bin/curl https://api.mycompany.com/'",
    ] {
        let found = refusal(command, &policy);
        eprintln!("quoted fetch {command:?}: {found:?}");
        if found.is_none() { missed.push(command); }
    }
    assert!(missed.is_empty(), "quoted fetch escaped review: {missed:#?}");
    assert_eq!(refusal("parallel -j4 'echo local' ::: value", &policy), None);
}

#[test]
fn plain_replacement_programs_keep_wrapper_delegation() {
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    let command = concat!("cat urls | xargs -I", " sh env sh -c 'curl https://api.mycompany.com/'");
    let found = refusal(command, &policy);
    eprintln!("plain replacement {command:?}: {found:?}");
    assert!(found.is_some(), "plain replacement hid wrapper command");
}

#[test]
fn here_input_before_runner_options_keeps_fetch_review() {
    let policy = Allowlist::parse(&["api.mycompany.com:443".into()]).unwrap();
    let mut missed = Vec::new();
    for command in [
        "xargs <<<\"$u\" -n1 curl https://api.mycompany.com/",
        "xargs <<< local -n1 curl https://api.mycompany.com/",
        "xargs <<EOF -I{} curl https://api.mycompany.com/{}\ninput\nEOF",
        "xargs <<-EOF -n1 curl https://api.mycompany.com/\n\tinput\nEOF",
    ] {
        let found = refusal(command, &policy);
        eprintln!("here options {command:?}: {found:?}");
        if found.is_none() { missed.push(command); }
    }
    assert!(missed.is_empty(), "here input hid runner options: {missed:#?}");
    assert_eq!(refusal("xargs <<< local -n1 wc -l", &policy), None);
}
