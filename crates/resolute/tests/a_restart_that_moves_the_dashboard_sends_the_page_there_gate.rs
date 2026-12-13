mod common;

#[test]
fn a_restart_that_moves_the_dashboard_sends_the_page_to_its_new_address() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    assert!(root.join("dashboard/node_modules/typescript").is_dir(), "dashboard/node_modules/typescript is not there, and the page harness compiles the page with it. crates/resolute/ops/build-dashboard.sh installs what the page needs.");
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/restart-moves.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the restart-moves harness starts"),
    );
    let result = held.output().expect("the restart-moves harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 2, "the harness passed without saying what it measured: {said}");
    println!("{said}");
}
