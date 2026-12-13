use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn scratch() -> std::path::PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => std::path::PathBuf::from(chosen),
        None => resolute::storage::scratch::root(),
    }
}

#[test]
fn an_unaccepted_mcp_transport_value_is_refused_at_load_and_the_message_names_accepted_values() {
    let home = scratch().join(format!("mcp-transport-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&home);
    std::fs::write(
        home.join("config.toml"),
        "[model]\nbackend = \"custom\"\nid = \"t\"\nbase_url = \"http://127.0.0.1:1/x\"\n\
         api_key = \"test-key-that-is-long-enough\"\n\n\
         [mcp.servers.pigeon]\ntransport = \"carrierpigeon\"\nurl = \"http://127.0.0.1:2\"\n",
    )
    .expect("the config is written");

    let out = Command::new(BIN)
        .args(["mcp", "list"])
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .output()
        .expect("resolute ran");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&home);

    assert!(
        !out.status.success(),
        "the manual says a transport value that is none of the accepted ones is refused when \
         the configuration loads, but the command succeeded:\n{text}"
    );
    assert!(
        text.contains("not accepted") && text.to_lowercase().contains("accepted values"),
        "the manual says the message names the accepted values, but it did not:\n{text}"
    );
}
