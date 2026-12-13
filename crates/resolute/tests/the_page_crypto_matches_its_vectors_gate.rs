#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(script: &str, case: &str, measured: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        Command::new("timeout").args(["--kill-after=2", "120", "node", script, case])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the page harness starts"),
    );
    let output = held.output().expect("the page harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{case}: {said}");
    assert!(said.contains(measured), "the page harness measured no {case} behavior: {said}");
    println!("{said}");
}

#[test]
fn the_page_hashes_and_signs_as_the_published_vectors_say() {
    page_case("dashboard/tests/crypto.cjs", "vectors", "PASS vectors");
}

#[test]
fn the_page_hashes_and_signs_random_inputs_as_node_does() {
    page_case("dashboard/tests/crypto.cjs", "againstNode", "PASS againstNode");
}

#[test]
fn a_package_manager_version_change_reloads_without_an_updater_outcome() {
    page_case("dashboard/tests/update-version.cjs", "version", "PASS a changed daemon version reloads once");
}
