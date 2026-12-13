#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(script: &str, case: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        Command::new("timeout").args(["--kill-after=2", "600", "node", script, case])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the restored page harness starts"),
    );
    let output = held.output().expect("the restored page harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{case}: {said}");
    assert!(said.contains(&format!("PASS {case}")), "the page harness measured no {case} behavior: {said}");
    println!("{said}");
}

#[test]
fn a_stream_after_live_renewal_uses_the_replacement_page() {
    page_case("dashboard/tests/page-return.cjs", "stream");
}

#[test]
fn a_launch_page_that_said_farewell_cannot_renew() {
    page_case("dashboard/tests/page-return.cjs", "renew");
}

#[test]
fn a_persisted_page_reopens_and_releases_its_lifecycle_handlers() {
    page_case("dashboard/tests/observed-state.cjs", "restoredpage");
}

#[test]
fn an_exchange_answered_after_pagehide_opens_no_stale_stream() {
    page_case("dashboard/tests/observed-state.cjs", "hiddenexchange");
}

#[test]
fn concurrent_renewals_share_one_exchange_and_bye_withdraws_the_spare() {
    page_case("dashboard/tests/page-renewal.cjs", "renewal");
}

#[test]
fn a_paired_device_releases_its_slot_before_signing_in_again() {
    page_case("dashboard/tests/page-renewal.cjs", "device");
}

#[test]
fn a_page_reloaded_without_its_sign_in_is_told_the_reload_dropped_it() {
    page_case("dashboard/tests/page-renewal.cjs", "reloaded");
}

#[test]
fn a_launch_page_keeps_a_sign_in_key_so_a_reload_signs_in_by_itself() {
    page_case("dashboard/tests/page-renewal.cjs", "enrolled");
}

#[test]
fn a_launch_link_a_terminal_broke_across_lines_still_signs_in() {
    page_case("dashboard/tests/launch-link-pasted.cjs", "pasted");
}
