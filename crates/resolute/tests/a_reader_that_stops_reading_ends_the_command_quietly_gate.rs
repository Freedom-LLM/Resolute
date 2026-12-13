mod common;

use std::process::{Command, Stdio};

fn into_a_closed_pipe(args: &[&str]) -> (Option<i32>, String, Option<i32>) {
    let home = resolute::storage::scratch::root().join(format!("closed-pipe-{}-{}", std::process::id(), args.join("-")));
    let command = || {
        let mut command = Command::new(common::BIN);
        command.args(args).env("RESOLUTE_HOME", &home).env("NO_COLOR", "1").stdin(Stdio::null());
        command
    };
    let control = command().output().expect("the control runs");
    assert!(!control.stdout.is_empty() || !control.stderr.is_empty(), "the control printed nothing: {args:?}");
    let (reader, writer) = std::io::pipe().expect("a pipe");
    drop(reader);
    let out = command().stdout(writer).stderr(Stdio::piped()).output().expect("the binary runs");
    let _ = std::fs::remove_dir_all(&home);
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned(), control.status.code())
}

#[test]
fn a_command_whose_reader_has_gone_ends_without_a_panic() {
    for args in [&["help"][..], &["version"], &["config", "defaults"], &["daemon", "status"]] {
        let (code, said, control) = into_a_closed_pipe(args);
        assert!(
            !said.contains("panicked"),
            "`resolute {}` into a pipe nobody reads panicked:\n{said}",
            args.join(" ")
        );
        assert_eq!(code, control, "`resolute {}` into a pipe nobody reads: {said}", args.join(" "));
    }
}

#[test]
fn control_the_same_command_with_a_reader_prints_and_succeeds() {
    let out = Command::new(common::BIN)
        .arg("version")
        .stdin(Stdio::null())
        .output()
        .expect("the binary runs");
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("resolute "));
}
