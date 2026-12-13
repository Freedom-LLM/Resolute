#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str) {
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
            .args(["--kill-after=2", "120", "node", "dashboard/tests/saved-or-shown.cjs", name])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the page harness starts"),
    );
    let result = held.output().expect("the page harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn run_it_now_is_offered_only_when_the_automation_on_screen_is_the_saved_one() {
    page_case("runsthesaved");
}

#[test]
fn back_up_now_follows_the_saved_settings_and_says_why_it_is_held_back() {
    page_case("backsupthesaved");
}

#[test]
fn browser_storage_refusals_name_the_user_repair_and_preserve_other_data() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2).expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(compiler.is_dir(), "{} is not there. crates/resolute/ops/build-dashboard.sh installs what the page harness needs.", compiler.display());
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/refusal-storage-repair.cjs"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().expect("the storage refusal harness starts"),
    );
    let result = held.output().expect("the storage refusal harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("storage refusal names a repair without assuming that no site data exists"), "the harness finished without saying what it measured: {said}");
    println!("{said}");
}
