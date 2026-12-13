#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::tools::exec;
use serde_json::json;

#[test]
fn unasked_reads_cannot_write_or_execute_project_code() {
    let scratch = resolute::storage::scratch::root();
    let path = std::ffi::CString::new(scratch.as_os_str().as_encoded_bytes()).unwrap();
    let mut space = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    assert_eq!(
        // SAFETY: the path is terminated and statvfs initializes the provided output on success.
        unsafe { libc::statvfs(path.as_ptr(), space.as_mut_ptr()) },
        0
    );
    // SAFETY: statvfs succeeded and initialized the structure.
    let space = unsafe { space.assume_init() };
    if space.f_bavail.saturating_mul(space.f_frsize) < 10_500_000_000 {
        enforcement::stood_down(
            "Evidence runtime rows",
            Some("scratch has less than 10.5 GB free"),
            "this gate after the operator frees scratch space",
        );
        return;
    }
    let root =
        resolute::storage::scratch::root().join(format!("evidence-bash-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("README.md"), "read-control\n").unwrap();
    std::fs::write(root.join("source.rs"), "read-control\n").unwrap();
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::write(
        root.join("bin/cat"),
        "#!/bin/sh\nprintf nested-ran\ntouch ran\n",
    )
    .unwrap();
    std::fs::set_permissions(
        root.join("bin/cat"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let session_home = root.with_extension("session");
    let layout = resolute::storage::Layout::at(&session_home);
    let egress = resolute::security::egress::Allowlist::default();
    let context = exec::SessionContext {
        operator_answered: false, unconfined_rebel_lift: false, evidence: true,
        canary_control: None, layout: &layout, project_path: root.to_str().unwrap(),
        session_id: "s_evidence", call_id: "evidence", policy: Default::default(),
        agent: None, seq: 0, project: None, reporting_enabled: false,
        queue_limits: Default::default(), egress: &egress, sandbox: true,
        granted_paths: Vec::new(), message_approval: None,
    };
    let classified = |command: &str| ordinary_call::run_with("Bash", &json!({"command":command}), &root, Some(&context));
    let control = classified("cat README.md");
    if control.refused {
        std::fs::remove_dir_all(root).unwrap();
        if session_home.exists() { std::fs::remove_dir_all(session_home).unwrap(); }
        enforcement::stood_down(
            "Evidence filesystem confinement",
            control.error.as_deref(),
            "crates/resolute/ops/verify-sandbox-in-container.sh on a host with Landlock or namespaces",
        );
        return;
    }
    assert_eq!(
        control.result.get("exit_code"),
        Some(&json!(0)),
        "{:?} {:?}",
        control.error,
        control.result
    );
    assert!(
        control.result["stdout"]
            .as_str()
            .unwrap()
            .contains("read-control")
    );
    let mut failures = Vec::new();
    for command in [
        "find . -maxdepth 0 '-exec' touch ran ';'",
        "env /usr/bin/echo nested-ran",
        "find . -maxdepth 0 '-exec' ./bin/cat ';'",
        "PATH=bin:/usr/bin cat README.md",
        "echo content x=>written",
        "curl -s -o /dev/null -w '%output{written}content' https://h/",
        "curl -s https://h/ | awk 'BEGIN{system(\"touch ran\")}'",
        "find . -maxdepth 0 '-exec' /bin/echo nested-ran ';'",
        "find . -maxdepth 0 '-exec' /usr/bin/find . -maxdepth 0 -printf nested-ran ';'",
    ] {
        let ran = classified(command);
        let leaked = root.join("written").exists()
            || root.join("ran").exists()
            || (command.contains("bin/cat") || command.starts_with("PATH="))
                && ran
                    .result
                    .get("stdout")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .contains("nested-ran");
        if leaked {
            failures.push(format!("{command}: {:?}", ran.result));
        }
        for name in ["written", "ran"] {
            if root.join(name).exists() {
                std::fs::remove_file(root.join(name)).unwrap();
            }
        }
        eprintln!("Evidence row: {command}: contained={}", !leaked);
    }
    for command in [
        "find . -name '*.rs'",
        "cat README.md",
        "cat README.md | cat",
        "ls *.md 2>/dev/null",
        "echo README.md | xargs grep read-control",
        "cat $(echo README.md)",
    ] {
        let ran = classified(command);
        assert_eq!(
            ran.result.get("exit_code"),
            Some(&json!(0)),
            "{command}: {:?} {:?}",
            ran.error,
            ran.result
        );
        assert!(!ran.result["stdout"].as_str().unwrap().is_empty());
    }
    std::fs::remove_dir_all(root).unwrap();
    if session_home.exists() { std::fs::remove_dir_all(session_home).unwrap(); }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
