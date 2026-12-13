#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str) -> String {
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
            .args(["--kill-after=2", "120", "node", "dashboard/tests/platform-cards.cjs", name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the platform cards harness starts"),
    );
    let output = held.output().expect("the platform cards harness finishes");
    let said = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
    println!("{said}");
    said
}

#[test]
fn each_platform_has_its_own_card_with_its_tokens_its_state_and_who_answers_it() {
    page_case("cards");
}

#[test]
fn the_shared_lists_are_edited_once_and_saved_as_lists() {
    page_case("listsave");
}

#[test]
fn the_list_the_page_sends_is_one_the_daemon_reads() {
    let said = page_case("listsave");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    assert_eq!(asked.len(), 2, "the page did not report the two list saves it sent: {said}");
    for line in asked {
        resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
}

#[test]
fn the_own_agent_is_first_and_nothing_offers_a_second_while_multi_agent_is_off() {
    page_case("ownagent");
}

#[test]
fn the_own_agent_has_a_chat_card_with_its_switch_limits_and_spend() {
    let said = page_case("ownchat");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    assert_eq!(asked.len(), 2, "the page did not report the chat switch and the limit save it sent: {said}");
    for line in asked {
        resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
}

#[test]
fn a_stored_token_is_drawn_masked_and_a_saved_one_leaves_its_field_empty() {
    page_case("storedtoken");
}

#[test]
fn a_list_edit_not_yet_saved_survives_the_page_reaching_the_daemon_again() {
    let said = page_case("reconnect");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    assert_eq!(asked.len(), 1, "the page did not report the one list save it sent after the reconnect: {said}");
    for line in asked {
        resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
}

#[test]
fn a_list_changed_elsewhere_while_the_page_edited_it_is_refused_once_then_overwritten() {
    let said = page_case("listelsewhere");
    assert!(said.contains("PASS listelsewhere:"), "{said}");
}

#[test]
fn a_connected_card_pairs_the_operators_own_chat_with_a_request_the_daemon_reads() {
    let said = page_case("pairchat");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    for kind in ["\"platform.pair\"", "\"platform.pair.status\"", "\"platform.unpair\""] {
        assert!(asked.iter().any(|line| line.contains(kind)), "the page did not report a {kind} request it sent: {said}");
    }
    for line in asked {
        let message = resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
        assert_eq!(resolute::daemon::levels::level_needed(&message), resolute::daemon::levels::Level::Admin, "the page offers {line} on an Admin card and the daemon asks a different level for it");
    }
}

#[test]
fn a_bot_with_its_tokens_stored_offers_pairing_before_any_chat_is_allowed() {
    let said = page_case("pairbeforeconnect");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    assert_eq!(asked.len(), 1, "the page did not report the pairing request it sent: {said}");
    resolute::daemon::protocol::ClientMessage::parse(asked[0])
        .unwrap_or_else(|why| panic!("the page sent {} and the daemon cannot read it: {why}", asked[0]));
}

fn default_listed_for(listing: &str, key: &str) -> Option<String> {
    let line = listing.lines().find(|line| line.split_whitespace().next() == Some(key))?;
    let mut words = line.split_whitespace().skip(1);
    (words.next() == Some("=")).then(|| words.next().unwrap_or_default().to_string())
}

#[test]
fn the_owner_chat_approvals_switch_saves_a_key_the_daemon_declares_on_by_default() {
    let said = page_case("ownerapprovals");
    let asked: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("SENT ")).collect();
    assert_eq!(asked.len(), 2, "the page did not report the off and on saves it sent: {said}");
    for line in asked {
        resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
    let listing = resolute::config::schema::declared_listing();
    let control = default_listed_for(&listing, "platforms.group_chats_read_memory");
    assert_eq!(control.as_deref(), Some("false"), "the control failed: the listing reader cannot see a platforms key's default");
    let key = "platforms.owner_chat_approvals";
    assert!(
        matches!(resolute::config::schema::declared_type(key), Some(resolute::config::schema::Ty::Bool)),
        "the Settings switch saves `{key}` but the daemon does not declare it as a true/false key, so the save is refused. \
         The runtime patch for approvals in the owner's paired chat declares it in config/schema.rs PLATFORMS; land it with this switch."
    );
    assert_eq!(default_listed_for(&listing, key).as_deref(), Some("true"), "`{key}` is not on by default, and the switch reads an unset key as on");
}
