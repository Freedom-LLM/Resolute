#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(level: &str, kind: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    assert!(root.join("dashboard/src").is_dir(), "the page source is required");
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/admin-deletes.cjs", level, kind])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the record deletion page harness starts"),
    );
    let output = held.output().expect("the record deletion page harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{level} {kind}: {said}");
    assert!(said.contains(&format!("PASS {level} {kind}")), "the page harness measured no {level} {kind} control: {said}");
    println!("{said}");
}

#[test]
fn a_page_at_read_has_no_enabled_record_delete_control() {
    for kind in ["prompts", "categories", "notes", "events", "automations", "sessions"] {
        page_case("read", kind);
    }
}

#[test]
fn a_page_at_write_has_no_enabled_record_delete_control() {
    for kind in ["prompts", "categories", "notes", "events", "automations", "sessions"] {
        page_case("write", kind);
    }
}

#[test]
fn a_page_at_admin_can_reach_each_record_delete_control() {
    for kind in ["prompts", "categories", "notes", "events", "automations", "sessions"] {
        page_case("admin", kind);
    }
}
