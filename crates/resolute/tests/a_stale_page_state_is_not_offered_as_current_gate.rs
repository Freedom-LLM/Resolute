#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(case: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        Command::new("timeout").args(["--kill-after=2", "120", "node", "dashboard/tests/stale-state.cjs", case])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the stale state page harness starts"),
    );
    let output = held.output().expect("the stale state page harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{case}: {said}");
    assert!(said.contains(&format!("PASS {case}:")), "the page harness measured no {case} state: {said}");
    println!("{said}");
}

#[test]
fn a_failed_device_list_disables_last_known_controls_and_recovers() { page_case("deviceFailure"); }

#[test]
fn a_confirmed_revoke_removes_its_row_before_a_failed_reread() { page_case("deviceRevoke"); }

#[test]
fn an_older_list_cannot_reintroduce_a_revoked_device() { page_case("deviceLateRead"); }

#[test]
fn an_initial_permission_check_does_not_offer_an_unconfirmed_answer() { page_case("askPending"); }

#[test]
fn a_failed_permission_check_is_visible_and_stops_old_answers() { page_case("askFailure"); }

#[test]
fn a_failed_child_check_does_not_claim_a_current_wait() { page_case("childFailure"); }

#[test]
fn a_failed_device_book_still_allows_emergency_lockdown_and_revoke() { page_case("deviceEmergency"); }

#[test]
fn lockdown_does_not_need_an_initial_successful_device_read() { page_case("deviceInitialEmergency"); }

#[test]
fn a_periodic_permission_recheck_keeps_its_confirmed_answer_available() { page_case("askRecheck"); }
