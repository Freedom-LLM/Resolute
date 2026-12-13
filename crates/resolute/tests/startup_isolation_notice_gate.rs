#[path = "common/processes.rs"]
mod processes;
#[path = "common/enforcement.rs"]
mod enforcement;

#[test]
fn daemon_start_and_both_session_preparations_name_the_partial_egress() {
    if resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down(
            "the partial-egress notice",
            Some("this host gives user namespaces, so egress is fully held and the notice is not owed"),
            "this gate on a host that refuses unprivileged user namespaces",
        );
        return;
    }
    let root = resolute::storage::scratch::root().join(format!("startup-isolation-{}", std::process::id()));
    let home = root.join("home");
    let project = root.join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(home.join("config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
    let _ = resolute::sandbox::netns::session_namespaces();
    let run = resolute::cli::agent::prepare(&home, &project, None, None).unwrap();
    let daemon_session = resolute::cli::agent::prepare_for_a_daemon_session(&home, &project, None, None, None, &[], &[], false, None).unwrap();
    for notices in [run.startup_notices(), daemon_session.startup_notices()] {
        assert!(notices.iter().any(|line| line.contains("egress") && line.contains("UDP") && line.contains("not held")), "{notices:?}");
    }
    drop(run);
    drop(daemon_session);
    let stderr_path = root.join("daemon-stderr");
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_resolute"));
    command.args(["daemon", "start"]).current_dir(&project).env("RESOLUTE_HOME", &home)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&stderr_path).unwrap());
    let daemon = processes::Owned::adopt(command.spawn().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::os::unix::net::UnixStream::connect(home.join("resolute.sock")).is_err() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let stderr = std::fs::read_to_string(&stderr_path).unwrap();
    assert!(stderr.contains("egress") && stderr.contains("UDP") && stderr.contains("not held"), "{stderr}");
    drop(daemon);
    std::fs::write(home.join("config.toml"), "sandbox = false\n").unwrap();
    let control = resolute::cli::agent::prepare(&home, &project, None, None).unwrap();
    assert!(control.startup_notices().iter().any(|line| line.contains("disabled by operator")));
    assert!(!control.startup_notices().iter().any(|line| line.contains("Landlock confines")));
    drop(control);
    std::fs::remove_dir_all(root).unwrap();
}
