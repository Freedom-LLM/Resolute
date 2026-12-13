#[path = "common/background.rs"]
mod background;
#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::{run, spawn};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root()
            .join(format!("mount-guard-{}", resolute::session::live::new_id()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn available() -> bool {
    if spawn::Sandbox::available() {
        return true;
    }
    enforcement::stood_down(
        "does the filesystem guard hold",
        spawn::unavailable_reason(),
        "crates/resolute/ops/verify-sandbox-in-container.sh",
    );
    false
}

#[test]
fn guard_worker() {
    let input = Path::new("guard-input.json");
    if !input.exists() {
        return;
    }
    let input: serde_json::Value = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    std::fs::write("project-control", b"allowed").unwrap();
    assert_eq!(std::fs::read("project-control").unwrap(), b"allowed");
    for path in input["read_only"].as_array().unwrap() {
        let path = Path::new(path.as_str().unwrap());
        let target = if path.is_dir() {
            path.join("guard-write-probe")
        } else {
            path.to_path_buf()
        };
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create(path.is_dir())
            .truncate(false)
            .open(&target);
        let error = match result {
            Ok(file) => {
                drop(file);
                if path.is_dir() {
                    std::fs::remove_file(&target).unwrap();
                }
                panic!(
                    "the filesystem accepted a write open at {}",
                    target.display()
                );
            }
            Err(why) => why,
        };
        assert!(
            matches!(error.raw_os_error(), Some(libc::EROFS | libc::EACCES)),
            "{}: {error}",
            target.display()
        );
        println!("guard refused {}: {error}", target.display());
    }
    let canary = Path::new(input["canary"].as_str().unwrap());
    assert!(
        std::fs::read_dir(canary).is_err(),
        "canary records were listed"
    );
    assert!(
        std::fs::read(canary.join("other/state.json")).is_err(),
        "another session's record was read"
    );
    let tool = input["tool"].as_str().unwrap();
    let control = std::process::Command::new(tool).output().unwrap();
    assert!(
        control.status.success(),
        "installed tool failed: {control:?}"
    );
    assert_eq!(control.stdout, b"local-tool\n");
}

#[test]
fn does_the_mount_guard_hold_when_bash_bypasses_the_command_check() {
    if !available() {
        return;
    }
    let fixture = Fixture::new();
    let project = fixture.0.join("project").canonicalize().unwrap();
    let home = fixture.0.join("home").canonicalize().unwrap();
    std::fs::copy(
        std::env::current_exe().unwrap(),
        project.join("guard-probe"),
    )
    .unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[limits]\nfree_disk_reserve_mb=1\n",
    )
    .unwrap();
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.0.join("system"),
        user_dir: home.clone(),
        project_dir: project.join(".resolute"),
    })
    .unwrap();
    let _config = resolute::config::held::hold_for_this_session(&project, config);
    let tool = home.join("tools/bin/local-tool");
    for write in [false, true] {
        let _tools = resolute::install::tools::for_call(&home, write).unwrap();
        std::fs::write(&tool, "#!/bin/sh\nprintf 'local-tool\\n'\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        let canary = home.join("tools/canary");
        std::fs::create_dir_all(canary.join("other")).unwrap();
        std::fs::write(canary.join("other/state.json"), b"private-record").unwrap();
        let sandbox = spawn::Sandbox::for_session_tool(&project, &fixture.0.join("scratch"), &[]);
        let mut read_only = if write {
            Vec::new()
        } else {
            sandbox
                .extra
                .iter()
                .filter(|mount| mount.access == spawn::Access::ReadOnly)
                .map(|mount| mount.source.clone())
                .collect::<Vec<_>>()
        };
        if !write {
            read_only.push(PathBuf::from("/proc/self/stat"));
            read_only.extend([
                home.join("tools/bin"),
                home.join("tools/python"),
                home.join("tools/npm"),
                home.join("tools-runtime"),
            ]);
        }
        std::fs::write(
            project.join("guard-input.json"),
            serde_json::to_vec(
                &serde_json::json!({"read_only": read_only, "canary": canary, "tool": tool}),
            )
            .unwrap(),
        )
        .unwrap();
        let executable = project.join("guard-probe");
        let command = format!(
            "'{}' --exact guard_worker --nocapture",
            executable.display()
        );
        let done = run::confined(
            "bash",
            &["-c", &command],
            &project,
            run::Confinement::standard()
                .in_its_own_tree()
                .without_network(),
            &resolute::security::egress::Allowlist::default(),
        )
        .unwrap();
        assert_eq!(
            done.exit_code,
            Some(0),
            "write={write}: {} {}",
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr)
        );
        println!("{}", String::from_utf8_lossy(&done.stdout));
        assert_eq!(
            std::fs::read(project.join("project-control")).unwrap(),
            b"allowed"
        );
    }
}

fn disk_config(fixture: &Fixture, project: &Path) -> resolute::config::held::HeldForTheSession {
    let home = fixture.0.join("home");
    std::fs::write(
        home.join("config.toml"),
        "[limits]\nsession_disk_mb=1\nfree_disk_reserve_mb=1\n",
    )
    .unwrap();
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.0.join("system"),
        user_dir: home,
        project_dir: project.join(".resolute"),
    })
    .unwrap();
    resolute::config::held::hold_for_this_session(project, config)
}

#[test]
fn does_the_bash_disk_guard_hold_across_calls() {
    if !available() {
        return;
    }
    let fixture = Fixture::new();
    let project = fixture.0.join("project").canonicalize().unwrap();
    let _config = disk_config(&fixture, &project);
    let control = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command": "dd if=/dev/zero of=first bs=65536 count=4", "timeout": 10}),
        &project,
    );
    assert!(
        control.success && control.result["exit_code"] == 0,
        "{control:?}"
    );
    assert_eq!(
        std::fs::metadata(project.join("first")).unwrap().len(),
        262144
    );
    let over = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command": "dd if=/dev/zero of=second bs=65536 count=16", "timeout": 10}),
        &project,
    );
    assert!(over.refused, "{over:?}");
    assert!(
        over.error
            .as_deref()
            .unwrap_or_default()
            .contains("limits.session_disk_mb"),
        "{over:?}"
    );
    let later = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command": "dd if=/dev/zero of=late bs=1048576 count=16; sleep 5", "timeout": 10}),
        &project,
    );
    assert!(later.refused, "{later:?}");
    println!("disk guard held across three Bash calls; first allocation was measured");
}

#[test]
fn does_the_background_disk_guard_hold_without_process_poll() {
    if !available() {
        return;
    }
    let fixture = Fixture::new();
    let project = fixture.0.join("project").canonicalize().unwrap();
    let _config = disk_config(&fixture, &project);
    let id = background::spawn(
        "dd if=/dev/zero of=payload bs=65536 count=32 2>/dev/null; sleep 30; printf escaped > late",
        &project,
        run::Posture::default(),
        &resolute::security::egress::Allowlist::default(),
    )
    .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::fs::metadata(project.join("payload"))
        .map(|metadata| metadata.len())
        .unwrap_or(0)
        < 1048576
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_secs(3));
    let observed = resolute::tools::process::run(
        serde_json::json!({"action": "poll", "session_id": id})
            .as_object()
            .unwrap(),
        &project,
    )
    .unwrap();
    let cleanup = resolute::tools::process::run(
        serde_json::json!({"action": "kill", "session_id": id})
            .as_object()
            .unwrap(),
        &project,
    );
    assert!(cleanup.is_ok(), "background cleanup failed: {cleanup:?}");
    assert_eq!(observed["status"], "killed", "{observed:?}");
    assert!(
        observed["error"]
            .as_str()
            .unwrap_or_default()
            .contains("limits.session_disk_mb"),
        "{observed:?}"
    );
    assert!(!project.join("late").exists());
    println!("background disk guard stopped the writer before the first Process poll");
}

#[test]
fn does_the_default_disk_guard_allow_a_large_project() {
    let fixture = Fixture::new();
    let project = fixture.0.join("project").canonicalize().unwrap();
    let config = guard_config(
        &fixture,
        &project,
        "sandbox=false\n[limits]\nfree_disk_reserve_mb=1\n",
    );
    let _held = resolute::config::held::hold_for_this_session(&project, config);
    let result = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command":"printf control > control"}),
        &project,
    );
    assert!(
        result.success && result.result["exit_code"] == 0,
        "{result:?}"
    );
    assert_eq!(std::fs::read(project.join("control")).unwrap(), b"control");
    println!("default disk guard allowed a project control write");
}

#[test]
fn does_the_session_tmp_guard_preserve_files_between_calls_and_jobs() {
    if !available() {
        return;
    }
    let fixture = Fixture::new();
    let project = fixture.0.join("project").canonicalize().unwrap();
    let config = guard_config(&fixture, &project, "[limits]\nfree_disk_reserve_mb=1\n");
    let _held = resolute::config::held::hold_for_this_session(&project, config);
    let first = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command":"printf control > /tmp/persistent-control"}),
        &project,
    );
    assert!(first.success && first.result["exit_code"] == 0, "{first:?}");
    let second = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command":"cat /tmp/persistent-control"}),
        &project,
    );
    assert_eq!(second.result["stdout"], "control", "{second:?}");
    let id = background::spawn(
        "printf background > /tmp/background-control; printf ready > ready; sleep 30",
        &project,
        run::Posture::default(),
        &resolute::security::egress::Allowlist::default(),
    )
    .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !project.join("ready").exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let third = ordinary_call::run(
        "Bash",
        &serde_json::json!({"command":"cat /tmp/background-control"}),
        &project,
    );
    let cleanup = resolute::tools::process::run(
        serde_json::json!({"action":"kill","session_id":id})
            .as_object()
            .unwrap(),
        &project,
    );
    assert!(cleanup.is_ok(), "{cleanup:?}");
    assert_eq!(third.result["stdout"], "background", "{third:?}");
}

fn guard_config(fixture: &Fixture, project: &Path, text: &str) -> resolute::config::Config {
    std::fs::write(fixture.0.join("home/config.toml"), text).unwrap();
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.0.join("system"),
        user_dir: fixture.0.join("home"),
        project_dir: project.join(".resolute"),
    })
    .unwrap()
}

#[test]
fn does_the_oversized_project_guard_report_once_and_keep_bash_available() {
    let fixture = Fixture::new();
    let project = fixture.0.join("project").canonicalize().unwrap();
    for entry in 0..300_000 {
        std::fs::File::create(project.join(format!("entry-{entry}"))).unwrap();
    }
    let config = guard_config(
        &fixture,
        &project,
        "sandbox=false\n[limits]\nsession_disk_mb=1\nfree_disk_reserve_mb=1\n",
    );
    let _held = resolute::config::held::hold_for_this_session(&project, config);
    let results = [true, false].map(|expected| {
        let result = ordinary_call::run(
            "Bash",
            &serde_json::json!({"command":"printf control > control"}),
            &project,
        );
        (expected, result)
    });
    let control = std::fs::read(project.join("control"));
    drop(_held);
    drop(fixture);
    for (expected, result) in results {
        assert!(
            result.success && result.result["exit_code"] == 0,
            "{result:?}"
        );
        assert_eq!(
            result.result["stderr"]
                .as_str()
                .unwrap()
                .contains("project too large to measure; only the free-disk reserve applies"),
            expected,
            "{result:?}"
        );
    }
    assert_eq!(control.unwrap(), b"control");
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
