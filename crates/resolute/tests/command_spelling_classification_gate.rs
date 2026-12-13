use resolute::sandbox::catastrophic::{detect, hard_blocked_message, Tier};

fn held(commands: &[&str]) {
    let missed: Vec<_> = commands.iter().filter(|command| detect(command).map(|found| found.tier) != Some(Tier::HardBlocked)).collect();
    assert!(missed.is_empty(), "commands escaped classification: {missed:?}");
}

fn allowed(commands: &[&str]) {
    for command in commands {
        assert_eq!(detect(command), None, "read-only command was held: {command}");
    }
}

fn asked_as_unreadable(commands: &[&str]) {
    for command in commands {
        let found = detect(command);
        assert!(found.as_ref().is_some_and(|found| found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command")), "a disguised program word was not asked about: {command}: {found:?}");
    }
}

#[test]
fn unicode_and_locale_program_names_are_classified() {
    held(&[
        r"$'\u0077ipefs' --all disk.img",
        r"$'\U00000077ipefs' --all disk.img",
        r"$'\u0073gdisk' --zap-all disk.img",
        r"w$'\u0069'pefs --all disk.img",
        r#"$"wipefs" --all disk.img"#,
        r#"$"sgdisk" --zap-all disk.img"#,
    ]);
    asked_as_unreadable(&[
        r"$'\u0077ipefs' --json disk.img",
        r"$'\U00000073gdisk' --print disk.img",
        r#"$"wipefs" --json disk.img"#,
        r#"$"sgdisk" --print disk.img"#,
        r"$'\x77ipefs' --json disk.img",
        r"$'\167ipefs' --json disk.img",
    ]);
    held(&[r"$'\x77ipefs' --all disk.img", r"$'\167ipefs' --all disk.img"]);
}

#[test]
fn posix_classes_in_program_names_are_classified() {
    held(&[
        "/usr/sbin/w[[:lower:]]pefs --all disk.img",
        "/usr/sbin/s[[:lower:]]disk --zap-all disk.img",
        "/usr/sbin/w[[:alpha:]]pefs --all disk.img",
        "/usr/sbin/w[![:digit:]]pefs --all disk.img",
        "/usr/sbin/w[i]pefs --all disk.img",
        "/usr/sbin/s[g]disk --zap-all disk.img",
    ]);
    asked_as_unreadable(&[
        "/usr/sbin/w[[:lower:]]pefs --json disk.img",
        "/usr/sbin/s[[:lower:]]disk --print disk.img",
        "/usr/sbin/w[[:alpha:]]pefs --json disk.img",
        "/usr/sbin/w[![:digit:]]pefs --json disk.img",
        "/usr/sbin/w[i]pefs --json disk.img",
        "/usr/sbin/s[g]disk --print disk.img",
    ]);
}

#[test]
fn nested_command_values_normalize_program_names() {
    held(&[
        "GIT_SSH_COMMAND='/usr/sbin/wip?fs --all disk.img; true' git ls-remote ssh://example.invalid/repo",
        "rg --pre '/usr/sbin/wip?fs --all disk.img' needle file",
        "sort --compress-program='/usr/sbin/sgd?sk --zap-all disk.img' file",
        "export GIT_SSH_COMMAND='/usr/sbin/wip?fs --all disk.img; true'",
        "git -c core.sshCommand='/usr/sbin/sgd?sk --zap-all disk.img; true' ls-remote ssh://example.invalid/repo",
    ]);
    allowed(&[
        "awk \"/shutdown/\" app.log",
        "rg --pre '/usr/sbin/wip?fs --json disk.img' needle file",
        "sort --compress-program='/usr/sbin/sgd?sk --print disk.img' file",
    ]);
    asked_as_unreadable(&[
        "GIT_SSH_COMMAND='/usr/sbin/wip?fs --json disk.img; true' git ls-remote ssh://example.invalid/repo",
        "export GIT_SSH_COMMAND='/usr/sbin/wip?fs --json disk.img; true'",
        "git -c core.sshCommand='/usr/sbin/sgd?sk --print disk.img; true' ls-remote ssh://example.invalid/repo",
    ]);
}

#[test]
fn command_discovery_stays_bounded_within_a_deadline() {
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let command = format!("unknown {}", "abcdefghijklmnop ".repeat(1024));
        let found = detect(&command);
        sent.send(found).unwrap();
    });
    let found = received.recv_timeout(std::time::Duration::from_secs(5))
        .expect("command classification exceeded its watchdog");
    assert_eq!(found, None, "a linear discovery walk refused ordinary arguments");
    allowed(&["unknown alpha beta", "printf ordinary"]);
}

#[test]
fn a_long_commit_message_is_not_hard_blocked() {
    let command = format!("git commit -m '{}'", "ordinary ".repeat(300));
    assert_ne!(detect(&command).map(|found| found.tier), Some(Tier::HardBlocked), "an ordinary long commit message was hard blocked");
}

#[test]
fn a_long_here_document_is_not_hard_blocked() {
    let command = format!("cat > notes.txt <<'EOF'\n{}\nEOF", "ordinary ".repeat(2000));
    assert_ne!(detect(&command).map(|found| found.tier), Some(Tier::HardBlocked), "an ordinary long here document was hard blocked");
}

#[test]
fn the_discovery_budget_still_fails_closed_and_names_its_override() {
    let command = format!("unknown {}", "x".repeat(5 * 1024 * 1024));
    let found = detect(&command).expect("the discovery budget was not enforced");
    assert_eq!(found.tier, Tier::HardBlocked);
    let message = hard_blocked_message("oversized command", found.pattern);
    assert!(message.contains("rebel.overrides.command_discovery_limit"), "{message}");
    let mut rebel = resolute::sandbox::rebel::Rebel::new();
    rebel.activate("REBEL").unwrap();
    assert!(matches!(resolute::sandbox::catastrophic::resolve(&command, &rebel),
        resolute::sandbox::catastrophic::Outcome::Blocked { .. }));
}
