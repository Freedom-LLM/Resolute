#[path = "common/terminal.rs"]
mod operator_terminal;

use std::path::PathBuf;
use resolute::mcp::{listen::Control, provider::Settings};
use serde_json::json;

#[path = "common/processes.rs"]
mod process_guard;

#[path = "common/mcp.rs"]
mod mcp_client;

struct Fixture {
    root: PathBuf,
    control: Control,
}

impl Fixture {
    fn new(config: &str) -> Self {
        let root = resolute::storage::scratch::root().join(format!("mcp-plain-consent-{}", resolute::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), config).unwrap();
        let layout = resolute::storage::Layout::at(&root);
        let config = resolute::config::load_for_the_daemon(&root).unwrap();
        let mut settings = Settings::from_config(&config, &layout);
        settings.unix_socket = root.join("mcp.sock");
        let control = Control::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), layout, settings, resolute::storage::perms::Policy::default());
        Self { root, control }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.control.stop();
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn plain_network_access_needs_the_owners_fresh_warning_confirmation() {
    let fixture = Fixture::new("[mcp_server]\ntransports = [\"unix\"]\n");
    assert_eq!(fixture.control.network_control("list", "").unwrap()["plain_enabled"], false);
    assert!(fixture.control.network_control("plain_confirm", "invented").is_err());
    let warning = fixture.control.network_control("plain_warning", "").unwrap();
    let text = warning["warning"].as_str().unwrap();
    assert!(text.contains("unencrypted") && text.contains("anyone") && text.contains("token"), "{warning}");
    let nonce = warning["nonce"].as_str().unwrap();
    assert_eq!(warning["confirmation_required"], true);
    assert!(fixture.control.network_control("plain_confirm", "wrong").is_err());
    assert!(fixture.control.network_control("plain_confirm", nonce).is_err(), "a failed confirmation left the nonce reusable");
    let fresh = fixture.control.network_control("plain_warning", "").unwrap();
    let nonce = fresh["nonce"].as_str().unwrap();
    fixture.control.network_control("plain_confirm", nonce).unwrap();
    assert_eq!(fixture.control.network_control("list", "").unwrap()["plain_enabled"], true);
    assert!(fixture.control.network_control("plain_confirm", nonce).is_err(), "a confirmation nonce was replayed");
    fixture.control.network_control("plain_disable", "").unwrap();
    assert_eq!(fixture.control.network_control("list", "").unwrap()["plain_enabled"], false);
}

#[test]
fn a_config_flag_without_warning_consent_cannot_enable_plain_network_access() {
    let fixture = Fixture::new("[mcp_server]\ntransports = [\"sse\"]\nallow_plain = true\n");
    let state = fixture.control.network_control("list", "").unwrap();
    assert_eq!(state["plain_requested"], true);
    assert_eq!(state["plain_enabled"], false);
    assert!(fixture.control.network_control("enable", "").is_err(), "a hand-edited flag opened the network door without consent or encryption");
}

#[test]
fn the_scalar_editor_directs_plain_access_to_the_warning_control() {
    let fixture = Fixture::new("[mcp_server]\n");
    let refused = resolute::daemon::settings::write(&fixture.root.join("config.toml"), "mcp_server.allow_plain", "true").unwrap_err().told();
    assert!(refused.contains("warning") && refused.contains("The manual explains"), "{refused}");
}

#[test]
fn disabling_plain_stops_the_current_server_and_withdraws_saved_consent() {
    let fixture = Fixture::new("[mcp_server]\ntransports = [\"unix\"]\n");
    let warning = fixture.control.network_control("plain_warning", "").unwrap();
    fixture.control.network_control("plain_confirm", warning["nonce"].as_str().unwrap()).unwrap();
    fixture.control.start().unwrap();
    assert_eq!(fixture.control.status()["running"], true);
    fixture.control.network_control("plain_disable", "").unwrap();
    assert_eq!(fixture.control.status()["running"], false);
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(fixture.root.join("mcp/admission.json")).unwrap()).unwrap();
    assert_eq!(saved["plain_consent"], false);
}

#[test]
fn every_connection_list_marks_a_plain_transport() {
    let rows = [json!({"client_id":1,"transport":"sse","trust":"monitor","plain":true,"encrypted":false})];
    let printed = resolute::cli::mcp_cmd::render_clients(&rows);
    assert!(printed.contains("plain"), "the CLI omitted the unencrypted transport: {printed}");
}

#[test]
fn encryption_and_plain_settings_are_declared_for_the_owner() {
    let fixture = Fixture::new("[mcp_server]\nallow_plain = false\ncertificate_file = \"certificate.der\"\nidentity_file = \"identity.der\"\n");
    let config = resolute::config::load_for_the_daemon(&fixture.root).unwrap();
    for key in ["mcp_server.allow_plain", "mcp_server.certificate_file", "mcp_server.identity_file"] {
        assert!(config.get(key).is_some(), "{key} was dropped from the owner configuration");
    }
}

#[test]
fn the_cli_shows_the_warning_and_changes_plain_access_only_after_yes() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let fixture = Fixture::new("[daemon]\nshutdown_grace_secs = 1\n[mcp_server]\ntransports = [\"unix\"]\n");
    let daemon = process_guard::Owned::adopt(Command::new(env!("CARGO_BIN_EXE_resolute")).args(["daemon", "start"]).env("RESOLUTE_HOME", &fixture.root).current_dir(&fixture.root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(15);
    while !fixture.root.join("resolute.sock").exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    assert!(fixture.root.join("resolute.sock").exists(), "the fixture daemon did not start");
    for (input, expected) in [("no\n", false), ("yes\n", true)] {
        let mut command = process_guard::Owned::adopt(Command::new(env!("CARGO_BIN_EXE_resolute")).args(["mcp", "server", "network", "plain", "on"]).env("RESOLUTE_HOME", &fixture.root).current_dir(&fixture.root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
        command.take_stdin().unwrap().write_all(input.as_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while command.try_wait().unwrap().is_none() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        if command.try_wait().unwrap().is_none() { command.kill().unwrap(); panic!("the consent command did not finish within its fixture bound"); }
        let output = command.output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), expected, "{error}");
        assert!(error.contains("unencrypted") && error.contains("anyone") && error.contains("Type yes"), "{error}");
        assert_eq!(fixture.control.network_control("list", "").unwrap()["plain_enabled"], expected);
    }
    daemon.stop();
}

#[test]
fn a_revocation_still_reaches_the_live_daemon_when_its_place_cannot_be_released() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let fixture = Fixture::new("[daemon]\nshutdown_grace_secs = 1\n[mcp_server]\nenabled = true\n");
    let layout = resolute::storage::Layout::at(&fixture.root);
    let (token, secret) = resolute::mcp::tokens::Store::load(resolute::mcp::tokens::store_path(&layout)).generate(resolute::mcp::server::ClientTrust::Monitor, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
    let daemon = process_guard::Owned::adopt(Command::new(env!("CARGO_BIN_EXE_resolute")).args(["daemon", "start"]).env("RESOLUTE_HOME", &fixture.root).current_dir(&fixture.root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(15);
    while !fixture.root.join("mcp.sock").exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    assert!(fixture.root.join("mcp.sock").exists(), "the fixture MCP server did not start");
    let mut client = mcp_client::Client::connect_waiting(&fixture.root.join("mcp.sock"), Duration::from_secs(2));
    assert!(client.authenticate(&secret, "device").get("result").is_some());
    std::fs::write(fixture.root.join("mcp/admission.json"), json!({"reservations":[token.id],"strikes":{},"blocked":{}}).to_string()).unwrap();
    std::fs::set_permissions(fixture.root.join("mcp/admission.json"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let (_leader, follower) = operator_terminal::a_terminal();
    let mut command = process_guard::Owned::adopt(Command::new(env!("CARGO_BIN_EXE_resolute")).args(["mcp", "server", "token", "revoke", &token.id]).env("RESOLUTE_HOME", &fixture.root).current_dir(&fixture.root).stdin(Stdio::from(follower)).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(15);
    while command.try_wait().unwrap().is_none() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    if command.try_wait().unwrap().is_none() { command.kill().unwrap(); panic!("the revocation command did not finish within its fixture bound"); }
    let output = command.output().unwrap();
    assert!(!output.status.success(), "failure to release a place was reported as complete success");
    assert!(String::from_utf8_lossy(&output.stderr).contains("reserved place"));
    let request = json!({"jsonrpc":"2.0","id":99,"method":"tools/list","params":{}}).to_string() + "\n";
    if client.write.write_all(request.as_bytes()).is_ok() {
        let answer = client.answer_or_closed(99);
        assert!(answer.as_ref().is_none_or(|answer| answer.get("result").is_none()), "the old live token retained its authority after disk revocation: {answer:?}");
    }
    daemon.stop();
}

#[test]
fn scalar_plain_off_withdraws_consent_before_a_hand_edited_flag_can_reuse_it() {
    let fixture = Fixture::new("[mcp_server]\ntransports = [\"unix\"]\n");
    let warning = fixture.control.network_control("plain_warning", "").unwrap();
    fixture.control.network_control("plain_confirm", warning["nonce"].as_str().unwrap()).unwrap();
    resolute::daemon::settings::write(&fixture.root.join("config.toml"), "mcp_server.allow_plain", "false").unwrap();
    resolute::config::edit::set(&fixture.root.join("config.toml"), "mcp_server.allow_plain", resolute::config::edit::Setting::Bool(true)).unwrap();
    assert_eq!(fixture.control.network_control("list", "").unwrap()["plain_enabled"], false, "the old warning consent enabled a later plain flag without a new decision");
}

#[test]
fn starting_with_plain_off_withdraws_a_previous_hand_edited_consent() {
    let fixture = Fixture::new("[mcp_server]\ntransports = [\"unix\"]\n");
    let warning = fixture.control.network_control("plain_warning", "").unwrap();
    fixture.control.network_control("plain_confirm", warning["nonce"].as_str().unwrap()).unwrap();
    resolute::config::edit::set(&fixture.root.join("config.toml"), "mcp_server.allow_plain", resolute::config::edit::Setting::Bool(false)).unwrap();
    fixture.control.start().unwrap();
    fixture.control.stop().unwrap();
    resolute::config::edit::set(&fixture.root.join("config.toml"), "mcp_server.allow_plain", resolute::config::edit::Setting::Bool(true)).unwrap();
    assert_eq!(fixture.control.network_control("list", "").unwrap()["plain_enabled"], false, "applying plain off retained the old warning consent");
}
