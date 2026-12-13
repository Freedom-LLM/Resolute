use std::path::{Path, PathBuf};

use resolute::sandbox::run::{Confinement, Posture, confined};

const PROBE: &str = "unshare -U true; echo rc=$?";

fn scratch(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("master-switch-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a working directory");
    dir
}

fn operator_says(root: &Path, sandbox: Option<bool>) {
    let path = root.join("config.toml");
    match sandbox {
        Some(value) => {
            std::fs::write(&path, format!("sandbox = {value}\n")).expect("an operator config")
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn project_says(dir: &Path, sandbox: bool) {
    let held = dir.join(".resolute");
    std::fs::create_dir_all(&held).expect("a project directory");
    std::fs::write(held.join("config.toml"), format!("sandbox = {sandbox}\n"))
        .expect("a project config");
}

fn probe(dir: &Path) -> String {
    let done = ordinary_call::run("Bash", &serde_json::json!({ "command": PROBE }), dir);
    let Some(said) = done.result.get("stdout").and_then(serde_json::Value::as_str) else {
        panic!(
            "the probe did not run, so nothing read out of it says anything about \
             the switch. What the tool answered: {:#?}",
            done.result
        );
    };
    said.trim().to_string()
}

#[test]
fn the_master_switch_is_the_operators_and_a_cloned_project_cannot_reach_it() {
    let home = scratch("operator-home");
    let work = scratch("work");
    let previous = std::env::var_os("RESOLUTE_HOME");
    // SAFETY: this is the only test in this binary, so no other thread is
    // reading the environment while it is being set.
    unsafe { std::env::set_var("RESOLUTE_HOME", &home) };

    operator_says(&home, None);
    assert_eq!(
        probe(&work),
        format!("rc={}", 128 + libc::SIGSYS),
        "the default must sandbox: `unshare` succeeded with no configuration at all"
    );

    operator_says(&home, Some(true));
    assert_eq!(probe(&work), format!("rc={}", 128 + libc::SIGSYS), "`sandbox = true` must kill unshare with SIGSYS");

    operator_says(&home, Some(false));
    assert_eq!(
        probe(&work),
        "rc=0",
        "`sandbox = false` is the master switch for tool sandboxing and the daemon \
         announces that tools execute directly on the host, so the blacklisted call \
         has to succeed"
    );

    let done = confined(
        "/bin/sh",
        &["-c", "sleep 30"],
        &work,
        Confinement::standard()
            .for_posture(Posture::for_cwd(&work))
            .with_wall_time(1),
        &resolute::security::egress::Allowlist::default(),
    )
    .expect("the deadline probe must spawn");
    assert!(
        done.timed_out,
        "turning the sandbox off must not remove the tool deadline"
    );

    operator_says(&home, Some(true));
    project_says(&work, false);
    assert_eq!(
        probe(&work),
        format!("rc={}", 128 + libc::SIGSYS),
        "a `.resolute/config.toml` that arrived with a repository turned the syscall \
         filter off for every tool the session runs in it"
    );

    operator_says(&home, None);
    assert_eq!(
        probe(&work),
        format!("rc={}", 128 + libc::SIGSYS),
        "with the operator saying nothing, a project's own `sandbox = false` still \
         decided the filter"
    );

    operator_says(&home, Some(false));
    assert!(
        resolute::tools::exec::sandboxed_for(Some(true), &work),
        "a session that started confined lost its filter because the operator's \
         file changed under it"
    );
    operator_says(&home, Some(true));
    assert!(
        !resolute::tools::exec::sandboxed_for(Some(false), &work),
        "a session that started unconfined was confined anyway because the \
         operator's file changed under it"
    );
    operator_says(&home, Some(false));
    assert!(
        !resolute::tools::exec::sandboxed_for(None, &work),
        "control: with nothing behind the call the operator's own file is what \
         decides, and it is not being read"
    );

    // SAFETY: the same single-test argument as above.
    unsafe {
        match previous {
            Some(value) => std::env::set_var("RESOLUTE_HOME", value),
            None => std::env::remove_var("RESOLUTE_HOME"),
        }
    }
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
