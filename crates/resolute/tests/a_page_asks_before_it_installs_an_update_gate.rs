#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

#[test]
fn a_prompted_page_asks_and_only_yes_installs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/update-alert.cjs"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the update alert harness starts"),
    );
    let result = held.output().expect("the update alert harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 11, "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn settings_says_a_check_that_could_not_reach_the_release_location() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let panel = std::fs::read_to_string(root.join("dashboard/src/components/SettingsPanel.tsx")).expect("the settings panel");
    assert!(panel.contains("'Updates'") && panel.contains("<SettingsUpdates"), "Settings has no Updates section to say it in");
    assert!(
        panel.contains("{active === 'Updates' ? <SettingsUpdates /> : null}"),
        "the Updates item is kept mounted while it is closed, so opening it shows what was read at the last reconnect"
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/settings-updates.cjs"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the settings updates harness starts"),
    );
    let result = held.output().expect("the settings updates harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "the harness passed without saying what it measured: {said}");
    for line in said.lines().filter_map(|line| line.strip_prefix("SENT ")) {
        resolute::daemon::protocol::ClientMessage::parse(line).unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
    println!("{said}");
}
