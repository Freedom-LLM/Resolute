use resolute::mcp::{Transport, provider::{Provider, Settings}, rpc, server::ClientTrust, tokens::Store};
use serde_json::json;

#[test]
fn an_authenticated_tokens_place_survives_a_restart() {
    let root = resolute::storage::scratch::root().join(format!("mcp-reserved-place-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let layout = resolute::storage::Layout::at(&root);
    let (token, secret) = Store::load(resolute::mcp::tokens::store_path(&layout)).generate(ClientTrust::Monitor, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
    let make = || Provider::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), layout.clone(), Settings::default());
    let provider = make();
    let client = provider.admit_source(Transport::WebSocket, resolute::mcp::admission::Source::Network("10.16.0.1".parse().unwrap())).unwrap();
    let request = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":secret}}).to_string()).unwrap();
    let response = provider.handle(&client, &request).unwrap().value().clone();
    assert!(response.get("result").is_some(), "control: {response}");
    provider.disconnect(&client);
    drop(provider);
    let restarted = make();
    let status = restarted.status();
    std::fs::remove_dir_all(root).unwrap();
    assert!(status["admission"]["reservations"].as_array().is_some_and(|rows| rows.iter().any(|row| row == &json!(token.id))), "the authenticated token lost its reserved place: {status}");
}

#[test]
fn one_pending_source_and_three_wrong_tokens_are_enforced() {
    let root = resolute::storage::scratch::root().join(format!("mcp-source-failures-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let make = || Provider::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), resolute::storage::Layout::at(&root), Settings::default());
    let provider = make();
    let source = resolute::mcp::admission::Source::Network("192.0.2.80".parse().unwrap());
    let client = provider.admit_source(Transport::WebSocket, source.clone()).unwrap();
    assert!(provider.admit_source(Transport::SseHttp, source.clone()).is_err());
    let request = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":"wrong"}}).to_string()).unwrap();
    for _ in 0..3 { assert!(provider.handle(&client, &request).unwrap().value().get("error").is_some()); }
    provider.disconnect(&client);
    assert!(provider.admit_source(Transport::WebSocket, source.clone()).is_err());
    drop(provider);
    let restarted = make();
    assert!(restarted.admit_source(Transport::WebSocket, source.clone()).is_err());
    restarted.admission_control("unblock", &source.source_id()).unwrap();
    let reopened = restarted.admit_source(Transport::WebSocket, source).unwrap();
    restarted.disconnect(&reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_expired_setup_window_counts_once_and_cannot_authenticate() {
    let root = resolute::storage::scratch::root().join(format!("mcp-timeout-strikes-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let provider = Provider::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), resolute::storage::Layout::at(&root), Settings { unauthenticated_secs: 0, ..Settings::default() });
    let source = resolute::mcp::admission::Source::Network("192.0.2.81".parse().unwrap());
    for _ in 0..2 {
        let client = provider.admit_source(Transport::WebSocket, source.clone()).unwrap();
        for _ in 0..4 { assert!(provider.unproved_for(&client).unwrap().is_zero()); }
        provider.disconnect(&client);
    }
    let last = provider.admit_source(Transport::WebSocket, source.clone()).expect("one timeout was counted repeatedly");
    provider.unproved_for(&last);
    provider.disconnect(&last);
    assert!(provider.admit_source(Transport::WebSocket, source).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn owner_network_controls_persist_without_starting_a_listener() {
    let root = resolute::storage::scratch::root().join(format!("mcp-owner-controls-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let control = resolute::mcp::listen::Control::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings::default(), resolute::storage::perms::Policy::default(),
    );
    let initial = control.network_control("list", "").unwrap();
    assert_eq!(initial["network_enabled"], false);
    assert_eq!(initial["network_running"], false);
    assert!(control.network_control("add_range", "8.8.8.0/24").is_err());
    control.network_control("add_interface", "wg-test").unwrap();
    control.network_control("add_range", "10.24.0.0/16").unwrap();
    assert!(control.network_control("enable", "").is_err());
    let enabled = control.network_control("list", "").unwrap();
    assert_eq!(enabled["network_enabled"], false);
    assert_eq!(enabled["network_running"], false);
    assert_eq!(enabled["trusted_interfaces"], json!(["wg-test"]));
    assert_eq!(enabled["trusted_ranges"], json!(["10.24.0.0/16"]));
    control.network_control("remove_interface", "wg-test").unwrap();
    control.network_control("remove_range", "10.24.0.0/16").unwrap();
    control.network_control("disable", "").unwrap();
    let disabled = control.network_control("list", "").unwrap();
    assert_eq!(disabled["network_enabled"], false);
    assert_eq!(disabled["trusted_interfaces"], json!([]));
    assert_eq!(disabled["trusted_ranges"], json!([]));
    assert!(control.provider().is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_running_unix_only_server_does_not_claim_a_network_listener() {
    let root = resolute::storage::scratch::root().join(format!("mcp-local-status-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("config.toml"), "[mcp_server]\nnetwork_enabled = true\n").unwrap();
    let control = resolute::mcp::listen::Control::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings { network_enabled: true, unix_socket: root.join("mcp.sock"), ..Settings::default() }, resolute::storage::perms::Policy::default(),
    );
    control.start().unwrap();
    let status = control.network_control("list", "").unwrap();
    control.stop().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(status["network_enabled"], true);
    assert_eq!(status["network_running"], false, "{status}");
}
