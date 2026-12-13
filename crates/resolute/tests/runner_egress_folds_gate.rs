use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const REDIRECT_FETCHES: &[&str] = &[
    "< urls xargs curl https://api.mycompany.com/",
    "<urls xargs curl https://api.mycompany.com/",
    "xargs <urls curl https://api.mycompany.com/",
    "xargs 2>/dev/null curl https://api.mycompany.com/",
    "xargs 2>&1 curl https://api.mycompany.com/",
    "2>&1 xargs curl https://api.mycompany.com/",
    "xargs -n 1 3<&0 curl https://api.mycompany.com/",
    "cat urls | xargs 2>>errors curl https://api.mycompany.com/",
];

const OPTION_FETCHES: &[&str] = &[
    "cat urls | xargs --r curl https://api.mycompany.com/ {}",
    "cat urls | xargs --re curl https://api.mycompany.com/ {}",
    "cat urls | xargs --replace curl https://api.mycompany.com/ {}",
    "cat urls | parallel --eof curl https://api.mycompany.com/",
    "cat urls | parallel --max-lines curl https://api.mycompany.com/",
    "cat urls | parallel --replace curl https://api.mycompany.com/",
    "cat urls | parallel --nice 10 curl https://api.mycompany.com/",
    "cat urls | parallel --load 80% curl https://api.mycompany.com/",
    "cat urls | parallel --memfree 1G curl https://api.mycompany.com/",
    "cat urls | parallel --wd work curl https://api.mycompany.com/",
    "cat urls | parallel --block 1M curl https://api.mycompany.com/",
    "cat urls | parallel --tagstring value curl https://api.mycompany.com/",
    "cat urls | parallel --sshloginfile hosts curl https://api.mycompany.com/",
    "cat urls | parallel --future-knob 10 curl https://api.mycompany.com/",
];

const FETCHER_ROWS: &[&str] = &[
    "cat names | xargs drill @api.mycompany.com api.mycompany.com",
    "cat opts | xargs pip install --index-url https://api.mycompany.com/simple package",
    "cat opts | xargs pip3 install --index-url https://api.mycompany.com/simple package",
    "cat opts | xargs uv pip install --index-url https://api.mycompany.com/simple package",
    "cat opts | xargs npm install --registry https://api.mycompany.com/ package",
    "cat opts | xargs pnpm install --registry https://api.mycompany.com/ package",
    "cat opts | xargs yarn add --registry https://api.mycompany.com/ package",
    "cat opts | xargs npx --registry https://api.mycompany.com/ package",
];

const QUIET_ROWS: &[&str] = &[
    "< urls xargs echo",
    "xargs 2>&1 echo",
    "xargs echo '<'",
    "xargs -I'<' echo '<'",
    "xargs printf '%s' '2>&1 curl'",
    "xargs --r echo {}",
    "xargs --eof echo",
    "parallel --eof echo value",
    "parallel --nice 10 echo value",
    "parallel --load 80% echo value",
    "printf '%s' 'xargs 2>&1 curl'",
];

fn runner_folds_allowlist() -> Allowlist {
    Allowlist::parse(&["api.mycompany.com:443".into(), "api.mycompany.com:53".into()]).unwrap()
}

fn runner_folds_reject_unreadable(rows: &[&str]) {
    let list = runner_folds_allowlist();
    assert_eq!(check_bash_in("curl https://api.mycompany.com/", &Redactor::new(), &list, None), None);
    assert_eq!(check_bash_in("curl https://evil.example/", &Redactor::new(), &list, None), Some(BashRefusal::Host("evil.example:443".into())));
    let mut wrong = Vec::new();
    for command in rows {
        let refusal = check_bash_in(command, &Redactor::new(), &list, None);
        eprintln!("review fold {command:?}: {refusal:?}");
        if refusal != Some(BashRefusal::Unreadable) { wrong.push((command, refusal)); }
    }
    assert!(wrong.is_empty(), "runner fold missed: {wrong:#?}");
}

#[test]
fn redirections_do_not_hide_runner_or_program() { runner_folds_reject_unreadable(REDIRECT_FETCHES); }

#[test]
fn runner_option_values_do_not_hide_program() { runner_folds_reject_unreadable(OPTION_FETCHES); }

#[test]
fn every_already_judged_fetcher_remains_visible_after_runner() { runner_folds_reject_unreadable(FETCHER_ROWS); }

#[test]
fn local_redirects_quoted_data_and_known_option_values_remain_quiet() {
    for list in [runner_folds_allowlist(), Allowlist::from_unreadable_configuration()] {
        for command in QUIET_ROWS {
            let refusal = check_bash_in(command, &Redactor::new(), &list, None);
            eprintln!("review quiet unreadable_policy={} {command:?}: {refusal:?}", list.configuration_is_unreadable());
            assert_eq!(refusal, None, "quiet: {command}");
        }
    }
}

#[test]
fn unconfigured_policy_keeps_all_fold_rows() {
    let list = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!list.is_configured() && !list.configuration_is_unreadable());
    for command in REDIRECT_FETCHES.iter().chain(OPTION_FETCHES.iter()).chain(FETCHER_ROWS.iter()).chain(QUIET_ROWS.iter()) {
        assert_eq!(check_bash_in(command, &Redactor::new(), &list, None), None, "unconfigured: {command}");
    }
}

#[test]
fn unreadable_configuration_remains_the_cause_for_runner_folds() {
    let list = Allowlist::from_unreadable_configuration();
    let mut wrong = Vec::new();
    for command in REDIRECT_FETCHES.iter().chain(OPTION_FETCHES.iter()).chain(FETCHER_ROWS.iter()) {
        let refusal = check_bash_in(command, &Redactor::new(), &list, None);
        eprintln!("review unreadable {command:?}: {refusal:?}");
        if refusal != Some(BashRefusal::UnreadableConfiguration) { wrong.push((command, refusal)); }
    }
    assert!(wrong.is_empty(), "configuration cause lost: {wrong:#?}");
}
