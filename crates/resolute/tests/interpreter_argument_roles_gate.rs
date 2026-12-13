use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

const FIXED_SCRIPT_OPERANDS: &[&str] = &[
    "parallel python3 scripts/local.py",
    "parallel python3 ::: item",
    "xargs -I{} python3 scripts/local.py",
    "xargs -ISLOT python3 scripts/local.py",
    concat!("xargs -I", " SLOT python3 scripts/local.py"),
    "xargs --replace=SLOT python3 scripts/local.py",
    "xargs --replace python3 scripts/local.py",
];
const SUBSTITUTED_SCRIPT_OPERANDS: &[&str] = &[
    "xargs -ISLOT python3 -- SLOT",
    "parallel python3 {}",
    "xargs -I{} python3 {}",
    "xargs -ISLOT python3 SLOT",
    concat!("xargs -I", " SLOT python3 SLOT"),
    "xargs --replace=SLOT python3 SLOT",
    "xargs --replace python3 {}",
    "parallel python3 {1}",
];
const INLINE_OPTION_ROLES: &[&str] = &[
    "xargs nodejs --print=1",
    "xargs perl -MLWP::Simple -e 'print $ARGV[0]'",
    "xargs perl -E 'say 1'",
    "xargs ruby -e'puts 1'",
    "xargs node --eval='console.log(1)'",
    "xargs node -pe '1'",
];
const PYTHON_INLINE_OPTION_ROLES: &[&str] = &[
    "xargs pypy3 -c 'print(1)'",
    "xargs python3 -c'print(1)'",
    "xargs python3.12 -Bc 'print(1)'",
    "xargs python3 -X dev -W ignore -c 'print(1)'",
];
const INLINE_OPTION_ROLES_WITH_CODE_OUT_OF_SIGHT: &[&str] = &[
    r#"xargs pypy3 -c "$CODE""#,
    r#"xargs nodejs --print="$CODE""#,
    r#"xargs ruby -ropen-uri -e "$CODE""#,
    r#"xargs perl -MLWP::Simple -e "$CODE""#,
    r#"xargs perl -E "$CODE""#,
    r#"xargs ruby -e"$CODE""#,
    r#"xargs python3 -c"$CODE""#,
    r#"xargs python3.12 -Bc "$CODE""#,
    r#"xargs python3 -X dev -W ignore -c "$CODE""#,
    r#"xargs node --eval="$CODE""#,
    r#"xargs node -pe "$CODE""#,
    r#"xargs node -pe "$CODE" --"#,
    r#": '$CODE'; xargs python3 -c "$CODE""#,
    r#"xargs python3 -c "$CODE" '$CODE'"#,
    r#"echo 'print($x)'; xargs python3 -c "print($x)""#,
    r#"echo '$(cat code.py)'; xargs python3 -c "$(cat code.py)""#,
];
const VALUE_FILE_AND_SYNTAX_ROLES: &[&str] = &[
    "xargs python3 --version",
    "xargs python3 -V",
    "xargs node --help",
    "xargs node -v",
    "xargs ruby --version",
    "xargs perl -v",
    "xargs python3 -Xdev -Wignore scripts/local.py",
    "xargs python3 -W '-c' scripts/local.py",
    "xargs node --title=-e scripts/local.js",
    "xargs node -r './setup-e.js' scripts/local.js",
    "xargs python3 -- -c",
    "xargs node -- --eval",
    "xargs node --check scripts/local.js",
    "xargs -ISLOT python3 -WSLOT scripts/local.py",
    "xargs --replace=SLOT node --title=SLOT scripts/local.js",
];
const UNKNOWN_OR_MIXED_OPTION_ROLES: &[&str] = &[
    "xargs node --check -e 'console.log(1)' --",
    "xargs ruby -ropen-uri -e 'puts ARGV[0]'",
    "xargs perl -c",
    "xargs node --check -e 'console.log(1)'",
    "xargs node --check=unused scripts/local.js",
    "xargs python3 --unknown-mode scripts/local.py",
    "xargs node --unknown-mode scripts/local.js",
];

fn runner_interpreter_role_observation(command: &str, policy: &Allowlist, tag: &str) -> Option<BashRefusal> {
    let found = check_bash_in(command, &Redactor::new(), policy, None);
    eprintln!("{tag} {command:?}: {found:?}");
    found
}

fn runner_interpreter_role_controls(commands: &[&str], group: &str, uncertain: bool) {
    let configured = Allowlist::parse(&["example.com:443".into()]).unwrap();
    let mut wrong = Vec::new();
    for (tag, policy, expected) in [
        ("configured", configured, if uncertain { Some(BashRefusal::Unreadable) } else { None }),
        ("unreadable", Allowlist::from_unreadable_configuration(), if uncertain { Some(BashRefusal::UnreadableConfiguration) } else { None }),
    ] {
        for command in commands {
            let found = runner_interpreter_role_observation(command, &policy, &format!("{group} {tag}"));
            if found != expected { wrong.push(format!("{tag} {command:?}: {found:?}, expected {expected:?}")); }
        }
    }
    assert!(wrong.is_empty(), "{group}: {wrong:#?}");
}

#[test]
fn fixed_script_operands_keep_their_file_role() {
    runner_interpreter_role_controls(FIXED_SCRIPT_OPERANDS, "fixed-script", false);
}

#[test]
fn substituted_script_operands_do_not_certify_an_execution_mode() {
    runner_interpreter_role_controls(SUBSTITUTED_SCRIPT_OPERANDS, "substituted-script", true);
}

#[test]
fn attached_and_clustered_inline_options_are_opaque() {
    runner_interpreter_role_controls(INLINE_OPTION_ROLES, "inline-option", true);
}

#[test]
fn python_inline_options_with_fixed_code_take_the_question() {
    runner_interpreter_role_controls(PYTHON_INLINE_OPTION_ROLES, "python-inline-option", false);
}

#[test]
fn attached_and_clustered_inline_options_with_code_out_of_sight_are_opaque() {
    runner_interpreter_role_controls(INLINE_OPTION_ROLES_WITH_CODE_OUT_OF_SIGHT, "inline-option-out-of-sight", true);
}

#[test]
fn option_values_files_and_syntax_checks_are_not_inline_bodies() {
    runner_interpreter_role_controls(VALUE_FILE_AND_SYNTAX_ROLES, "non-inline-option", false);
}

#[test]
fn unknown_option_arity_and_mixed_modes_remain_uncertain() {
    runner_interpreter_role_controls(UNKNOWN_OR_MIXED_OPTION_ROLES, "uncertain-option", true);
}

#[test]
fn unconfigured_policy_preserves_every_argument_role_control() {
    let policy = Allowlist::from_handover("unconfigured").unwrap();
    assert!(!policy.is_configured() && !policy.configuration_is_unreadable());
    let mut wrong = Vec::new();
    for command in FIXED_SCRIPT_OPERANDS.iter().chain(SUBSTITUTED_SCRIPT_OPERANDS).chain(INLINE_OPTION_ROLES).chain(PYTHON_INLINE_OPTION_ROLES).chain(INLINE_OPTION_ROLES_WITH_CODE_OUT_OF_SIGHT).chain(VALUE_FILE_AND_SYNTAX_ROLES).chain(UNKNOWN_OR_MIXED_OPTION_ROLES) {
        let found = runner_interpreter_role_observation(command, &policy, "unconfigured-role");
        if found.is_some() { wrong.push(format!("{command:?}: {found:?}")); }
    }
    assert!(wrong.is_empty(), "unconfigured role control changed: {wrong:#?}");
}

#[test]
fn supplied_files_after_end_of_options_require_review() {
    runner_interpreter_role_controls(&["xargs -I{} python3 -- {}", "xargs python3 --"], "supplied-script-after-options", true);
}

#[test]
fn syntax_only_interpreters_parse_supplied_files_without_running_them() {
    runner_interpreter_role_controls(&[
        "find . -name '*.php' -print0 | xargs -0 -n1 php -l",
        "find . -name '*.js' | xargs -n1 node --check",
        "find . -name '*.js' | xargs -n1 node -c",
        "find . -name '*.rb' | xargs -n1 ruby -c",
    ], "syntax-only-files", false);
}

#[test]
fn runner_module_installers_require_review() {
    runner_interpreter_role_controls(&["xargs python3 -m pip install", "xargs python3 -m pip3 install", "xargs python3 -m uv pip install"], "module-installer", true);
    runner_interpreter_role_controls(&["xargs python3 -m pytest", "xargs python3 -m py_compile scripts/local.py"], "fixed-module", false);
}

#[test]
fn substituted_startup_module_options_require_review() {
    runner_interpreter_role_controls(&[
        "xargs -I{} node -r {} app.js",
        "xargs -I{} node --import {} app.js",
        "xargs -I{} perl -M {} script.pl",
        "xargs -I{} perl -wM {} script.pl",
        "xargs -ISLOT python3 -W SLOT x.py",
    ], "substituted-startup-value", true);
}

#[test]
fn parallel_file_sources_do_not_supply_a_fixed_script() {
    runner_interpreter_role_controls(&["parallel python3 :::: listfile"], "parallel-source", true);
}

#[test]
fn a_literal_parallel_list_is_judged_as_the_command_each_input_makes() {
    let mut wrong = Vec::new();
    let mut answered = 0;
    for (tag, policy) in [("configured", Allowlist::parse(&["example.com:443".into()]).unwrap()), ("unreadable", Allowlist::from_unreadable_configuration())] {
        for (program, input) in [("python3", "item"), ("python3", "-"), ("python3", "-c"), ("python3", "-i"), ("python3", "'-cprint(1)'"), ("python3", "-- -"), ("curl", "https://example.com/"), ("curl", "https://elsewhere.example/"), ("curl", "-K-"), ("wget", "https://elsewhere.example/")] {
            let listed = runner_interpreter_role_observation(&format!("parallel {program} ::: {input}"), &policy, &format!("listed {tag}"));
            let typed = runner_interpreter_role_observation(&format!("{program} {input}"), &policy, &format!("typed {tag}"));
            if typed.is_some() { answered += 1; }
            if listed != typed { wrong.push(format!("{tag} {program} {input:?}: the list answered {listed:?}, the command it makes answers {typed:?}")); }
        }
    }
    assert!(answered > 0, "the control failed: no command a list makes was answered at all, so the walk compared nothing");
    assert!(wrong.is_empty(), "a literal parallel list was not judged as the command it makes: {wrong:#?}");
}
