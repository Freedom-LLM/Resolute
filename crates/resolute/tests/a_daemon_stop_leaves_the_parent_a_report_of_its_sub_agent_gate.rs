use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn a_daemon_stop_leaves_the_parent_a_report_of_its_unfinished_background_sub_agent() {
    let output = Command::new("timeout")
        .args(["--kill-after=5", "300", "python3"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("daemon_stop_fixture.py"))
        .arg(env!("CARGO_BIN_EXE_resolute"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs the daemon stop fixture");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    println!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    let start = stdout.find('{').expect("the fixture printed what it found");
    let end = stdout.rfind('}').expect("the result closes");
    let got: serde_json::Value = serde_json::from_str(&stdout[start..=end]).expect("the result is JSON");
    assert!(got.get("harness_failure").is_none(), "the fixture failed: {got}");
    assert_eq!(got["child_asked"], true, "the background sub-agent never reached its model, so the stop below measured nothing: {got}");
    assert_eq!(got["stop_code"], 0, "`resolute daemon stop` failed: {got}");
    assert!(
        got["inbox_files"].as_u64().unwrap_or(0) >= 1 && got["reports_the_child_stopped"] == true,
        "the daemon stopped while a background sub-agent was working and its parent was left \
         with no report, so the parent waits for a result that never comes: {got}"
    );
}
