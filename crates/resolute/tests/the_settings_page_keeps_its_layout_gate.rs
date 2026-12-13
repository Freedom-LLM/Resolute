#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let child = processes::Owned::adopt(Command::new("timeout").args(["--kill-after=2", "120", "node", "dashboard/tests/settings-layout.cjs", name]).current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let output = child.output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains("PASS"), "{name} measured nothing: {said}");
    println!("{said}");
}

#[test]
fn settings_does_not_repeat_its_own_name_above_its_only_section_list() { page_case("settingsnamedonce"); }

#[test]
fn every_settings_section_keeps_the_form_column() { page_case("formcolumn"); }

#[test]
fn skill_notes_and_faults_with_the_same_words_keep_distinct_keys() { page_case("skillkeys"); }
