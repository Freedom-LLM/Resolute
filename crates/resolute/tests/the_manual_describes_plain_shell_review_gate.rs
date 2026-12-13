const MANUAL: &str = include_str!("../docs/manual.md");

fn section(start: &str, end: &str) -> &'static str {
    MANUAL.split_once(start).unwrap().1.split_once(end).unwrap().0
}

#[test]
fn shell_review_describes_plain_shapes_and_password_floors() {
    let shell = section("### The seven hard blocks, and what Rebel Mode may do about them", "## ");
    for claim in [
        "plain command shapes",
        "does not decode a disguise",
        "Unreadable destructive command",
        "Unreadable command authority",
        "user password",
        "root and home deletion floors",
    ] {
        assert!(shell.contains(claim), "missing shell boundary: {claim}");
    }
    assert!(!shell.contains("for d in /dev/sda; do mkfs.ext4 $d; done`, is asked about with the typed confirmation"));
}

#[test]
fn network_review_separates_unreadability_from_plain_command_refusals() {
    let network = section("### When network access is refused", "### When a file or project path is refused");
    for claim in [
        "Unreadability alone is a hard refusal only for a network command",
        "plain command shapes",
        "does not decode a disguise",
        "ordinary permission checks",
        "operator",
    ] {
        assert!(network.contains(claim), "missing network boundary: {claim}");
    }
}

#[test]
fn generated_security_describes_the_same_shell_boundaries() {
    let security = resolute::security::threat::published_section();
    for claim in [
        "plain command shapes",
        "do not decode disguises",
        "Unreadability alone is a hard refusal only for a network command",
        "root and home deletion floors",
        "user password",
    ] {
        assert!(security.contains(claim), "missing published shell boundary: {claim}");
    }
}

#[test]
fn documented_shell_roles_match_the_landed_readers() {
    use resolute::sandbox::catastrophic::{detect, Tier};
    use resolute::sandbox::redaction::Redactor;
    use resolute::security::egress::Allowlist;
    use resolute::security::injection::{check_bash_in, BashRefusal};

    for command in ["echo safe", "find -L / -name '-delete' -print"] {
        assert!(detect(command).is_none(), "{command}");
    }
    for command in ["find -L / '-delete'", "rm --unknown-option build/"] {
        assert_eq!(detect(command).unwrap().tier, Tier::ForcePrompt, "{command}");
    }
    for command in ["rm -rf /", "rm -rf ~", "find -L / -delete"] {
        assert_eq!(detect(command).unwrap().tier, Tier::HardBlocked, "{command}");
    }
    let allowlist = Allowlist::parse(&["allowed.example:443".to_owned()]).unwrap();
    let redactor = Redactor::new();
    assert!(check_bash_in("echo safe", &redactor, &allowlist, None).is_none());
    assert!(check_bash_in("curl https://allowed.example/", &redactor, &allowlist, None).is_none());
    assert!(matches!(check_bash_in("curl https://outside.example/", &redactor, &allowlist, None), Some(BashRefusal::Host(_))));
    assert!(matches!(check_bash_in("curl -K settings", &redactor, &allowlist, None), Some(BashRefusal::Unreadable)));
    eprintln!("measured plain data, unsupported destructive shapes, root/home deletion floors and readable/unreadable network destinations");
}

#[test]
fn quoted_delete_mentions_have_a_file_tool_route() {
    let route = "If this text only mentions such a delete (a commit or pull request message, a search pattern, a string in a file), write that text to a file with the file tool and pass the file (`git commit -F <file>`, `gh pr create --body-file <file>`, `grep -f <file>`); a delete itself is never run here, and running such a file as a script is not a way around this.";
    let shell = section("### The seven hard blocks, and what Rebel Mode may do about them", "## ");
    assert!(shell.contains("Quoted data stays data, with one exception:"));
    assert!(shell.contains(route));
    let refusal = section("### When a command is refused outright", "### When a command is too large to read");
    assert!(refusal.contains(route));
    assert!(refusal.contains("The model must not try another command, tool or form to reach the same result."));
}

#[test]
fn unbridged_egress_names_content_selected_hosts_and_container_residuals() {
    assert!(MANUAL.contains("a host that an allowed index or find-links page, a redirect, or a registry's download list points to is not checked there"));
    for claim in ["registries.conf", "registry mirrors", "blob redirects", "short image name", "container's own traffic"] {
        assert!(MANUAL.contains(claim), "missing container residual: {claim}");
    }
}

#[test]
fn unconfined_profile_scanning_does_not_promise_every_profile_runs() {
    assert!(MANUAL.contains("with the sandbox off, a tool's shell may read the operator's own home profiles"));
    assert!(!MANUAL.contains("with the sandbox off, a tool's shell reads the operator's own home profiles"));
}
