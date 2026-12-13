use serde_json::{Value, json};

#[test]
fn a_self_signaling_jupyter_records_an_unconfirmed_sigsys_death() {
    let dir = resolute::storage::scratch::root()
        .join(format!("resolute-notebook-sigsys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();

    let stub = bin.join("jupyter");
    std::fs::write(&stub, "#!/bin/sh\nkill -s SYS $$\n").unwrap();
    let mut perms = std::fs::metadata(&stub).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&stub, perms).unwrap();

    std::fs::write(
        dir.join("nb.ipynb"),
        serde_json::to_string_pretty(&json!({
            "cells": [{"cell_type": "code", "execution_count": Value::Null,
                       "source": ["pass\n"], "outputs": []}],
            "metadata": {},
            "nbformat": 4,
            "nbformat_minor": 5,
        }))
        .unwrap(),
    )
    .unwrap();

    let restore = std::env::var_os("PATH");
    let widened = format!(
        "{}:{}",
        bin.display(),
        restore
            .clone()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    );
    unsafe { std::env::set_var("PATH", &widened) };

    let outcome = ordinary_call::run(
        "Notebook",
        &json!({"path": "nb.ipynb", "action": "execute", "cell_index": 0}),
        &dir,
    );

    match restore {
        Some(path) => unsafe { std::env::set_var("PATH", path) },
        None => unsafe { std::env::remove_var("PATH") },
    }

    assert!(!outcome.success, "a killed jupyter reported success");
    assert!(
        outcome.ended_by_sigsys,
        "the observed SIGSYS did not reach the operator-choice path: {:?}",
        outcome.error
    );
    assert!(
        outcome
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("SIGSYS") && outcome.error.as_deref().unwrap_or_default().contains("not confirmed"),
        "{:?}",
        outcome.error
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
