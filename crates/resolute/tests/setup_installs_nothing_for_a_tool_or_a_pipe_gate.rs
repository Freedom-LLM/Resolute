mod common;

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

fn a_path_whose_sudo_only_leaves_a_mark(fixture: &common::Fixture) -> (std::path::PathBuf, std::path::PathBuf) {
    let bin = fixture.project().join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mark = fixture.project().join("sudo-ran");
    let sudo = bin.join("sudo");
    std::fs::write(&sudo, format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n", mark.display())).unwrap();
    std::fs::set_permissions(&sudo, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).unwrap();
    (bin, mark)
}

fn setup_programs(fixture: &common::Fixture, bin: &std::path::Path, owner: Option<&str>) -> String {
    let mut command = Command::new(common::BIN);
    command
        .args(["setup", "programs"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env("PATH", bin)
        .env_remove(resolute::sandbox::kill::PROCESS_OWNER)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(owner) = owner {
        command.env(resolute::sandbox::kill::PROCESS_OWNER, owner);
    }
    let held = common::processes::Owned::adopt(command.spawn().expect("the binary did not run"));
    let out = held.typed_output(&"y\n".repeat(12)).expect("the binary did not finish");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn piped_yes_answers_from_a_tool_or_a_pipe_run_no_install_command_and_print_the_commands() {
    for owner in [Some("s_tool_session"), None] {
        let fixture = common::Fixture::new(if owner.is_some() { "setup-programs-tool" } else { "setup-programs-pipe" });
        let (bin, mark) = a_path_whose_sudo_only_leaves_a_mark(&fixture);
        let said = setup_programs(&fixture, &bin, owner);
        assert!(!mark.exists(), "piped answers ran an install command ({:?}): {said}", common::reads::absent_or_read(&mark));
        match owner {
            Some(_) => assert!(said.contains("tool sandbox") || said.contains("RESOLUTE_TOOL_OWNER"), "a tool running setup is not told it is refused: {said}"),
            None => assert!(said.contains("sudo apt install") && said.contains("--answers-on-stdin"), "the control failed: nothing on this PATH is missing, or the commands and the way to answer from a pipe were not printed: {said}"),
        }
        assert!(!said.contains("Run it now?"), "an install offer was put to a pipe: {said}");
    }
    let held = common::Fixture::new("setup-attended-root");
    resolute::storage::Layout::this_process_runs_on(&held.home());
    let refused = resolute::setup::attended(false, false, None).expect_err("a pipe was taken for an operator");
    assert_eq!(refused, resolute::setup::NOT_AN_OPERATOR_AT_A_TERMINAL, "a pipe was refused for another reason");
    let tool = resolute::setup::attended(true, true, Some(std::ffi::OsStr::new("s_1"))).expect_err("a tool's own terminal was taken for an operator");
    assert_eq!(tool, resolute::setup::RUN_BY_A_TOOL, "a tool was refused for another reason");
    assert!(resolute::setup::attended(true, false, None).is_ok() && resolute::setup::attended(false, true, None).is_ok(), "the control failed: an operator at a terminal is refused");
}
