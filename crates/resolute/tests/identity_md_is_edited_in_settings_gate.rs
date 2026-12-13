#[path = "common/processes.rs"]
mod processes;

#[test]
fn identity_md_is_edited_in_settings_as_plain_text() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/identity.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the identity harness starts"),
    );
    let result = held.output().expect("the identity harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "the harness passed without saying what it measured: {said}");
}
