mod common;

use common::{BIN, Fixture};

fn run_as_a_tool(fixture: &Fixture, args: &[&str]) -> std::process::Output {
    std::process::Command::new(BIN)
        .args(args)
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("RESOLUTE_TOOL_OWNER", "s_tool_sandbox_fixture")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary ran")
}

#[test]
fn a_command_run_by_a_tool_that_sees_only_a_stand_in_home_says_so_instead_of_answering() {
    let fixture = Fixture::new("cli-in-sandbox");
    let _ = std::fs::remove_file(fixture.home().join("config.toml"));
    let shadow = run_as_a_tool(&fixture, &["sessions"]);
    let said = String::from_utf8_lossy(&shadow.stderr).to_string();
    assert!(!shadow.status.success() && said.contains("tool sandbox") && said.contains("own shell"), "a command that sees only the sandbox answered as if it saw the installation: {said}{}", String::from_utf8_lossy(&shadow.stdout));
    let manual = run_as_a_tool(&fixture, &["manual", "rebel"]);
    assert!(manual.status.success() && String::from_utf8_lossy(&manual.stdout).to_lowercase().contains("rebel"), "the manual does not answer inside the sandbox: {}", String::from_utf8_lossy(&manual.stderr));
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/\"\napi_key = \"test-key\"\n");
    let real = run_as_a_tool(&fixture, &["sessions"]);
    assert!(!String::from_utf8_lossy(&real.stderr).contains("tool sandbox"), "the control failed: a tool that sees the real installation is turned away: {}", String::from_utf8_lossy(&real.stderr));
}
