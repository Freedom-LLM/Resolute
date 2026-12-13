use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn home(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("in-the-way-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("project")).unwrap();
    std::fs::write(dir.join("data/config.toml"), "[daemon]\nshutdown_grace_secs = 0\n").unwrap();
    dir
}

fn resolute(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(dir.join("project"))
        .env("HOME", dir)
        .env("RESOLUTE_HOME", dir.join("data"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let _ = Command::new(BIN).args(["daemon", "stop"]).current_dir(dir.join("project")).env("HOME", dir).env("RESOLUTE_HOME", dir.join("data")).stdin(Stdio::null()).output();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn a_daemon_start_that_meets_a_file_in_place_of_tool_lifetimes_says_what_to_do() {
    let dir = home("lifetimes");
    std::fs::write(dir.join("data/tool-lifetimes"), "x").unwrap();
    let said = resolute(&dir, &["daemon", "start"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(said.contains("tool-lifetimes") && said.contains("move it aside"), "the daemon start says only the operating system's words: {said}");
}

#[test]
fn a_first_run_that_meets_a_file_in_place_of_a_data_home_folder_says_what_to_do() {
    let dir = home("first-run");
    std::fs::write(dir.join("data/agents"), "x").unwrap();
    let said = resolute(&dir, &["daemon", "start"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(said.contains("agents") && said.contains("move it aside"), "the first run says only the operating system's words: {said}");
}

#[test]
fn doctor_names_what_to_do_about_a_file_in_place_of_tool_lifetimes() {
    let dir = home("doctor");
    std::fs::write(dir.join("data/tool-lifetimes"), "x").unwrap();
    let said = resolute(&dir, &["doctor", "--json"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(said.contains("tool recovery records could not be listed") && said.contains("move it aside"), "doctor names tool-lifetimes with no repair: {said}");
}

#[test]
fn control_a_clean_home_starts_and_says_no_repair() {
    let dir = home("clean");
    let said = resolute(&dir, &["doctor", "--json"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!said.contains("move it aside"), "{said}");
}
