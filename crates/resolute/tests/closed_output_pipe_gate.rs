use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

#[test]
fn usage_refusals_and_reports_keep_their_exit_when_the_output_pipe_is_closed() {
    let root = resolute::storage::scratch::root().join(format!("closed-output-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for args in [vec!["--help"], vec!["version"], vec!["project", "close"], vec!["unknown-command"], vec!["session", "list"]] {
        let command = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
            command.args(&args).env("RESOLUTE_HOME", &root).current_dir(&root);
            command
        };
        let control = command().output().unwrap();
        assert!(!control.stdout.is_empty() || !control.stderr.is_empty(), "the control produced no output: {args:?}");
        let (reader, writer) = UnixStream::pair().unwrap();
        drop(reader);
        let descriptor: OwnedFd = writer.into();
        let output = command().stdout(Stdio::from(descriptor)).stderr(Stdio::piped()).output().unwrap();
        assert_eq!(output.status.code(), control.status.code(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!error.contains("panicked") && !error.contains("RefCell"), "{args:?}: {error}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_refusal_on_closed_stderr_reaches_stdout_and_both_closed_still_fail_quietly() {
    let root = resolute::storage::scratch::root().join(format!("closed-error-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for args in [["project", "close"], ["session", "list"]] {
        let command = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
            command.args(args).env("RESOLUTE_HOME", &root).current_dir(&root);
            command
        };
        let control = command().output().unwrap();
        assert!(!control.status.success());
        assert!(!control.stderr.is_empty());
        let closed = || {
            let (reader, writer) = UnixStream::pair().unwrap();
            drop(reader);
            Stdio::from(OwnedFd::from(writer))
        };
        let output = command().stderr(closed()).stdout(Stdio::piped()).output().unwrap();
        assert_eq!(output.status.code(), control.status.code());
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains(String::from_utf8_lossy(&control.stderr).trim()), "refusal lost: {text}");
        assert!(!text.contains("panicked") && !text.contains("RefCell"), "{text}");
        let status = command().stderr(closed()).stdout(closed()).status().unwrap();
        assert_eq!(status.code(), control.status.code(), "both closed must retain an orderly refusal exit");
    }
    std::fs::remove_dir_all(root).unwrap();
}
