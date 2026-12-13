#[path = "common/device_proof.rs"]
mod device_proof;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use resolute::mcp::{Transport, admission::Source, provider::{Provider, Settings, ClientHandle}, rpc, server::ClientTrust, tokens::Store};
use serde_json::{Value, json};

struct Fixture {
    root: PathBuf,
    provider: Provider,
    id: String,
    secret: String,
}

fn provider(root: &Path) -> Provider {
    Provider::new(resolute::daemon::registry::Registry::new(root.join("sessions"), resolute::daemon::perm::Broker::new()), resolute::storage::Layout::at(root), Settings::default())
}

impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!("mcp-device-identity-{}", resolute::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = resolute::storage::Layout::at(&root);
        let (token, secret) = Store::load(resolute::mcp::tokens::store_path(&layout)).generate(ClientTrust::Monitor, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap();
        Self { provider: provider(&root), root, id: token.id, secret }
    }
    fn connect(&self, address: &str) -> Arc<ClientHandle> {
        self.provider.admit_source(Transport::WebSocket, Source::Network(address.parse().unwrap())).unwrap()
    }
    fn call(&self, client: &Arc<ClientHandle>, method: &str, params: Value) -> Value {
        let request = rpc::parse(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string()).unwrap();
        self.provider.handle(client, &request).unwrap().value().clone()
    }
    fn initialize(&self, client: &Arc<ClientHandle>) -> Value {
        self.call(client, "initialize", json!({"token":self.secret}))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.provider.disconnect_everyone("The fixture has finished.");
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn a_new_token_address_waits_for_owner_approval_across_restart() {
    let mut fixture = Fixture::new();
    let first = fixture.connect("10.31.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    fixture.provider.disconnect(&first);
    fixture.provider = provider(&fixture.root);
    let moved = fixture.connect("10.31.0.2");
    let refused = fixture.initialize(&moved);
    assert!(refused.get("error").is_some(), "a copied token silently moved to another address: {refused}");
    assert!(refused.to_string().contains("The manual explains"));
    fixture.provider.disconnect(&moved);
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(state["pending_addresses"].as_array().unwrap().iter().any(|row| row["token_id"] == fixture.id && row["address"] == "10.31.0.2"));
    fixture.provider = provider(&fixture.root);
    fixture.provider.admission_control("approve", &format!("{} 10.31.0.2", fixture.id)).unwrap();
    let approved = fixture.connect("10.31.0.2");
    assert!(fixture.initialize(&approved).get("result").is_some());
}

#[test]
fn two_live_holders_are_refused_and_the_owner_is_told_to_revoke() {
    let fixture = Fixture::new();
    let first = fixture.connect("10.32.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    let second = fixture.connect("10.32.0.1");
    let refused = fixture.initialize(&second);
    assert!(refused.get("error").is_some(), "a second live token holder authenticated: {refused}");
    assert!(refused.to_string().contains("The manual explains"));
    assert!(fixture.call(&first, "ping", json!({})).get("error").is_some(), "the other holder still dispatches after a conflict");
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(state["token_conflicts"].as_array().unwrap().iter().any(|row| row["token_id"] == fixture.id && row["revoke_required"] == true));
    assert!(second.trust().is_none());
}

#[test]
fn owner_revocation_releases_the_place_and_invalidates_the_secret() {
    let fixture = Fixture::new();
    let first = fixture.connect("10.33.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    fixture.provider.admission_control("revoke", &fixture.id).unwrap();
    assert!(!fixture.provider.accepts_bearer(&fixture.secret));
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(!state["reservations"].as_array().unwrap().contains(&json!(fixture.id)));
}

#[test]
fn a_paired_device_needs_a_fresh_key_proof_before_authentication() {
    let fixture = Fixture::new();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{} {public}", fixture.id)).unwrap();
    let client = fixture.connect("10.34.0.1");
    let challenge = fixture.initialize(&client);
    assert!(client.trust().is_none(), "the bearer alone authenticated a paired device");
    let challenge = &challenge["result"]["device_challenge"];
    let bytes = device_proof::message(challenge, "plain");
    let signature: String = ed25519_dalek::Signer::sign(&signing, bytes.as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let proof = json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature});
    let accepted = fixture.call(&client, "initialize", proof.clone());
    assert!(accepted.get("result").is_some() && client.trust().is_some(), "the paired key did not authenticate: {accepted}");
    fixture.provider.disconnect(&client);
    let replay = fixture.connect("10.34.0.1");
    let refused = fixture.call(&replay, "initialize", proof);
    assert!(refused.get("error").is_some() && replay.trust().is_none(), "a consumed challenge authenticated another connection: {refused}");
}

#[test]
fn clearing_network_bookkeeping_cannot_forget_a_tokens_approved_address() {
    let mut fixture = Fixture::new();
    let first = fixture.connect("10.35.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    fixture.provider.disconnect(&first);
    std::fs::remove_file(fixture.root.join("mcp/admission.json")).unwrap();
    fixture.provider = provider(&fixture.root);
    let moved = fixture.connect("10.35.0.2");
    assert!(fixture.initialize(&moved).get("error").is_some(), "resetting quota bookkeeping erased the token's approved address");
}

#[test]
fn clearing_network_bookkeeping_cannot_turn_a_paired_device_into_a_bearer_client() {
    let mut fixture = Fixture::new();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{} {public}", fixture.id)).unwrap();
    let first = fixture.connect("10.36.0.1");
    let challenge = fixture.initialize(&first);
    let challenge = &challenge["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, "plain").as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let accepted = fixture.call(&first, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature}));
    assert!(accepted.get("result").is_some() && first.trust().is_some(), "{accepted}");
    fixture.provider.disconnect(&first);
    std::fs::remove_file(fixture.root.join("mcp/admission.json")).unwrap();
    fixture.provider = provider(&fixture.root);
    let copied = fixture.connect("10.36.0.1");
    let answer = fixture.initialize(&copied);
    assert!(copied.trust().is_none(), "bookkeeping recovery removed device-key protection: {answer}");
    assert!(answer["result"].get("device_challenge").is_some());
}

#[test]
fn a_malformed_device_key_policy_is_refused_instead_of_treated_as_unpaired() {
    let mut fixture = Fixture::new();
    let path = fixture.root.join("mcp/tokens.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["tokens"][0]["device_key"] = json!(true);
    std::fs::write(path, saved.to_string()).unwrap();
    fixture.provider = provider(&fixture.root);
    let client = fixture.connect("10.37.0.1");
    assert!(fixture.initialize(&client).get("error").is_some() && client.trust().is_none(), "malformed key policy silently became bearer authentication");
}

#[test]
fn simultaneous_token_holders_are_serialized_and_then_both_refused() {
    let fixture = Fixture::new();
    let first = fixture.connect("10.38.0.1");
    let second = fixture.connect("10.38.0.2");
    let gate = std::sync::Barrier::new(3);
    let answers = std::thread::scope(|scope| {
        let one = scope.spawn(|| { gate.wait(); fixture.initialize(&first) });
        let two = scope.spawn(|| { gate.wait(); fixture.initialize(&second) });
        gate.wait();
        [one.join().unwrap(), two.join().unwrap()]
    });
    assert_eq!(answers.iter().filter(|answer| answer.get("result").is_some()).count(), 1, "{answers:?}");
    assert!(fixture.call(&first, "tools/list", json!({})).get("error").is_some());
    assert!(fixture.call(&second, "tools/list", json!({})).get("error").is_some());
}

#[test]
fn a_revoked_handle_cannot_dispatch_another_authenticated_request() {
    let fixture = Fixture::new();
    let client = fixture.connect("10.39.0.1");
    assert!(fixture.initialize(&client).get("result").is_some());
    fixture.provider.admission_control("revoke", &fixture.id).unwrap();
    let answer = fixture.call(&client, "tools/list", json!({}));
    assert!(answer.get("error").is_some(), "a revoked connection kept dispatching: {answer}");
}

#[test]
fn a_wrong_key_proof_consumes_its_challenge_and_a_fresh_proof_still_works() {
    let fixture = Fixture::new();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{} {public}", fixture.id)).unwrap();
    let client = fixture.connect("10.40.0.1");
    let challenge = fixture.initialize(&client);
    let challenge = &challenge["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, "plain").as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let refused = fixture.call(&client, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":"00"}));
    assert!(refused.get("error").is_some() && client.trust().is_none());
    let replay = fixture.call(&client, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature}));
    assert!(replay.get("error").is_some() && client.trust().is_none(), "a failed proof left its nonce reusable");
    let fresh = fixture.initialize(&client);
    let fresh = &fresh["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(fresh, "plain").as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let accepted = fixture.call(&client, "initialize", json!({"token":fixture.secret,"nonce":fresh["nonce"],"signature":signature}));
    assert!(accepted.get("result").is_some() && client.trust().is_some(), "the fresh correct proof was refused: {accepted}");
}

#[test]
fn rotating_a_token_preserves_its_address_key_and_project_policy() {
    let fixture = Fixture::new();
    let path = fixture.root.join("mcp/tokens.json");
    let signing = ed25519_dalek::SigningKey::from_bytes(&[2u8; 32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["tokens"][0]["network_address"] = json!("10.61.0.1");
    saved["tokens"][0]["device_key"] = json!(public);
    saved["tokens"][0]["projects"] = json!(["/project/device"]);
    std::fs::write(&path, saved.to_string()).unwrap();
    Store::load(&path).rotate(&fixture.id, resolute::storage::perms::Policy::default()).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["tokens"][0]["network_address"], "10.61.0.1");
    assert_eq!(saved["tokens"][0]["device_key"], public);
    assert_eq!(saved["tokens"][0]["projects"], json!(["/project/device"]));
}

#[test]
fn the_owner_can_move_a_reserved_device_when_the_network_pool_is_full() {
    let fixture = Fixture::new();
    let first = fixture.connect("10.62.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    fixture.provider.disconnect(&first);
    for n in 1..=31 {
        fixture.connect(&format!("10.63.0.{n}"));
    }
    assert!(fixture.provider.admit_source(Transport::WebSocket, Source::Network("10.62.0.2".parse().unwrap())).is_err());
    fixture.provider.admission_control("approve", &format!("{} 10.62.0.2", fixture.id)).unwrap();
    let moved = fixture.connect("10.62.0.2");
    assert!(fixture.initialize(&moved).get("result").is_some());
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert_eq!(state["pending_network"], 31);
    assert_eq!(state["available_network"], 0);
}

#[test]
fn a_foreign_address_conflict_is_recorded_before_the_live_holder_is_refused() {
    let mut fixture = Fixture::new();
    let first = fixture.connect("10.71.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    let second = fixture.connect("10.71.0.2");
    assert!(fixture.initialize(&second).get("error").is_some());
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(state["pending_addresses"].as_array().unwrap().iter().any(|row| row["address"] == "10.71.0.2"), "{state}");
    assert!(fixture.call(&first, "ping", json!({})).get("error").is_some());
    fixture.provider.disconnect(&second);
    for _ in 0..2 {
        let client = fixture.connect("10.71.0.2");
        assert!(fixture.initialize(&client).get("error").is_some());
        fixture.provider.disconnect(&client);
    }
    let refusal = fixture.provider.admit_source(Transport::WebSocket, Source::Network("10.71.0.2".parse().unwrap())).err().expect("conflict retries counted as no strikes");
    assert!(refusal.contains("blocked for repeated authentication failures"), "{refusal}");
    fixture.provider.admission_control("unblock", "10.71.0.2").unwrap();
    let unblocked = fixture.provider.admit_source(Transport::WebSocket, Source::Network("10.71.0.2".parse().unwrap())).expect("an explicit unblock did not admit the source");
    fixture.provider.disconnect(&unblocked);
    fixture.provider = provider(&fixture.root);
    assert!(fixture.provider.admission_control("list", "").unwrap()["token_conflicts"].as_array().unwrap().iter().any(|row| row["token_id"] == fixture.id));
    std::fs::remove_file(fixture.root.join("mcp/admission.json")).unwrap();
    fixture.provider = provider(&fixture.root);
    let retry = fixture.connect("10.71.0.1");
    assert!(fixture.initialize(&retry).get("error").is_some(), "resetting bookkeeping cleared the compromised token hold");
}

#[test]
fn a_token_refused_by_a_full_pool_acquires_no_first_address() {
    let fixture = Fixture::new();
    let mut holders = Vec::new();
    for n in 1..=31 { holders.push(fixture.connect(&format!("10.72.0.{n}"))); }
    let client = fixture.connect("10.72.0.32");
    let layout = resolute::storage::Layout::at(&fixture.root);
    let mut store = Store::load(resolute::mcp::tokens::store_path(&layout));
    for _ in 0..2 { store.generate(ClientTrust::Monitor, Vec::new(), Vec::new(), resolute::storage::perms::Policy::default()).unwrap(); }
    let tokens: Vec<_> = store.tokens().iter().filter(|token| token.id != fixture.id).map(|token| token.id.clone()).collect();
    let path = fixture.root.join("mcp/admission.json");
    std::fs::write(&path, json!({"reservations":tokens,"reservation_sources":{},"pending_addresses":{},"strikes":{},"blocked":{}}).to_string()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    fixture.provider.reload_tokens();
    assert!(fixture.initialize(&client).get("error").is_some(), "the full pool did not refuse authentication");
    let store = Store::load(resolute::mcp::tokens::store_path(&layout));
    assert!(store.tokens().iter().find(|token| token.id == fixture.id).unwrap().network_address.is_none(), "a refusal bound an address that never authenticated");
    drop(holders);
}

#[test]
fn a_conflict_is_still_shown_when_its_token_record_cannot_be_saved() {
    let fixture = Fixture::new();
    let first = fixture.connect("10.73.0.1");
    assert!(fixture.initialize(&first).get("result").is_some());
    let path = fixture.root.join("mcp/tokens.json");
    let saved = fixture.root.join("mcp/tokens-held.json");
    std::fs::rename(&path, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &path).unwrap();
    let second = fixture.connect("10.73.0.2");
    let refused = fixture.initialize(&second);
    assert!(refused.get("error").is_some() && refused.to_string().contains("repair"), "{refused}");
    assert!(fixture.call(&first, "tools/list", json!({})).get("error").is_some());
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(state["token_conflicts"].as_array().unwrap().iter().any(|row| row["token_id"] == fixture.id && row["revoke_required"] == true), "the running owner's revoke prompt was lost after a save failure: {state}");
    std::fs::remove_file(path).unwrap();
    std::fs::rename(saved, fixture.root.join("mcp/tokens.json")).unwrap();
}

#[test]
fn an_unsafe_token_policy_file_cannot_supply_authentication_authority() {
    use std::os::unix::fs::PermissionsExt;
    let mut fixture = Fixture::new();
    let path = fixture.root.join("mcp/tokens.json");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666)).unwrap();
    fixture.provider = provider(&fixture.root);
    let client = fixture.connect("10.74.0.1");
    let answer = fixture.initialize(&client);
    assert!(answer.get("error").is_some() && client.trust().is_none(), "a policy writable by another account granted authentication: {answer}");
}

#[test]
fn a_copied_bearer_cannot_end_a_paired_devices_authenticated_connection() {
    let fixture = Fixture::new();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[5u8;32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{} {public}", fixture.id)).unwrap();
    let first = fixture.connect("10.75.0.1");
    let offered = fixture.initialize(&first);
    let challenge = &offered["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, "plain").as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let accepted = fixture.call(&first, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature,"channel_binding":"plain"}));
    assert!(accepted["result"]["trust"] == "monitor", "{accepted}");
    let copied = fixture.connect("10.75.0.2");
    for _ in 0..3 {
        let offered = fixture.initialize(&copied);
        assert!(fixture.call(&first, "tools/list", json!({})).get("result").is_some(), "a copied token without the paired key disconnected the real device: {offered}");
        let challenge = &offered["result"]["device_challenge"];
        assert!(challenge.is_object(), "the second device could not request a key challenge: {offered}");
        assert!(copied.trust().is_none());
        let refused = fixture.call(&copied, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":"00","channel_binding":"plain"}));
        assert!(refused.get("error").is_some());
    }
    fixture.provider.disconnect(&copied);
    let refusal = fixture.provider.admit_source(Transport::WebSocket, Source::Network("10.75.0.2".parse().unwrap())).err().expect("the failed proofs counted as no strikes");
    assert!(refusal.contains("blocked for repeated authentication failures"), "{refusal}");
    fixture.provider.admission_control("unblock", "10.75.0.2").unwrap();
    let unblocked = fixture.provider.admit_source(Transport::WebSocket, Source::Network("10.75.0.2".parse().unwrap())).expect("an explicit unblock did not admit the source");
    fixture.provider.disconnect(&unblocked);
    assert!(fixture.call(&first, "tools/list", json!({})).get("result").is_some());
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(state["token_conflicts"].as_array().unwrap().is_empty(), "unproved holders caused a revoke prompt: {state}");
    assert!(state["pending_addresses"].as_array().unwrap().is_empty(), "an unproved copied token claimed a new address: {state}");
}

#[test]
fn two_paired_key_holders_are_both_refused_only_after_the_second_proves_its_key() {
    let fixture = Fixture::new();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[6u8;32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{} {public}", fixture.id)).unwrap();
    let first = fixture.connect("10.76.0.1");
    let offered = fixture.initialize(&first);
    let challenge = &offered["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, "plain").as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let accepted = fixture.call(&first, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature,"channel_binding":"plain"}));
    assert!(accepted.get("result").is_some());
    let second = fixture.connect("10.76.0.2");
    let offered = fixture.initialize(&second);
    assert!(fixture.call(&first, "tools/list", json!({})).get("result").is_some(), "the second holder was counted before proving its key: {offered}");
    let challenge = &offered["result"]["device_challenge"];
    let signature: String = ed25519_dalek::Signer::sign(&signing, device_proof::message(challenge, "plain").as_bytes()).to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    let refused = fixture.call(&second, "initialize", json!({"token":fixture.secret,"nonce":challenge["nonce"],"signature":signature,"channel_binding":"plain"}));
    assert!(refused.get("error").is_some());
    assert!(fixture.call(&first, "tools/list", json!({})).get("error").is_some());
    assert!(second.trust().is_none());
    let state = fixture.provider.admission_control("list", "").unwrap();
    assert!(state["token_conflicts"].as_array().unwrap().iter().any(|row| row["token_id"] == fixture.id && row["revoke_required"] == true), "{state}");
}

#[test]
fn a_device_challenge_supplies_metadata_without_a_server_message_to_sign() {
    let fixture = Fixture::new();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[4u8;32]);
    let public: String = signing.verifying_key().to_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    fixture.provider.admission_control("pair_key", &format!("{} {public}", fixture.id)).unwrap();
    let client = fixture.connect("10.77.0.1");
    let offered = fixture.initialize(&client);
    let challenge = &offered["result"]["device_challenge"];
    assert!(challenge.get("signed_bytes").is_none(), "the server supplied bytes for blind signing: {challenge}");
    assert!(challenge.get("channel_binding").is_none(), "the client was handed a server exporter instead of deriving its own: {challenge}");
    assert_eq!(challenge["proof_version"], 2);
    assert_eq!(challenge["channel_binding_type"], "plain");
    assert!(challenge["nonce"].is_string() && challenge["token_id"].is_string() && challenge["address"].is_string());
}
