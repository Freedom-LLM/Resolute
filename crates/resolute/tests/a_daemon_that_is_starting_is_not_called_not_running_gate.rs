mod common;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const STARTING: &str = r#"echo $$ > "$PIDFILE"
while :; do sleep 0.1; done
"#;

#[test]
fn a_command_that_meets_a_live_daemon_with_no_socket_yet_does_not_say_the_daemon_is_not_running() {
    let root = resolute::storage::scratch::root().join(format!("daemon-starting-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    let pidfile = root.join("home").join(resolute::storage::PID_FILE);
    let script = root.join("starting.sh");
    std::fs::write(&script, STARTING).unwrap();

    let mut daemon = common::processes::Owned::adopt(Command::new("bash")
        .arg("-c")
        .arg(format!("exec -a resolute-starting-daemon bash {}", script.display()))
        .env("PIDFILE", &pidfile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("bash runs"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while common::reads::absent_or_read(&pidfile).trim() != daemon.pid().to_string() {
        assert!(std::time::Instant::now() < deadline, "the stand-in daemon never wrote its pidfile");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let out = Command::new(BIN)
        .arg("dashboard")
        .current_dir(&root)
        .env("RESOLUTE_HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("xdg"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("resolute ran");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let pid = daemon.pid();
    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = std::fs::remove_dir_all(&root);

    eprintln!("`resolute dashboard` against a live daemon pid {pid} with no socket: {said}");
    assert!(!out.status.success(), "the control failed: a command reached a daemon with no socket: {said}");
    assert!(
        !said.contains("Daemon not running"),
        "a daemon whose process is alive, with its socket not open yet, is called not running: {said}"
    );
    assert!(said.contains(&format!("pid {pid}")) && said.contains("daemon status"), "{said}");
}
