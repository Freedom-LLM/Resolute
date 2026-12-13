#[path = "common/terminal.rs"]
mod terminal;

#[path = "common/processes.rs"]
mod processes;

use resolute::daemon::levels::{level_needed, Level};
use resolute::daemon::protocol::ClientMessage;
use std::process::{Command, Stdio};

fn repository() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root")
}

struct Answers {
    home: std::path::PathBuf,
    file: std::path::PathBuf,
    held: serde_json::Value,
}

impl Drop for Answers {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn a_device_key(seed: u8) -> String {
    let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("a device key");
    ring::signature::KeyPair::public_key(&pair).as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn what_the_daemon_answers(tag: &str) -> Answers {
    use std::os::unix::fs::OpenOptionsExt;
    let home = resolute::storage::scratch::root().join(format!("mcp-page-answers-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("mcp")).unwrap();
    for args in [
        vec!["req", "-x509", "-newkey", "ed25519", "-noenc", "-keyout", "identity.pem", "-out", "certificate.pem", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE", "-addext", "extendedKeyUsage=serverAuth", "-days", "1"],
        vec!["x509", "-in", "certificate.pem", "-outform", "DER", "-out", "certificate.der"],
        vec!["pkcs8", "-topk8", "-nocrypt", "-in", "identity.pem", "-outform", "DER", "-out", "identity.der"],
    ] {
        let made = Command::new("openssl").args(args).current_dir(&home).stdin(Stdio::null()).output().expect("openssl runs");
        assert!(made.status.success(), "the certificate fixture failed: {}", String::from_utf8_lossy(&made.stderr));
    }
    std::fs::set_permissions(home.join("identity.der"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(home.join("config.toml"), format!(
        "[model]\nid = \"test/model\"\n\n[mcp_server]\ntransports = [\"unix\", \"sse\"]\nsse_port = {port}\ncertificate_file = {}\nidentity_file = {}\ntrusted_interfaces = [\"wg0\"]\ntrusted_ranges = [\"100.64.0.0/10\"]\n",
        serde_json::json!(home.join("certificate.der").to_string_lossy()), serde_json::json!(home.join("identity.der").to_string_lossy())
    )).unwrap();
    let layout = resolute::storage::Layout::at(&home);
    let policy = resolute::storage::perms::Policy::default();
    for _ in 0..3 {
        let made = terminal::operator_command(layout.root(), layout.root(), &["mcp", "server", "token", "generate"]);
        assert!(made.status.success(), "a token could not be issued: {}", String::from_utf8_lossy(&made.stderr));
    }
    let settings = resolute::mcp::provider::Settings { unix_socket: home.join("mcp.sock"), ..resolute::mcp::provider::Settings::default() };
    let control = resolute::mcp::listen::Control::new(resolute::daemon::registry::Registry::new(home.join("sessions"), resolute::daemon::perm::Broker::new()), layout.clone(), settings, policy);
    let ask = |action: &str, value: &str| control.network_control(action, value).unwrap_or_else(|why| panic!("mcp.network {action} was refused: {why}"));
    let ids: Vec<String> = ask("list", "")["devices"].as_array().expect("devices").iter().map(|row| row["token_id"].as_str().expect("a token id").to_string()).collect();
    assert_eq!(ids.len(), 3, "the issued tokens are not listed as devices");
    let until = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 3600;
    let record = serde_json::json!({"reservations": [ids[0], ids[1]], "reservation_sources": {}, "pending_addresses": {ids[2].clone(): ["192.0.2.77"]}, "plain_consent": false, "strikes": {}, "blocked": {"192.0.2.66": until}});
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(home.join("mcp/admission.json")).and_then(|mut file| std::io::Write::write_all(&mut file, record.to_string().as_bytes())).unwrap();
    ask("pair_key", &format!("{} {}", ids[0], a_device_key(7)));
    control.start().unwrap_or_else(|why| panic!("the MCP server did not start on the scratch socket: {why}"));
    let list = ask("list", "");
    let plain_warning = ask("plain_warning", "");
    let plain_confirm = ask("plain_confirm", plain_warning["nonce"].as_str().expect("a warning nonce"));
    let mut client = std::os::unix::net::UnixStream::connect(home.join("mcp.sock")).expect("a client connects to the MCP socket");
    client.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    std::io::Write::write_all(&mut client, b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n").unwrap();
    let mut heard = std::io::BufReader::new(client.try_clone().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut heard, &mut first).expect("the MCP server answers a connected client");
    assert!(!first.is_empty(), "the control failed: the MCP server did not answer a connected client");
    let disable = ask("disable", "");
    let mut told = String::new();
    let _ = std::io::BufRead::read_line(&mut heard, &mut told);
    assert!(told.contains("server.disconnect"), "a client of the MCP server was not told it is disconnected when network access was turned off, though the daemon said so: {told:?}");
    let _ = std::io::Write::write_all(&mut client, b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n");
    let mut after = String::new();
    let served = std::io::BufRead::read_line(&mut heard, &mut after).map(|read| read > 0).unwrap_or(false);
    assert!(!served, "a client of the stopped MCP server was still served after network access was turned off: {after:?}");
    control.start().unwrap_or_else(|why| panic!("the MCP server did not start again: {why}"));
    let plain_disable = ask("plain_disable", "");
    let add_interface = ask("add_interface", "tailscale0");
    let mut slots = resolute::daemon::settings::set_from_the_page(&layout, "mcp_server.slots", "40", "from the page").unwrap_or_else(|refusal| panic!("the places count was refused: {}", refusal.told()));
    slots["said"] = serde_json::json!(control.the_places_count_is_saved());
    let enable = ask("enable", "");
    assert!(enable["said"].as_str().is_some_and(|said| said.contains("`resolute mcp server start`") && !said.contains("or restart the daemon")), "turning network access on, with a server the daemon does not start, promises that a daemon restart applies it: {enable}");
    let held = serde_json::json!({"list": list, "plain_warning": plain_warning, "plain_confirm": plain_confirm, "disable": disable, "plain_disable": plain_disable, "add_interface": add_interface, "enable": enable, "slots": slots});
    let file = home.join("answers.json");
    std::fs::write(&file, held.to_string()).unwrap();
    Answers { home, file, held }
}

fn fields_of(source: &str, opening: &str) -> Vec<String> {
    let at = source.find(opening).unwrap_or_else(|| panic!("the page has no `{opening}`"));
    let body = &source[at + opening.len()..];
    let body = &body[..body.find('}').expect("the declaration closes")];
    body.split([';', '\n']).filter_map(|field| field.split(':').next()).map(str::trim).filter(|name| !name.is_empty()).map(str::to_string).collect()
}

#[test]
fn every_field_the_mcp_page_reads_is_one_the_daemon_sends() {
    let answers = what_the_daemon_answers("fields");
    let page = std::fs::read_to_string(repository().join("dashboard/src/components/SettingsMcp.tsx")).expect("the MCP page");
    let reader = &page[page.find("function readNetwork").expect("the page reads the list in readNetwork")..];
    let reader = &reader[..reader.find("\n}\n").expect("readNetwork ends")];
    let read: std::collections::BTreeSet<String> = reader.split("held.").skip(1).map(|tail| tail.chars().take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_').collect()).collect();
    assert!(read.len() >= 10, "the walk found only {read:?} in readNetwork, so it is reading less than the page reads");
    let list = &answers.held["list"];
    for key in &read {
        assert!(list.get(key).is_some(), "the MCP page reads `{key}` from mcp.network list and the daemon does not send it: {list}");
    }
    for (opening, rows) in [("type Device = {", "devices"), ("type Pending = {", "pending_addresses"), ("type Blocked = {", "blocked")] {
        let rows = list[rows].as_array().filter(|rows| !rows.is_empty()).unwrap_or_else(|| panic!("the scratch daemon listed no `{rows}`, so their fields are not measured: {list}"));
        for field in fields_of(&page, opening) {
            assert!(rows.iter().all(|row| row.get(&field).is_some()), "the MCP page reads `{field}` from each `{opening}` row and the daemon's rows do not carry it: {rows:?}");
        }
    }
    for field in fields_of(&page, "type Warning = {") {
        assert!(answers.held["plain_warning"].get(&field).is_some(), "the MCP page reads `{field}` from plain_warning and the daemon does not send it: {}", answers.held["plain_warning"]);
    }
    for action in ["plain_confirm", "disable", "plain_disable", "add_interface", "enable"] {
        assert!(answers.held[action]["said"].as_str().is_some_and(|said| !said.is_empty()), "mcp.network {action} does not say what happened, so the page has nothing true to show: {}", answers.held[action]);
    }
    assert_eq!(answers.held["disable"]["stopped"], true, "the control failed: turning network access off did not stop the running server");
    assert!(answers.held["disable"]["said"].as_str().is_some_and(|said| said.contains("stopped now") && said.contains("told it is disconnected")), "turning network access off stops the MCP server and drops its clients, and the daemon does not say so: {}", answers.held["disable"]);
    assert!(answers.held["plain_disable"]["said"].as_str().is_some_and(|said| said.contains("stopped now") && said.contains("told it is disconnected")), "turning plain connections off stops the MCP server and drops its clients, and the daemon does not say so: {}", answers.held["plain_disable"]);
}

#[test]
fn every_mcp_control_sends_what_the_daemon_reads_and_shows_what_it_says() {
    let root = repository();
    let answers = what_the_daemon_answers("controls");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(compiler.is_dir(), "{} is not there, and the page harness compiles the page with it. crates/resolute/ops/build-dashboard.sh installs what the page needs.", compiler.display());
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/mcp-settings.cjs"])
            .current_dir(root)
            .env("MCP_NETWORK_ANSWERS", &answers.file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the MCP settings harness starts"),
    );
    let result = held.output().expect("the MCP settings harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 8, "the harness passed without saying what it measured: {said}");
    let mut actions = std::collections::BTreeSet::new();
    for line in said.lines().filter_map(|line| line.strip_prefix("SENT ")) {
        let message = ClientMessage::parse(line).unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
        match &message {
            ClientMessage::McpNetwork { action, .. } => { actions.insert(action.clone()); }
            ClientMessage::Settings { .. } => continue,
            ClientMessage::SettingSet { key, .. } => assert_eq!(key, "mcp_server.slots", "the MCP page wrote a setting other than its places: {line}"),
            _ => panic!("the MCP page sent a message it has no control for: {line}"),
        }
        assert_eq!(level_needed(&message), Level::Admin, "the MCP page offers {line} at Admin and the daemon asks a different level for it");
    }
    for action in ["list", "enable", "disable", "plain_warning", "plain_confirm", "plain_disable", "release", "unblock", "approve", "revoke", "add_interface", "remove_interface", "add_range", "remove_range"] {
        assert!(actions.contains(action), "no control on the MCP page sends mcp.network {action}");
    }
    let offered: Vec<String> = said.lines().find_map(|line| line.strip_prefix("OFFERED ")).expect("the harness did not say which places it offers").split(',').map(str::to_string).collect();
    let home = resolute::storage::scratch::root().join(format!("mcp-places-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let accepted: Vec<String> = (0..=128).map(|count: u32| count.to_string()).filter(|count| resolute::daemon::settings::validate_setting_write(&home, "mcp_server.slots", count).is_ok()).collect();
    let _ = std::fs::remove_dir_all(&home);
    assert_eq!(offered, accepted, "the places the MCP page offers are not the counts the daemon accepts for mcp_server.slots");
    println!("{said}");
}

#[test]
fn settings_has_an_mcp_section() {
    let panel = std::fs::read_to_string(repository().join("dashboard/src/components/SettingsPanel.tsx")).expect("the settings panel");
    assert!(panel.contains("'MCP'") && panel.contains("{active === 'MCP' ? <SettingsMcp /> : null}"), "Settings has no MCP section, or keeps it mounted while closed so it shows a list read before the last change");
}
