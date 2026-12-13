use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HANDS_OVER: &str = r#"
import os, socket, sys
path, binary = sys.argv[1], sys.argv[2]
listening = socket.socket(socket.AF_UNIX)
listening.bind(path)
listening.listen(16)
os.dup2(listening.fileno(), 3)
os.set_inheritable(3, True)
os.execvp("sh", ["sh", "-c", 'export LISTEN_FDS=1 LISTEN_PID=$$; exec "$0" daemon start', binary])
"#;

fn scratch(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("activated-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    std::fs::create_dir_all(dir.join("unit")).unwrap();
    std::fs::write(dir.join("home/config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
    dir
}

fn activated(home: &Path, listening_at: &Path) -> Child {
    Command::new("python3")
        .args(["-c", HANDS_OVER])
        .arg(listening_at)
        .arg(env!("CARGO_BIN_EXE_resolute"))
        .env("RESOLUTE_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 hands a listening socket to the daemon")
}

fn status(home: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["--json", "daemon", "status"])
        .env("RESOLUTE_HOME", home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn settled(child: &mut Child, home: &Path) -> (Option<i32>, String, String) {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(exit) = child.try_wait().unwrap() {
            let out = child.wait_with_output_after(exit.code());
            return out;
        }
        let said = status(home);
        if said.contains("\"state\":\"running\"") || Instant::now() > until {
            return (None, said, String::new());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

trait AfterExit {
    fn wait_with_output_after(&mut self, code: Option<i32>) -> (Option<i32>, String, String);
}

impl AfterExit for Child {
    fn wait_with_output_after(&mut self, code: Option<i32>) -> (Option<i32>, String, String) {
        use std::io::Read;
        let mut out = String::new();
        let mut err = String::new();
        if let Some(stdout) = self.stdout.as_mut() {
            let _ = stdout.read_to_string(&mut out);
        }
        if let Some(stderr) = self.stderr.as_mut() {
            let _ = stderr.read_to_string(&mut err);
        }
        (Some(code.unwrap_or(-1)), out, err)
    }
}

fn stop(mut child: Child, home: &Path) {
    let _ = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "stop"])
        .env("RESOLUTE_HOME", home)
        .stdin(Stdio::null())
        .output();
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn control_a_socket_handed_over_where_the_home_is_serves_every_command() {
    let dir = scratch("where");
    let home = dir.join("home");
    let mut child = activated(&home, &home.join("resolute.sock"));
    let (exit, said, _) = settled(&mut child, &home);
    stop(child, &home);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(exit, None, "the control failed: a daemon handed its own socket did not stay up");
    assert!(said.contains("\"state\":\"running\""), "the control failed: a command could not reach a daemon handed its own socket: {said}");
}

#[test]
fn a_socket_handed_over_somewhere_no_command_connects_is_refused_and_named() {
    let dir = scratch("elsewhere");
    let home = dir.join("home");
    let elsewhere = dir.join("unit/resolute.sock");
    let mut child = activated(&home, &elsewhere);
    let (exit, said, err) = settled(&mut child, &home);
    stop(child, &home);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        exit.is_some_and(|code| code != 0),
        "a daemon handed a socket at {} ran there, where no command connects (they connect to {}): {said}",
        elsewhere.display(),
        home.join("resolute.sock").display()
    );
    assert!(
        err.contains(&elsewhere.display().to_string()) && err.contains(&home.join("resolute.sock").display().to_string()),
        "the refusal does not name where the socket was and where every command connects: {err}"
    );
}
