#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str) {
    page_case_in("dashboard/tests/elsewhere.cjs", name);
}

fn page_case_in(script: &str, name: &str) {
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
            .args(["--kill-after=2", "600", "node", script, name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the question harness starts"),
    );
    let output = held.output().expect("the question harness finishes");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
    let mut read = 0;
    for line in said.lines().filter_map(|line| line.strip_prefix("SENT ")) {
        resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("{name}: the page sent {line} and the daemon cannot read it: {why}"));
        let unread = resolute::daemon::protocol::fields_not_read(line);
        assert!(unread.is_empty(), "{name}: the page sent {line} and the daemon does not read {unread:?}");
        read += 1;
    }
    assert!(read > 0, "{name}: the page answered nothing, so nothing was held to the daemon");
    println!("{said}\n{name}: {read} answer(s) the page sent, each read by the daemon");
}

#[test]
fn the_window_that_opens_next_shows_a_question_asked_while_nothing_was_attached() {
    page_case("opened");
}

#[test]
fn a_page_asks_the_daemon_what_is_waiting_as_it_opens() {
    page_case_in("dashboard/tests/observed-state.cjs", "openwaiting");
}

#[test]
fn a_question_for_a_session_not_on_screen_raises_a_named_alert_answered_in_place_and_gone_when_resolved() {
    page_case("seen");
}

#[test]
fn on_a_phone_a_question_from_another_session_is_one_line_that_unfolds_and_leaves_the_composer_free() {
    page_case("phonebar");
}

#[test]
fn a_safety_question_in_the_banner_is_plain_and_a_destructive_one_asks_the_user_password() {
    page_case("safetyasks");
}

#[test]
fn the_banner_offers_a_grant_for_the_session_only_on_a_page_at_admin() {
    page_case("sessiongrant");
}

#[test]
fn answering_from_the_banner_opens_the_session_before_the_decision_is_sent() {
    page_case("opensfirst");
}

#[test]
fn the_banner_drops_a_question_its_session_no_longer_waits_on() {
    page_case("gone");
}

#[test]
fn the_line_that_a_sub_agent_is_asking_goes_when_it_no_longer_asks() {
    page_case("childgone");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let canvas = std::fs::read_to_string(root.join("dashboard/src/components/Canvas.tsx")).expect("the conversation view");
    assert!(
        canvas.contains("<ChildAsking ") && !canvas.contains("is asking to run {child.tool}"),
        "the conversation view draws the line that a sub-agent is asking itself, not through ChildAsking, so it is never checked again"
    );
}

#[test]
fn a_sub_agents_question_is_answered_in_place_under_its_parent() {
    page_case("childinplace");
}

#[test]
fn a_question_from_a_session_that_is_not_a_sub_agent_is_not_said_to_be_one() {
    page_case("notachild");
}

#[test]
fn the_banner_reads_the_page_level_again_when_it_changes() {
    page_case("levelafterunlock");
}

#[test]
fn the_banner_lies_over_the_stage_and_does_not_take_its_width() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let styles = std::fs::read_to_string(root.join("dashboard/src/styles.css")).expect("the page's styles");
    let rule = styles.split("\n.elsewhere {").nth(1).and_then(|rest| rest.split('}').next()).expect("the banner's rule");
    assert!(
        rule.contains("position: absolute") && rule.contains("overflow: auto"),
        "the banner is laid out as a column beside the session on screen, which it squeezes to a sliver: {rule}"
    );
}

#[test]
fn a_question_whose_frame_carries_no_confirm_field_is_offered_no_grant_for_the_session() {
    page_case("absentconfirm");
}
