#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str, measured: &str) {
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
            .args(["--kill-after=2", "120", "node", "dashboard/tests/kept-on-the-page.cjs", name])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the page harness starts"),
    );
    let output = held.output().expect("the page harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{name}: {said}");
    assert!(said.contains(&format!("PASS {measured}:")), "{name} passed without saying it measured {measured}: {said}");
    println!("{said}");
}

#[test]
fn what_use_this_one_says_outlasts_the_announcement_of_its_own_write() {
    page_case("ownWriteKept", "ownwrite");
}

#[test]
fn an_announcement_that_overtakes_the_reply_to_its_own_write_is_still_the_pages_own() {
    page_case("echoBeforeReply", "raced");
}

#[test]
fn the_page_keeps_the_revision_each_of_its_own_writes_made() {
    page_case("daemonKnowsItsWrites", "daemonrecord");
}

#[test]
fn what_is_typed_before_any_session_goes_to_the_session_new_session_starts() {
    page_case("draftCarried", "draft");
}

#[test]
fn what_is_typed_before_any_session_does_not_go_into_a_session_opened_instead() {
    page_case("draftNotLeaked", "draftleak");
}

#[test]
fn a_start_the_daemon_answers_without_naming_a_session_says_so() {
    page_case("unnamedStart", "unnamedstart");
}
