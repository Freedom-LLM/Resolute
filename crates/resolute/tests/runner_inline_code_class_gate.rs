use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const ARGUMENT_FED_INLINE_CODE: &[&str] = &[
    "parallel ruby -ne 'puts $_'",
    r#"cat destinations | parallel 'node -e "fetch(process.argv[1])"'"#,
    r#"cat destinations | parallel python3 -c 'import sys; print(sys.argv[1])'"#,
    r#"cat destinations | xargs python3 -c "$CODE""#,
    "cat destinations | xargs -I{} python3 -c {}",
    "cat destinations | xargs python3 -c",
    "cat destinations | xargs python3 -",
    "cat destinations | xargs perl -e 'print 1' -e",
    r#"cat destinations | xargs node --eval "$CODE""#,
    r#"echo https://evil.example/ | xargs node -e "fetch(process.argv[1])""#,
    r#"echo https://evil.example/ | xargs node -e 'fetch(process.argv[1])'"#,
    r#"cat destinations | xargs env node --eval 'fetch(process.argv[1])'"#,
    "xargs ruby -e 'puts ARGV[0]'",
    "xargs perl -e 'print $ARGV[0]'",
    "xargs perl -we'print $ARGV[0]'",
    r#"cat names.txt | xargs perl -e "print 1""#,
    "xargs perl -e 'print $ARGV[0]' --",
    "xargs perl -ne 'print' --",
    "xargs -I-- node -e 'console.log(1)' --",
];

const FIXED_CODE_FED_ARGUMENTS: &[(&str, &str)] = &[
    (r#"echo https://evil.example/ | xargs python3 -c "import sys,urllib.request;urllib.request.urlopen(sys.argv[1])""#, r#"python3 -c "import sys,urllib.request;urllib.request.urlopen(sys.argv[1])" destination"#),
    (r#"cat destinations | xargs python3.12 -Bc 'import sys,urllib.request;urllib.request.urlopen(sys.argv[1])'"#, r#"python3.12 -Bc 'import sys,urllib.request;urllib.request.urlopen(sys.argv[1])' destination"#),
    (r#"cat names.txt | xargs python3 -c "import sys; print(sys.argv)""#, r#"python3 -c "import sys; print(sys.argv)" a b"#),
    (r#"echo app.py | xargs -I{} python3 -c "print(1)" {}"#, r#"python3 -c "print(1)" app.py"#),
    (r#"printf '%s' local | xargs python3 -c 'import sys; print(sys.argv[1])'"#, r#"python3 -c 'import sys; print(sys.argv[1])' local"#),
    (r#"xargs python3 -c 'import urllib.request; print(1)'"#, r#"python3 -c 'import urllib.request; print(1)' name"#),
    (r#"xargs python3 -W 'urllib.request.urlopen(argv[1])' -c 'print(1)'"#, r#"python3 -W 'urllib.request.urlopen(argv[1])' -c 'print(1)' name"#),
    (r#"xargs python3 -c 'print(f"{urllib.request.urlopen(sys.argv[1])}")'"#, r#"python3 -c 'print(f"{urllib.request.urlopen(sys.argv[1])}")' name"#),
    (r#"printf '%s' local | xargs python3 -c "print('urllib.request.urlopen(sys.argv[1])')""#, r#"python3 -c "print('urllib.request.urlopen(sys.argv[1])')" local"#),
    (r#"xargs python3 -c 'from urllib.request import urlopen; print(urlopen.__name__)'"#, r#"python3 -c 'from urllib.request import urlopen; print(urlopen.__name__)' name"#),
    (r#"echo hello | xargs python3 -c "import sys;print(sys.argv[1])""#, r#"python3 -c "import sys;print(sys.argv[1])" hello"#),
    (r#"xargs python3 -c 'print(1) # urllib.request.urlopen(argv[1])'"#, r#"python3 -c 'print(1) # urllib.request.urlopen(argv[1])' name"#),
    (r#"xargs python3 -c 'print("""urllib.request.urlopen(argv[1])""")'"#, r#"python3 -c 'print("""urllib.request.urlopen(argv[1])""")' name"#),
    (r#"xargs python3 -c 'import urllib.request as u; print(u.urlopen)'"#, r#"python3 -c 'import urllib.request as u; print(u.urlopen)' name"#),
    (r#"xargs python3 -c 'print(f"{{urllib.request.urlopen(sys.argv[1])}}")'"#, r#"python3 -c 'print(f"{{urllib.request.urlopen(sys.argv[1])}}")' name"#),
    (r#"xargs python3 -c 'import urllib.request; print(f"{urllib.request.urlopen.__name__}")'"#, r#"python3 -c 'import urllib.request; print(f"{urllib.request.urlopen.__name__}")' name"#),
    ("xargs node -e 'console.log(1)' --", "node -e 'console.log(1)' -- name"),
    ("xargs node -pe '1' --", "node -pe '1' -- name"),
];

const LITERAL_NONINLINE_AND_SYNTAX_CONTROLS: &[&str] = &[
    "find . -name '*.php' -print0 | xargs -0 -n1 php -l",
    "find . -name '*.js' | xargs -n1 node --check",
    "find . -name '*.rb' | xargs -n1 ruby -c",
    "xargs ruby scripts/local.rb",
    "xargs perl scripts/local.pl",
    "xargs ruby -Ilib scripts/local.rb",
    "xargs perl -Ilib scripts/local.pl",
    r#"xargs echo python3 -c 'urllib.request.urlopen(sys.argv[1])'"#,
    r#"git commit -m 'xargs python3 -c urllib.request.urlopen'"#,
    r#"grep 'urllib.request.urlopen(sys.argv[1])' notes.txt"#,
    r#"printf '%s' 'import urllib.request;urllib.request.urlopen(sys.argv[1])'"#,
    r#"python3 -c 'print(1)'"#,
    r#"node -e 'console.log(1)'"#,
    r#"xargs python3 scripts/local.py"#,
    r#"xargs node scripts/local.js"#,
    r#"xargs python3 -m py_compile scripts/local.py"#,
    r#"xargs node --check scripts/local.js"#,
    r#"xargs node --title=-e scripts/local.js"#,
    r#"xargs python3 -W '-c' scripts/local.py"#,
    r#"xargs node -r './setup-e.js' scripts/local.js"#,
    r#"xargs grep -e needle notes.txt"#,
    r#"xargs grep -c needle notes.txt"#,
    r#"xargs gzip -c notes.txt"#,
    r#"printf '%s' local | xargs"#,
    r#"find . -name '*.sh' | xargs bash -n"#,
];

fn configured() -> Allowlist {
    Allowlist::parse(&["example.com:443".into()]).unwrap()
}

fn inline_runner_gate_observation(command: &str, redactor: &Redactor, policy: &Allowlist, tag: &str) -> Option<BashRefusal> {
    let refusal = check_bash_in(command, redactor, policy, None);
    eprintln!("{tag} {command:?}: {refusal:?}");
    refusal
}

#[test]
fn registered_inline_runner_calls_are_uncertain_under_a_policy() {
    let redactor = Redactor::new();
    let mut wrong = Vec::new();
    for (tag, policy, expected) in [
        ("inline configured", configured(), Some(BashRefusal::Unreadable)),
        ("inline unreadable", Allowlist::from_unreadable_configuration(), Some(BashRefusal::UnreadableConfiguration)),
    ] {
        for command in ARGUMENT_FED_INLINE_CODE {
            let found = inline_runner_gate_observation(command, &redactor, &policy, tag);
            if found != expected { wrong.push(format!("{tag} {command:?}: {found:?}, expected {expected:?}")); }
        }
    }
    assert!(wrong.is_empty(), "argument-fed inline code remains unknown: {wrong:#?}");
}

#[test]
fn fixed_inline_code_fed_arguments_by_a_runner_is_judged_like_the_same_code_with_literal_arguments() {
    let redactor = Redactor::new();
    let long_inline_body = format!("xargs python3 -c '{}{}'", "#", "x".repeat(4094));
    let long_direct_body = format!("python3 -c '{}{}' name", "#", "x".repeat(4094));
    let mut wrong = Vec::new();
    for (tag, policy) in [("fixed code configured", configured()), ("fixed code unreadable", Allowlist::from_unreadable_configuration())] {
        for (runner, direct) in FIXED_CODE_FED_ARGUMENTS.iter().copied().chain(std::iter::once((long_inline_body.as_str(), long_direct_body.as_str()))) {
            let fed = inline_runner_gate_observation(runner, &redactor, &policy, tag);
            let literal = inline_runner_gate_observation(direct, &redactor, &policy, tag);
            if literal.is_some() { wrong.push(format!("the control failed: {tag} {direct:?} is refused ({literal:?}), so it cannot stand for the asked shape")); }
            if fed != literal { wrong.push(format!("{tag} {runner:?}: {fed:?}, while the same code with literal arguments {direct:?}: {literal:?}")); }
            if !resolute::sandbox::classifier::runs_interpreter_code(runner) { wrong.push(format!("{runner:?} is not read as running interpreter code, so it would not be asked")); }
        }
    }
    assert!(wrong.is_empty(), "fixed inline code fed its arguments by a runner is not judged like the same code with literal arguments: {wrong:#?}");
}

#[test]
fn literal_data_no_inline_code_and_syntax_checks_remain_quiet() {
    let redactor = Redactor::new();
    let mut wrong = Vec::new();
    for (tag, policy) in [("literal configured", configured()), ("literal unreadable", Allowlist::from_unreadable_configuration())] {
        for command in LITERAL_NONINLINE_AND_SYNTAX_CONTROLS {
            let found = inline_runner_gate_observation(command, &redactor, &policy, tag);
            if found.is_some() { wrong.push(format!("{tag} {command:?}: {found:?}")); }
        }
    }
    assert!(wrong.is_empty(), "literal or non-inline role changed: {wrong:#?}");
}

#[test]
fn absent_policy_preserves_all_inline_and_control_commands() {
    let policy = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!policy.is_configured() && !policy.configuration_is_unreadable());
    let redactor = Redactor::new();
    let long_inline_body = format!("xargs python3 -c '{}{}'", "#", "x".repeat(4094));
    let mut wrong = Vec::new();
    for command in ARGUMENT_FED_INLINE_CODE.iter().copied().chain(FIXED_CODE_FED_ARGUMENTS.iter().map(|(runner, _)| *runner)).chain(LITERAL_NONINLINE_AND_SYNTAX_CONTROLS.iter().copied()).chain(std::iter::once(long_inline_body.as_str())) {
        let found = inline_runner_gate_observation(command, &redactor, &policy, "unconfigured");
        if found.is_some() { wrong.push(format!("{command:?}: {found:?}")); }
    }
    assert!(wrong.is_empty(), "unconfigured policy changed: {wrong:#?}");
}

#[test]
fn earlier_causes_and_known_direct_hosts_keep_their_roles() {
    let redactor = Redactor::new();
    let mut wrong = Vec::new();
    for (command, expected) in [
        ("curl https://example.com/", None),
        ("curl https://evil.example/", Some(BashRefusal::Host("evil.example:443".into()))),
    ] {
        let found = inline_runner_gate_observation(command, &redactor, &configured(), "direct configured");
        if found != expected { wrong.push(format!("{command:?}: {found:?}, expected {expected:?}")); }
    }
    let hidden = format!("cat commands | sh; {}", r#"echo https://evil.example/ | xargs node -e "fetch(process.argv[1])""#);
    for (tag, policy, expected) in [
        ("hidden configured", configured(), Some(BashRefusal::CodeOutOfSight)),
        ("hidden unreadable", Allowlist::from_unreadable_configuration(), Some(BashRefusal::UnreadableConfiguration)),
    ] {
        let found = inline_runner_gate_observation(&hidden, &redactor, &policy, tag);
        if found != expected { wrong.push(format!("{tag}: {found:?}, expected {expected:?}")); }
    }
    let value = "inline_runner_boundary_control_value";
    let held = Redactor::new().with_known("access_token", value);
    let secret = format!("printf {value} | xargs node -e 'fetch(process.argv[1])'");
    for (tag, policy) in [
        ("secret configured", configured()),
        ("secret unreadable", Allowlist::from_unreadable_configuration()),
        ("secret unconfigured", Allowlist::from_handover("unconfigured").unwrap()),
    ] {
        let found = inline_runner_gate_observation(&secret, &held, &policy, tag);
        if !matches!(&found, Some(BashRefusal::Secret(_))) { wrong.push(format!("{tag}: {found:?}")); }
    }
    assert!(wrong.is_empty(), "earlier cause or direct-host control changed: {wrong:#?}");
}
