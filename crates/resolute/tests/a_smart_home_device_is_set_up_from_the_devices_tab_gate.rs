#[path = "common/processes.rs"]
mod processes;

#[test]
fn a_smart_home_device_is_set_up_from_the_devices_tab() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let types = serde_json::to_string(resolute::daemon::smart_devices::TYPES).expect("the types as JSON");
    let security = serde_json::to_string(resolute::daemon::smart_devices::SECURITY).expect("the levels as JSON");
    let held = processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/smart-home.cjs"])
            .env("RESOLUTE_SMART_TYPES", types)
            .env("RESOLUTE_SMART_SECURITY", security)
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the smart home harness starts"),
    );
    let result = held.output().expect("the smart home harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 2, "the harness passed without saying what it measured: {said}");
}
