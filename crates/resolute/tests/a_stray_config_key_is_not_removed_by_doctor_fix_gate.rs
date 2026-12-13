use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn scratch() -> std::path::PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => std::path::PathBuf::from(chosen),
        None => resolute::storage::scratch::root(),
    }
}

#[test]
fn doctor_fix_leaves_a_stray_config_key_in_place_and_claims_no_removal() {
    let home = scratch().join(format!("doctor-fix-stray-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&home);
    let config = home.join("config.toml");
    std::fs::write(
        &config,
        "[model]\nbackend = \"custom\"\nid = \"t\"\nbase_url = \"http://127.0.0.1:1/x\"\n\
         api_key = \"test-key-that-is-long-enough\"\nbogus_unknown_key = \"x\"\n",
    )
    .expect("the config is written");
    let before = std::fs::read(&config).expect("the config reads");

    let out = Command::new(BIN)
        .args(["doctor", "--fix"])
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .output()
        .expect("resolute ran");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let after = std::fs::read(&config).expect("the config still reads");
    let key_present = String::from_utf8_lossy(&after).contains("bogus_unknown_key");
    let _ = std::fs::remove_dir_all(&home);

    assert!(
        before == after,
        "--fix must not rewrite the operator's config file, but the file \
         changed after `doctor --fix`"
    );
    assert!(
        key_present,
        "the stray key was removed from the file, which --fix is not allowed to do"
    );
    assert!(
        !text.contains("[fixed] Config valid"),
        "`doctor --fix` reported the Config valid check as fixed, but it did nothing to the \
         config:\n{text}"
    );
    assert!(
        !text.contains("keys are removed") && !text.contains("removed by"),
        "`doctor --fix` claims a removal it does not perform:\n{text}"
    );
    assert!(
        text.contains("ignored and not in force"),
        "`doctor --fix` must say what actually happens to an unknown key - that it is ignored \
         and not in force - rather than promising a removal:\n{text}"
    );
}
