#[test]
fn configured_stdio_servers_are_plainly_unconfined_by_policy_in_manual_and_doctor() {
    let manual = include_str!("../docs/manual.md");
    let home = resolute::storage::scratch::root().join(format!("configured-mcp-policy-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[mcp.servers.local]\ncommand = 'server-that-does-not-run-during-doctor'\nauto_connect = false\n").unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_resolute")).arg("doctor")
        .env("RESOLUTE_HOME", &home).env("NO_COLOR", "1").output().unwrap();
    let output = String::from_utf8_lossy(&result.stdout).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(output.contains("configured hooks also run unconfined"), "{output}");
    assert!(output.contains("run unconfined by operator policy"), "{output}\n{}", String::from_utf8_lossy(&result.stderr));
    std::fs::write(home.join("config.toml"), "").unwrap();
    let control = std::process::Command::new(env!("CARGO_BIN_EXE_resolute")).arg("doctor")
        .env("RESOLUTE_HOME", &home).env("NO_COLOR", "1").output().unwrap();
    assert!(String::from_utf8_lossy(&control.stdout).contains("no configured stdio servers"));
    std::fs::remove_dir_all(home).unwrap();
    assert!(manual.contains("MCP stdio servers declared in config.toml run unconfined"));
    assert!(manual.contains("by operator policy."));
    assert!(manual.contains("Configured MCP servers and configured hooks run unconfined with the operator's own access by operator policy."));
}
