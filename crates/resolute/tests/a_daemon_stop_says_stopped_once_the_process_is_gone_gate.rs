mod common;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const LINGERS: &str = r#"
import fcntl, os, signal, sys, time
held = open(os.environ["STARTLOCK"], "a")
fcntl.flock(held, fcntl.LOCK_EX)
def lingers(*_):
    os.remove(os.environ["PIDFILE"])
    time.sleep(3)
    sys.exit(0)
signal.signal(signal.SIGTERM, lingers)
with open(os.environ["PIDFILE"], "w") as pidfile:
    pidfile.write(f"{os.getpid()}\n")
while True:
    time.sleep(0.1)
"#;

fn running(pid: u32) -> bool {
    common::reads::a_process_file(std::path::Path::new(&format!("/proc/{pid}/stat")))
        .map(|stat| String::from_utf8_lossy(&stat).to_string())
        .and_then(|stat| stat.rsplit_once(") ").and_then(|(_, rest)| rest.chars().next()))
        .is_some_and(|state| !matches!(state, 'Z' | 'X'))
}

#[test]
fn a_daemon_that_removes_its_pidfile_before_it_exits_is_not_called_stopped_while_it_runs() {
    let root = resolute::storage::scratch::root().join(format!("daemon-stop-lingers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    let pidfile = root.join("home").join(resolute::storage::PID_FILE);
    let script = root.join("lingers.py");
    std::fs::write(&script, LINGERS).unwrap();

    let mut daemon = common::processes::Owned::adopt(Command::new("bash")
        .arg("-c")
        .arg(format!("exec -a resolute-lingering-daemon python3 {}", script.display()))
        .env("PIDFILE", &pidfile)
        .env("STARTLOCK", resolute::daemon::pidfile::start_lock_path(&pidfile))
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

    let started = std::time::Instant::now();
    let out = Command::new(BIN)
        .args(["daemon", "stop"])
        .current_dir(&root)
        .env("RESOLUTE_HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("xdg"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("resolute ran");
    let took = started.elapsed();
    let still_running = running(daemon.pid());
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = std::fs::remove_dir_all(&root);

    eprintln!("`resolute daemon stop` took {took:?} against a stand-in that exits 3s after its pidfile goes: {said}");
    assert!(out.status.success(), "{said}");
    assert!(said.contains("stopped"), "{said}");
    assert!(
        !still_running,
        "`resolute daemon stop` said the daemon stopped while its process was still running: {said}"
    );
}
