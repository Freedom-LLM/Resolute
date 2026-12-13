use std::sync::Arc;
use std::os::unix::fs::PermissionsExt;
use resolute::mcp::{Transport, admission::Source, provider::{Provider, Settings}, tokens::Store, server::ClientTrust, rpc};
use serde_json::json;

fn provider(root: &std::path::Path) -> Provider {
    Provider::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), resolute::storage::Layout::at(root), Settings::default())
}

#[test]
fn damaged_admission_bookkeeping_does_not_withdraw_the_configuration() {
    let root = resolute::storage::scratch::root().join(format!("mcp-config-independent-{}", std::process::id()));
    std::fs::create_dir_all(root.join("mcp")).unwrap();
    std::fs::write(root.join("config.toml"), "[mcp_server]\nslots = 32\n").unwrap();
    std::fs::write(root.join("mcp/admission.json"), "{").unwrap();
    std::fs::set_permissions(root.join("mcp/admission.json"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let loaded = resolute::config::load_for_the_daemon(&root);
    std::fs::remove_dir_all(root).unwrap();
    assert!(loaded.is_ok(), "MCP bookkeeping withdrew unrelated configuration: {loaded:?}");
}

#[test]
fn an_oversized_admission_record_cannot_lock_out_the_local_owner() {
    let root = resolute::storage::scratch::root().join(format!("mcp-owner-recovery-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let layout = resolute::storage::Layout::at(&root);
    let (_, secret) = Store::load(resolute::mcp::tokens::store_path(&layout)).generate(ClientTrust::Operator, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
    std::fs::write(root.join("mcp/admission.json"), vec![b' '; 1024 * 1024 + 1]).unwrap();
    std::fs::set_permissions(root.join("mcp/admission.json"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let provider = provider(&root);
    // SAFETY: geteuid reads the current account without borrowing storage.
    let owner = Source::Account(unsafe { libc::geteuid() });
    let client = provider.admit_source(Transport::UnixSocket, owner);
    assert!(client.is_ok(), "the owner could not reach the local recovery path");
    let client = client.unwrap();
    let request = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":secret}}).to_string()).unwrap();
    let answer = provider.handle(&client, &request).unwrap().value().clone();
    provider.disconnect(&client);
    std::fs::remove_dir_all(root).unwrap();
    assert!(answer.get("result").is_some(), "bookkeeping denied the local owner's valid token: {answer}");
}

#[test]
fn network_pending_places_are_shared_between_tcp_transports() {
    let root = resolute::storage::scratch::root().join(format!("mcp-network-pool-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let provider = Arc::new(provider(&root));
    for n in 1..=32 {
        provider.admit_source(Transport::SseHttp, Source::Network(std::net::Ipv4Addr::new(10, 20, 0, n).into())).unwrap();
    }
    let extra = provider.admit_source(Transport::WebSocket, Source::Network("10.21.0.1".parse().unwrap()));
    // SAFETY: geteuid returns the current account without any borrowed storage.
    let local = provider.admit_source(Transport::UnixSocket, Source::Account(unsafe { libc::geteuid() }));
    provider.disconnect_everyone("The fixture has finished.");
    std::fs::remove_dir_all(root).unwrap();
    assert!(extra.is_err(), "a second TCP transport allocated a separate network pool");
    assert!(local.is_ok(), "a full network pool occupied the local account's pending places");
}

#[test]
fn a_reserved_token_and_pending_clients_count_toward_one_network_limit() {
    let root = resolute::storage::scratch::root().join(format!("mcp-network-reservations-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let layout = resolute::storage::Layout::at(&root);
    let (_, secret) = Store::load(resolute::mcp::tokens::store_path(&layout)).generate(ClientTrust::Monitor, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
    let provider = provider(&root);
    let authenticated = provider.admit_source(Transport::WebSocket, Source::Network("10.22.0.1".parse().unwrap())).unwrap();
    let initialize = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"token":secret}}).to_string()).unwrap();
    assert!(provider.handle(&authenticated, &initialize).unwrap().value().get("result").is_some());
    provider.disconnect(&authenticated);
    for n in 1..=31 {
        provider.admit_source(Transport::SseHttp, Source::Network(std::net::Ipv4Addr::new(10, 23, 0, n).into())).unwrap();
    }
    let extra = provider.admit_source(Transport::WebSocket, Source::Network("10.24.0.1".parse().unwrap()));
    let reserved = provider.admit_source(Transport::WebSocket, Source::Network("10.22.0.1".parse().unwrap()));
    provider.disconnect_everyone("The fixture has finished.");
    std::fs::remove_dir_all(root).unwrap();
    assert!(extra.is_err(), "reserved and pending identities exceeded the single network limit");
    assert!(reserved.is_ok(), "the reserved identity could not reuse its own place");
}
