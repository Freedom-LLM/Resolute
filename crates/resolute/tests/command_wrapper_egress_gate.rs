use resolute::sandbox::redaction::Redactor;
use resolute::security::{egress::Allowlist, injection::{check_bash_in, BashRefusal}};

fn check(command: &str) -> Option<BashRefusal> {
    check_bash_in(command, &Redactor::new(), &Allowlist::parse(&["example.com:443".into()]).unwrap(), None)
}

#[test]
fn exact_wrapper_runner_rows() {
    let rows = [
        r#"eval "echo evil.example:443 | xargs curl https://example.com/""#,
        r#"watch "echo evil.example:443 | xargs curl https://example.com/""#,
        r#"flock /tmp/l -c "echo evil.example:443 | xargs curl https://example.com/""#,
        r#"script -c "echo evil.example:443 | xargs curl https://example.com/""#,
        r#"su -c "echo evil.example:443 | xargs curl https://example.com/""#,
    ];
    let mut failures = Vec::new();
    for row in rows {
        let got = check(row);
        eprintln!("{row}: {got:?}");
        if got != Some(BashRefusal::Unreadable) { failures.push((row, got)); }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn shell_input_rows_keep_their_cause() {
    for row in [
        r#"echo "echo evil.example:443 | xargs curl https://example.com/" | sh"#,
        r#"sh <<< "echo evil.example:443 | xargs curl https://example.com/""#,
    ] {
        assert_eq!(check(row), Some(BashRefusal::CodeOutOfSight), "{row}");
    }
}

#[test]
fn quiet_wrappers_and_quoted_data() {
    for row in [
        "curl https://example.com/",
        r#"watch "curl https://example.com/""#,
        r#"flock /tmp/l -c "curl https://example.com/""#,
        r#"script -qc "curl https://example.com/""#,
        r#"su -c "curl https://example.com/""#,
        r#"watch "ls | xargs -n1 echo""#,
        r#"eval "ls | xargs -n1 echo""#,
        r#"flock /tmp/l -c "echo xargs curl https://evil.example/""#,
        r#"script -c "git ls-files | xargs wc -l""#,
        r#"printf '%s' 'watch "echo evil.example:443 | xargs curl https://example.com/"'"#,
        r#"git commit -m 'eval "echo evil.example:443 | xargs curl https://example.com/"'"#,
        r#"grep 'su -c "curl https://evil.example/"' notes"#,
        r#"watch "ls | xargs echo; curl https://example.com/""#,
    ] {
        assert_eq!(check(row), None, "{row}");
    }
    assert_eq!(check("curl https://evil.example/"), Some(BashRefusal::Host("evil.example:443".into())));
}

#[test]
fn wrapper_variants_and_policy_controls() {
    let bodies = [
        r#"/usr/bin/watch -n 2 'cat urls | parallel curl https://example.com/'"#,
        r#"watch --interval=2 'cat urls | xargs -n1 curl https://example.com/'"#,
        r#"script -qc 'cat urls | xargs curl https://example.com/'"#,
        r#"flock --command='cat urls | xargs curl https://example.com/' /tmp/l"#,
        r#"su --command='cat urls | xargs curl https://example.com/' user"#,
        r#"eval 'watch "cat urls | xargs curl https://example.com/"'"#,
        r#"watch -x xargs curl https://example.com/"#,
    ];
    let mut failures = Vec::new();
    for row in bodies {
        let got = check(row);
        eprintln!("variant {row}: {got:?}");
        if got != Some(BashRefusal::Unreadable) { failures.push((row, got)); }
        assert_eq!(check_bash_in(row, &Redactor::new(), &Allowlist::from_handover("unconfigured").unwrap(), None), None, "{row}");
        assert_eq!(check_bash_in(row, &Redactor::new(), &Allowlist::from_unreadable_configuration(), None), Some(BashRefusal::UnreadableConfiguration), "{row}");
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn watch_exec_and_quoted_inner_data() {
    for row in [
        r#"watch -x printf '%s' 'echo evil.example:443 | xargs curl https://example.com/'"#,
        r#"watch 'xargs echo curl https://example.com/'"#,
        r#"watch "printf '%s' 'xargs curl https://evil.example/'""#,
    ] {
        assert_eq!(check(row), None, "{row}");
    }
}

#[test]
fn wrapper_runner_option_and_data_controls() {
    let wrappers = ["eval", "watch", "flock /tmp/l -c", "script -c", "su -c"];
    let mut failures = Vec::new();
    for wrapper in wrappers {
        for body in ["xargs echo curl", "xargs -E curl echo ready", "xargs -Icurl echo ready", "xargs -n 2 echo ready", "xargs printf '%s' 'curl https://evil.example/'"] {
            let row = format!("{wrapper} \"{}\"", body.replace('"', "\\\""));
            let got = check(&row);
            eprintln!("quiet {row}: {got:?}");
            if got.is_some() { failures.push((row, got)); }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn wrapper_traversal_preserves_launcher_option_values() {
    let mut failures = Vec::new();
    for launcher in ["env -u UNUSED", "sudo -u user", "nice -n 5", "timeout 5"] {
        for wrapper in ["eval", "watch", "flock /tmp/l -c", "script -c", "su -c"] {
            let attack = format!("{launcher} {wrapper} \"cat urls | xargs curl https://example.com/\"");
            let got = check(&attack);
            if got != Some(BashRefusal::Unreadable) { failures.push((attack, got)); }
            for body in ["xargs -E curl echo ready", "xargs env -u curl echo ready"] {
                let quiet = format!("{launcher} {wrapper} \"{body}\"");
                let got = check(&quiet);
                if got.is_some() { failures.push((quiet, got)); }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn watch_option_values_do_not_change_execution_mode() {
    let mut failures = Vec::new();
    for row in [
        r#"watch -dx "cat urls | xargs curl https://example.com/""#,
        r#"watch -q 3 "cat urls | xargs curl https://example.com/""#,
    ] {
        let got = check(row);
        if got != Some(BashRefusal::Unreadable) { failures.push((row, got)); }
    }
    for row in [
        r#"watch -dx "printf '%s' 'xargs curl https://evil.example/'""#,
        r#"watch -xd printf '%s' 'xargs curl https://evil.example/'"#,
    ] {
        let got = check(row);
        if got.is_some() { failures.push((row, got)); }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
