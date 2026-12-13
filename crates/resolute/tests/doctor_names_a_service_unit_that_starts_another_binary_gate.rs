use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn home(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("doctor-unit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/systemd/user")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    dir
}

fn unit_row(dir: &Path, starts: Option<&str>) -> serde_json::Value {
    if let Some(binary) = starts {
        std::fs::write(
            dir.join("config/systemd/user/resolute.service"),
            format!("[Unit]\nDescription=Resolute\n\n[Service]\nType=exec\nExecStart={binary} daemon start\n"),
        )
        .unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["doctor", "--json"])
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("RESOLUTE_HOME", dir.join("data"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|err| panic!("the control failed: doctor --json is not JSON ({err}): {}", String::from_utf8_lossy(&out.stdout)));
    said["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["check"] == "Service unit")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

#[test]
fn a_user_unit_that_starts_a_binary_that_is_not_there_is_a_red_doctor_row() {
    let dir = home("gone");
    let row = unit_row(&dir, Some("/usr/bin/resolute-removed-by-its-package"));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(row["status"], "RED", "doctor says nothing of a systemd user unit that starts a binary that is not there: {row}");
    assert!(
        row["current"].as_str().is_some_and(|said| said.contains("/usr/bin/resolute-removed-by-its-package") && said.contains("resolute setup systemd")),
        "the row does not name the binary the unit starts and how to write one that starts this binary: {row}"
    );
}

#[test]
fn a_user_unit_that_starts_another_copy_is_a_red_doctor_row() {
    let dir = home("other");
    let other = dir.join("an-older-copy/resolute");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_resolute"), &other).unwrap();
    let row = unit_row(&dir, Some(&other.display().to_string()));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(row["status"], "RED", "doctor says nothing of a systemd user unit that starts another copy of resolute than the one asked: {row}");
    assert!(row["current"].as_str().is_some_and(|said| said.contains(&other.display().to_string())), "{row}");
}

#[test]
fn control_a_user_unit_that_starts_this_binary_is_green_and_no_unit_is_not_a_fault() {
    let dir = home("this");
    let none = unit_row(&dir, None);
    let this = unit_row(&dir, Some(env!("CARGO_BIN_EXE_resolute")));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(this["status"], "GREEN", "a unit that starts this very binary is not green: {this}");
    assert_ne!(none["status"], "RED", "having no systemd user unit is called a fault: {none}");
}

fn process_row(dir: &Path, binary: &Path) -> serde_json::Value {
    let out = Command::new(binary)
        .args(["doctor", "--json"])
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("RESOLUTE_HOME", dir.join("data"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    said["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["check"] == "Process running")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

#[test]
fn a_daemon_running_a_binary_that_was_since_removed_is_not_reported_as_simply_running() {
    let dir = home("replaced");
    std::fs::write(dir.join("data/config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
    let copy = dir.join("old/resolute");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_resolute"), &copy).unwrap();
    let start = || {
        Command::new(&copy)
            .args(["daemon", "start"])
            .env("HOME", &dir)
            .env("RESOLUTE_HOME", dir.join("data"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let mut started = start();
    for _ in 0..40 {
        match &started {
            Err(busy) if busy.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(50));
                started = start();
            }
            _ => break,
        }
    }
    let mut daemon = started.expect(
        "the copied binary did not start; a sibling test's fork holding the copy open for \
         writing returns ETXTBSY, and two seconds of retries did not outlast it",
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !dir.join("data/resolute.sock").exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let before = process_row(&dir, Path::new(env!("CARGO_BIN_EXE_resolute")));
    std::fs::remove_file(&copy).unwrap();
    let after = process_row(&dir, Path::new(env!("CARGO_BIN_EXE_resolute")));
    let _ = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["daemon", "stop"])
        .env("RESOLUTE_HOME", dir.join("data"))
        .stdin(Stdio::null())
        .output();
    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let named_as_another_build = before["status"] == "YELLOW" && before["current"].as_str().is_some_and(|said| said.contains("not this binary") && !said.contains("no longer on disk"));
    assert!(before["status"] == "GREEN" || named_as_another_build, "the control failed: a daemon running from a binary still on disk is called missing or broken: {before}");
    assert_ne!(after["status"], "GREEN", "doctor calls a daemon running a binary that is no longer on disk simply running: {after}");
    assert!(
        after["current"].as_str().is_some_and(|said| said.contains(&copy.display().to_string()) && said.contains("resolute daemon start")),
        "the row does not name the binary that is gone and how to run the one on disk: {after}"
    );
}
