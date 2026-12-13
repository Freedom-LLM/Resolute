#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(file: &str, name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2).expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "120", "node", &format!("dashboard/tests/{file}"), name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the page harness starts"),
    );
    let output = held.output().expect("the page harness finishes");
    let said = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.success(), "{file} {name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{file} {name} finished without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn the_notice_says_whether_the_daemon_restarts_soon_waits_for_a_turn_or_is_restarting() {
    page_case("restart-notice.cjs", "states");
}

#[test]
fn a_daemon_that_plans_no_restart_keeps_the_plain_notice() {
    page_case("restart-notice.cjs", "olddaemon");
}

#[test]
fn the_connection_light_says_restarting_rather_than_disconnected() {
    page_case("restart-notice.cjs", "light");
}

#[test]
fn the_page_reconnects_within_moments_of_a_restart_and_clears_its_notices() {
    page_case("observed-state.cjs", "restartreconnect");
}

#[test]
fn a_restart_that_failed_is_said_with_its_reason_and_the_light_stops_saying_restarting() {
    page_case("restart-notice.cjs", "failedrestart");
}

#[test]
fn the_mcp_slot_count_says_the_daemon_restarts_for_it() {
    page_case("restart-notice.cjs", "mcpslots");
}

#[test]
fn settings_drawn_again_after_the_lock_screen_reopens_on_the_section_that_was_open() {
    page_case("restart-notice.cjs", "sectionafterlock");
}

#[test]
fn unsaved_edits_while_a_restart_is_coming_are_said_to_be_lost_when_it_comes() {
    page_case("restart-notice.cjs", "unsavedbeforerestart");
}
