#[path = "common/processes.rs"]
mod processes;

#[test]
fn a_page_without_a_working_link_leads_with_the_command_that_opens_the_dashboard() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let minutes = resolute::daemon::browser::LAUNCH_LINK_LIFETIME.as_secs() / 60;
    let held = processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/sign-in-help.cjs"])
            .env("RESOLUTE_LINK_MINUTES", minutes.to_string())
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the sign-in harness starts"),
    );
    let result = held.output().expect("the sign-in harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 4, "the harness passed without saying what it measured: {said}");
}
