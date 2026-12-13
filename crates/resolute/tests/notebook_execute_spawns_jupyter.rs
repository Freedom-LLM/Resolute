use serde_json::{Value, json};

fn planted_notebook(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("nb.ipynb");
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "cells": [
                {"cell_type": "markdown", "source": ["# Title\n"]},
                {"cell_type": "code", "execution_count": Value::Null,
                 "source": ["print(6 * 7)\n"], "outputs": []},
            ],
            "metadata": {},
            "nbformat": 4,
            "nbformat_minor": 5,
        }))
        .unwrap(),
    )
    .unwrap();
    path
}

fn plant_stub(bin: &std::path::Path, argv_log: &std::path::Path) {
    std::fs::create_dir_all(bin).unwrap();
    let stub = bin.join("jupyter");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\npwd > {log}\nprintf '%s\\n' \"$@\" >> {log}\nnotebook=\"\"\nfor a in \"$@\"; do notebook=\"$a\"; done\ncat > \"$notebook\" <<'NB'\n{body}\nNB\n",
            log = argv_log.display(),
            body = serde_json::to_string_pretty(&json!({
                "cells": [
                    {"cell_type": "markdown", "source": ["# Title\n"]},
                    {"cell_type": "code", "execution_count": 1,
                     "source": ["print(6 * 7)\n"],
                     "outputs": [{"output_type": "stream", "name": "stdout", "text": ["42\n"]}]},
                ],
                "metadata": {},
                "nbformat": 4,
                "nbformat_minor": 5,
            }))
            .unwrap()
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&stub).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&stub, perms).unwrap();
}

#[test]
fn execute_spawns_the_jupyter_on_path_and_returns_what_it_wrote() {
    let dir = resolute::storage::scratch::root()
        .join(format!("resolute-notebook-wire-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("bin");
    let argv_log = dir.join("argv.txt");
    plant_stub(&bin, &argv_log);
    planted_notebook(&dir);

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

    let args =
        json!({"path": "nb.ipynb", "action": "execute", "cell_index": 1, "kernel": "python3"});
    let out = resolute::tools::notebook::run(
        args.as_object().unwrap(),
        &dir,
        resolute::sandbox::run::Posture::default(),
        &resolute::security::egress::Allowlist::default(),
        false,
    );

    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    unsafe { std::env::set_var("PATH", empty.as_os_str()) };
    let without = resolute::tools::notebook::run(
        args.as_object().unwrap(),
        &dir,
        resolute::sandbox::run::Posture::default(),
        &resolute::security::egress::Allowlist::default(),
        false,
    );

    match restore {
        Some(path) => unsafe { std::env::set_var("PATH", path) },
        None => unsafe { std::env::remove_var("PATH") },
    }

    let without = without.expect_err("execute cannot run without jupyter on PATH");
    assert_eq!(without.message, resolute::tools::notebook::JUPYTER_ABSENT);
    assert!(
        !without.ended_by_sigsys,
        "a missing program is not a sandbox kill"
    );

    let out = out.expect("execute should have spawned the planted jupyter");
    assert_eq!(out["cell_index"], json!(1));
    assert_eq!(out["execution_count"], json!(1));
    assert_eq!(out["outputs"][0]["type"], json!("stream"));
    assert_eq!(out["outputs"][0]["text"], json!("42\n"));

    let mut recorded: Vec<String> = std::fs::read_to_string(&argv_log)
        .expect("the planted jupyter never ran, so nothing was spawned")
        .lines()
        .map(str::to_string)
        .collect();
    let ran_in = recorded.remove(0);
    assert_eq!(
        std::fs::canonicalize(&ran_in).unwrap(),
        std::fs::canonicalize(&dir).unwrap(),
        "the notebook did not run from the working directory it was given"
    );
    let argv = recorded;
    let expected = resolute::tools::notebook::nbconvert_argv(Some("python3"));
    assert!(
        argv.len() > expected.len(),
        "jupyter was spawned with {} arguments and the builder produces {}: {argv:?}",
        argv.len(),
        expected.len()
    );
    assert_eq!(
        argv[..expected.len()],
        expected[..],
        "the arguments reaching jupyter are not the ones the builder produces"
    );
    assert!(
        argv.last().unwrap().ends_with("nb.ipynb"),
        "the notebook path is not the last argument: {argv:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
