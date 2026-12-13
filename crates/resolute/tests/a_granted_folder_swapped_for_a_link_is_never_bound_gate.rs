mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use resolute::sandbox::spawn::{Access, Mount, Sandbox, ToolTree};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

fn listed_in_the_tree(tree: ToolTree, project: &Path, granted: &Path) -> std::io::Result<std::process::Output> {
    let mut command = Command::new("/bin/ls");
    command.arg(granted).current_dir(project).stdin(Stdio::null());
    // SAFETY: the closure runs between fork and exec and only enters a tree
    // whose strings were allocated before the fork.
    unsafe {
        command.pre_exec(move || tree.enter_here());
    }
    command.output()
}

#[test]
fn a_folder_granted_to_write_and_swapped_for_a_link_after_the_check_is_never_bound() {
    if !Sandbox::available() {
        enforcement::stood_down("a granted folder swapped after the check", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let fixture = Fixture::new("granted-folder-swap");
    let root = fixture.root.clone();
    let project = root.join("project");
    let scratch = root.join("scratch");
    let granted = root.join("granted");
    let elsewhere = root.join("elsewhere");
    for dir in [&project, &scratch, &granted, &elsewhere] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(granted.join("granted-marker"), "").unwrap();
    std::fs::write(elsewhere.join("elsewhere-marker"), "").unwrap();
    let declared = [Mount { approved_roots: Vec::new(), source: granted.clone(), access: Access::ReadWrite }];

    let tree = ToolTree::prepared_for(&project, &scratch, true, &declared).unwrap();
    let control = listed_in_the_tree(tree, &project, &granted).unwrap();
    let listed = String::from_utf8_lossy(&control.stdout).into_owned();
    eprintln!("unswapped: status={:?} listed={listed:?}", control.status);
    assert!(control.status.success() && listed.contains("granted-marker"), "the control: the granted folder was not bound: {}", String::from_utf8_lossy(&control.stderr));

    let tree = ToolTree::prepared_for(&project, &scratch, true, &declared).unwrap();
    std::fs::rename(&granted, root.join("granted.real")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &granted).unwrap();
    let swapped = listed_in_the_tree(tree, &project, &granted);
    let seen = swapped.as_ref().map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
    eprintln!("swapped after the check: {:?} listed={seen:?}", swapped.as_ref().map(|output| output.status));
    assert!(!seen.contains("elsewhere-marker"), "the folder the link names was bound in place of the folder that was checked");
    assert!(swapped.is_err(), "a tree whose granted folder changed after the check was entered: {swapped:?}");
}
