use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn home(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("no-bash-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    dir
}

fn link(dir: &Path, name: &str) {
    let found = ["/usr/bin", "/bin"].iter().map(|place| Path::new(place).join(name)).find(|path| path.is_file()).unwrap_or_else(|| panic!("this host has no {name} to link"));
    std::os::unix::fs::symlink(found, dir.join("bin").join(name)).unwrap();
}

fn shell_row(dir: &Path) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["doctor", "--json"])
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("RESOLUTE_HOME", dir.join("data"))
        .env("PATH", dir.join("bin"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    said["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["check"] == "Shell")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({"missing": String::from_utf8_lossy(&out.stdout).chars().take(400).collect::<String>()}))
}

#[test]
fn doctor_on_a_host_whose_path_holds_sh_and_no_bash_says_the_shell_is_missing() {
    let dir = home("only-sh");
    link(&dir, "sh");
    let row = shell_row(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(row["status"], "RED", "doctor does not say bash is missing on a host without it: {row}");
    assert!(row["current"].as_str().is_some_and(|said| said.contains("bash") && said.contains("Install")), "the row does not say how to get a shell: {row}");
}

#[test]
fn control_doctor_on_a_host_with_bash_on_its_path_is_green() {
    let dir = home("with-bash");
    link(&dir, "sh");
    link(&dir, "bash");
    let row = shell_row(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(row["status"], "GREEN", "{row}");
}
