use std::sync::Arc;
use resolute::mcp::{Transport, provider::{Provider, Settings}};

#[test]
fn setup_allows_two_minutes_to_present_a_token() {
    assert_eq!(Settings::default().unauthenticated_secs, 120, "the setup window must allow a device owner to enter a token");
}

#[test]
fn local_pending_clients_cannot_take_the_network_places() {
    let root = resolute::storage::scratch::root().join(format!("mcp-transport-places-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let provider = Arc::new(Provider::new(
        resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()),
        resolute::storage::Layout::at(&root), Settings::default(),
    ));
    for _ in 0..32 {
        assert!(provider.admit_client(Transport::UnixSocket).is_some());
    }
    let network = provider.admit_client(Transport::WebSocket);
    provider.disconnect_everyone("The fixture has finished.");
    std::fs::remove_dir_all(root).unwrap();
    assert!(network.is_some(), "local pending clients occupied the network transport's places");
}

#[test]
fn owner_network_settings_have_a_declared_type() {
    for key in ["mcp_server.network_enabled", "mcp_server.slots", "mcp_server.trusted_interfaces", "mcp_server.trusted_ranges"] {
        assert!(resolute::daemon::settings_input::scalar_setting_type(key).is_some(), "{key} has no owner setting");
    }
}
