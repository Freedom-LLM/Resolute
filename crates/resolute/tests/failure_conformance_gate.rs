use std::collections::BTreeSet;
use std::process::Command;

#[test]
fn conformance_ratchet_rejects_new_resolved_and_unmeasured_cells() {
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ops/conformance-detector-tests.py");
    let output = Command::new("python3")
        .arg("-B")
        .arg(script)
        .output()
        .expect("install Python 3 to verify the failure detector and ratchet");
    assert!(
        output.status.success(),
        "failure detector or ratchet control failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn every_declared_command_reports_failures_consistently() {
    let mut commands = BTreeSet::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands {
            commands.insert((*command).to_string());
        }
    }
    for line in resolute::cli::help_cmd::COMMANDS.lines() {
        for clause in line.trim_start_matches("usage: ").split(" | ") {
            if let Some(rest) = clause.trim().strip_prefix("resolute ")
                && let Some(verb) = rest.split_whitespace().next()
                && verb.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            {
                commands.insert(verb.to_string());
            }
        }
    }
    let surface = serde_json::json!({
        "commands": commands,
        "subcommands": resolute::cli::SUBCOMMANDS,
    });
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ops/failure-conformance.py");
    let output = Command::new("python3")
        .arg(script)
        .arg("--binary")
        .arg(
            std::env::var("RESOLUTE_CONFORMANCE_BINARY")
                .unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string()),
        )
        .arg("--surface")
        .arg(surface.to_string())
        .output()
        .expect("could not start failure conformance; install Python 3 and run this gate again");
    println!("{}", String::from_utf8_lossy(&output.stdout));
    eprintln!("{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let failing_cases = stdout
        .lines()
        .filter(|line| line.starts_with("NEW ") || line.starts_with("STALE "))
        .collect::<Vec<_>>()
        .join("\n");
    let evidence = stdout.lines().find_map(|line| line.strip_prefix("EVIDENCE_ROOT ")).map(|root| std::path::PathBuf::from(root.trim()));
    if output.status.success() {
        let evidence = evidence.expect("the conformance run did not say where it kept its evidence, so whether it cleaned up is not known");
        assert!(!evidence.exists(), "a passing conformance run left its evidence at {}, about 90 MB each run", evidence.display());
    }
    assert!(
        output.status.success(),
        "failure conformance ratchet failed; correct new disagreements or remove resolved entries:\n{}\nstderr: {}",
        if failing_cases.is_empty() {
            stdout.as_ref()
        } else {
            &failing_cases
        },
        String::from_utf8_lossy(&output.stderr)
    );
}
