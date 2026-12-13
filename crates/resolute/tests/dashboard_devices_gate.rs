#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

const ACTIONS: &[&str] = &["list", "approve", "revoke", "lockdown", "lift", "pair", "home"];

fn page_case_that_sends_nothing(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/devices.cjs", name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the devices page harness starts"),
    );
    let output = held.output().expect("the devices page harness finishes");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
    assert!(!said.lines().any(|line| line.starts_with("SENT ")), "{name}: the page sent a devices request where it should send none: {said}");
}

fn page_case(name: &str) {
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
            .args(["--kill-after=2", "600", "node", "dashboard/tests/devices.cjs", name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the devices page harness starts"),
    );
    let output = held.output().expect("the devices page harness finishes");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
    let mut read = 0;
    for line in said.lines().filter_map(|line| line.strip_prefix("SENT ")) {
        let sent: serde_json::Value = serde_json::from_str(line).expect("the page sent JSON");
        if sent.get("type").is_some() {
            resolute::daemon::protocol::ClientMessage::parse(line)
                .unwrap_or_else(|why| panic!("{name}: the page sent {line} and the daemon cannot read it: {why}"));
            let unread = resolute::daemon::protocol::fields_not_read(line);
            assert!(unread.is_empty(), "{name}: the page sent {line} and the daemon does not read {unread:?}");
            read += 1;
            continue;
        }
        let action = sent["action"].as_str().unwrap_or_default();
        assert!(ACTIONS.contains(&action), "{name}: the page sent {line}, and `{action}` is not something done to devices");
        if action == "pair" {
            let label = sent["label"].as_str().unwrap_or_default();
            assert!(
                !label.is_empty()
                    && label.chars().count() <= 80
                    && label.trim() == label
                    && !label.chars().any(|ch| ch.is_control() || resolute::cli::ui::sanitize::reorders_or_hides(ch)),
                "{name}: the page asked to pair as {label:?}, which the daemon would not keep as it was typed"
            );
        }
        if action == "approve" {
            assert!(
                sent.get("level").is_none() && sent.get("password").is_none() && !sent["code"].as_str().unwrap_or_default().is_empty(),
                "{name}: the page sent {line}; an approval carries the code alone"
            );
        }
        read += 1;
    }
    assert!(read > 0, "{name}: the page sent nothing, so nothing was held to the daemon");
    println!("{said}\n{name}: {read} call(s) the page made, each one the daemon reads");
}

#[test]
fn a_devices_last_action_is_said_in_words() {
    page_case("lastActionWords");
}

#[test]
fn a_new_device_is_approved_by_its_code_alone_typed_or_from_its_waiting_row() {
    page_case("approving");
}

#[test]
fn a_notice_the_daemon_gives_with_the_device_list_is_shown_on_the_panel() {
    page_case("migrationNotice");
}

#[test]
fn the_devices_panel_offers_no_levels_no_pins_and_no_administrator_password() {
    page_case("noLevelsNoPins");
}

#[test]
fn an_approved_device_is_listed_with_remove_and_removing_it_says_what_it_means() {
    page_case("removing");
}

#[test]
fn any_page_can_lock_down_and_the_lockdown_is_lifted_with_the_user_password() {
    page_case("lockdown");
}

#[test]
fn a_device_asking_to_pair_sends_only_its_name_and_is_told_where_it_is_approved() {
    page_case("naming");
}

#[test]
fn a_pairing_poll_the_daemon_asks_to_retry_keeps_the_pairing_waiting_and_says_why() {
    page_case("pairingThroughABusyBook");
}

#[test]
fn a_paired_device_turned_away_is_not_offered_pairing() {
    page_case_that_sends_nothing("aPairedDeviceTurnedAwayIsNotOfferedPairing");
}

#[test]
fn a_lockdown_in_force_is_said_as_the_panel_opens() {
    page_case("openLocked");
}

#[test]
fn the_home_device_is_marked_with_what_it_means_and_can_be_set_or_cleared_from_its_row() {
    page_case("home");
}

#[test]
fn a_session_is_handed_over_to_a_paired_device_and_the_page_says_its_questions_go_there() {
    page_case("handover");
}

#[test]
fn a_device_seen_on_a_new_network_is_alerted_with_lock_down_beside_it() {
    page_case("newNetwork");
}

#[test]
fn the_open_devices_panel_reads_the_list_again_so_a_new_request_is_shown() {
    page_case("listFollowsTheBook");
}

#[test]
fn a_devices_times_are_said_in_utc_as_the_rest_of_the_page_says_them() {
    page_case("timesInUtc");
}

#[test]
fn a_lift_whose_answer_carries_no_lockdown_state_is_not_said_to_have_lifted_it() {
    page_case("liftUnsaid");
}

#[test]
fn two_paired_devices_with_the_same_name_are_told_apart_in_the_hand_over_list() {
    page_case("sameNamedDevices");
}
