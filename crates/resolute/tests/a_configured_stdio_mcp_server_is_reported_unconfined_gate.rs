use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

#[test]
fn doctor_says_a_configured_stdio_server_runs_unconfined_without_blame() {
    let home = resolute::storage::scratch::root().join(format!(
        "doctor-configured-mcp-confinement-{}-{}",
        std::process::id(),
        resolute::session::live::new_id()
    ));
    std::fs::create_dir_all(&home).expect("create configuration home");
    std::fs::write(
        home.join("config.toml"),
        "[mcp.servers.local]\ncommand = \"server-that-does-not-run-during-doctor\"\nauto_connect = false\n",
    )
    .expect("write configured server");

    let output = Command::new(BIN)
        .arg("doctor")
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .output()
        .expect("run doctor");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let words = said.split_whitespace().collect::<Vec<_>>().join(" ");

    assert!(words.contains("Configured server confinement"), "{said}");
    assert!(words.contains("run unconfined"), "{said}");
    assert!(words.contains("no confined form is currently offered"), "{said}");
    assert!(!words.contains("you installed it unconfined"), "{said}");
    let _ = std::fs::remove_dir_all(home);
}
