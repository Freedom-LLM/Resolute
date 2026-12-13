use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const WRAPPED_CORE_REDIRECT_FETCHES: &[&str] = &[
    "< urls xargs curl https://api.mycompany.com/",
    "<urls xargs curl https://api.mycompany.com/",
    "xargs <urls curl https://api.mycompany.com/",
    "xargs 2>/dev/null curl https://api.mycompany.com/",
    "xargs 2>&1 curl https://api.mycompany.com/",
    "2>&1 xargs curl https://api.mycompany.com/",
    "xargs -n 1 3<&0 curl https://api.mycompany.com/",
    "cat urls | xargs 2>>errors curl https://api.mycompany.com/",
];

const WRAPPED_CORE_OPTION_FETCHES: &[&str] = &[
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

const WRAPPED_CORE_FETCHER_ROWS: &[&str] = &[
    "cat names | xargs drill @api.mycompany.com api.mycompany.com",
    "cat opts | xargs pip install --index-url https://api.mycompany.com/simple package",
    "cat opts | xargs pip3 install --index-url https://api.mycompany.com/simple package",
    "cat opts | xargs uv pip install --index-url https://api.mycompany.com/simple package",
    "cat opts | xargs npm install --registry https://api.mycompany.com/ package",
    "cat opts | xargs pnpm install --registry https://api.mycompany.com/ package",
    "cat opts | xargs yarn add --registry https://api.mycompany.com/ package",
    "cat opts | xargs npx --registry https://api.mycompany.com/ package",
];

const WRAPPED_CORE_QUIET_ROWS: &[&str] = &[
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

const WRAPPED_CORE_RUNNER_LOCAL_CONTROLS: &[&str] = &[
    "printf '%s' local | xargs echo",
    "find . -name '*.tmp' | xargs rm",
    "git ls-files -z | xargs -0 git add",
    "git commit -m 'pipe the list through xargs curl'",
    "grep 'xargs curl' notes.txt",
    "printf '%s' 'parallel curl'",
    "xargs echo curl",
];


const WRAPPED_CORE_WRAPPERS: &[&str] = &["eval", "watch", "flock /tmp/l -c", "script -qc", "su -c"];

fn wrapped_core_policy() -> Allowlist {
    Allowlist::parse(&["api.mycompany.com:443".into(), "api.mycompany.com:53".into(), "example.com:443".into()]).unwrap()
}

fn wrapped_core_command(wrapper: &str, body: &str) -> String {
    format!("{wrapper} '{}'", body.replace('\'', "'\\''"))
}

fn wrapped_core_assert(rows: &[&str], policy: &Allowlist, expected: Option<&BashRefusal>) {
    let mut wrong = Vec::new();
    for wrapper in WRAPPED_CORE_WRAPPERS {
        for body in rows {
            let command = wrapped_core_command(wrapper, body);
            let got = check_bash_in(&command, &Redactor::new(), policy, None);
            eprintln!("wrapped-core {wrapper:?} body={body:?}: {got:?}");
            if got.as_ref() != expected { wrong.push((command, got)); }
        }
    }
    assert!(wrong.is_empty(), "wrapped-core mismatch: {wrong:#?}");
}

#[test]
fn wrapped_core_redirection_fold_is_visible() {
    wrapped_core_assert(WRAPPED_CORE_REDIRECT_FETCHES, &wrapped_core_policy(), Some(&BashRefusal::Unreadable));
}

#[test]
fn wrapped_core_option_fold_is_visible() {
    wrapped_core_assert(WRAPPED_CORE_OPTION_FETCHES, &wrapped_core_policy(), Some(&BashRefusal::Unreadable));
}

#[test]
fn wrapped_core_fetcher_fold_is_visible() {
    wrapped_core_assert(WRAPPED_CORE_FETCHER_ROWS, &wrapped_core_policy(), Some(&BashRefusal::Unreadable));
}

#[test]
fn wrapped_core_quiet_and_quoted_rows_keep_their_roles() {
    for policy in [wrapped_core_policy(), Allowlist::from_unreadable_configuration()] {
        wrapped_core_assert(WRAPPED_CORE_QUIET_ROWS, &policy, None);
        wrapped_core_assert(WRAPPED_CORE_RUNNER_LOCAL_CONTROLS, &policy, None);
    }
}

#[test]
fn wrapped_core_unconfigured_policy_keeps_all_rows() {
    let policy = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!policy.is_configured() && !policy.configuration_is_unreadable());
    for rows in [WRAPPED_CORE_REDIRECT_FETCHES, WRAPPED_CORE_OPTION_FETCHES, WRAPPED_CORE_FETCHER_ROWS, WRAPPED_CORE_QUIET_ROWS, WRAPPED_CORE_RUNNER_LOCAL_CONTROLS] {
        wrapped_core_assert(rows, &policy, None);
    }
}

#[test]
fn wrapped_core_unreadable_configuration_keeps_its_cause() {
    let policy = Allowlist::from_unreadable_configuration();
    for rows in [WRAPPED_CORE_REDIRECT_FETCHES, WRAPPED_CORE_OPTION_FETCHES, WRAPPED_CORE_FETCHER_ROWS] {
        wrapped_core_assert(rows, &policy, Some(&BashRefusal::UnreadableConfiguration));
    }
}

#[test]
fn wrapped_core_direct_endpoint_controls_are_measured() {
    let policy = wrapped_core_policy();
    for command in ["curl https://api.mycompany.com/", "curl https://example.com/"] {
        assert_eq!(check_bash_in(command, &Redactor::new(), &policy, None), None, "{command}");
    }
    assert_eq!(check_bash_in("curl https://evil.example/", &Redactor::new(), &policy, None), Some(BashRefusal::Host("evil.example:443".into())));
}
