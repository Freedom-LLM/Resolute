mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use common::Fixture;
use resolute::daemon::{browser, dashboard};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

const ORIGIN: &str = "http://resolute-box:1776";

struct Door {
    fixture: Fixture,
    server: dashboard::Server,
}

impl Door {
    fn open(tag: &str) -> Self {
        Self::open_at(tag, "127.0.0.1")
    }

    fn open_at(tag: &str, bind: &str) -> Self {
        let fixture = Fixture::new(tag);
        resolute::daemon::credentials::set_the_password(&fixture.home(), "correct horse battery").unwrap();
        let layout = Layout::at(fixture.home());
        let registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
        let mcp = Arc::new(resolute::mcp::listen::Control::new(registry.clone(), layout.clone(), resolute::mcp::provider::Settings::default(), Policy::default()));
        let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
        stores.ensure().unwrap();
        let access = Arc::new(browser::Access::new(browser::mint().unwrap(), browser::UNREACHED_GRACE));
        let surface = Arc::new(browser::Surface { registry, mcp, stores, policy: Policy::default(), access });
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let server = dashboard::serve_where(&dashboard::Reachable::at(bind, "resolute-box"), Some(0), log, Some(surface)).unwrap();
        Self { fixture, server }
    }

    fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        self.post_from("127.0.0.1", path, body)
    }

    fn post_from(&self, address: &str, path: &str, body: &Value) -> (u16, Value) {
        let body = body.to_string();
        let mut wire = from_the_address(address.parse().expect("an IPv4 source"), self.server.port);
        wire.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        write!(
            wire,
            "POST {path} HTTP/1.1\r\nHost: resolute-box:1776\r\nOrigin: {ORIGIN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        let _ = wire.read_to_string(&mut reply);
        let status = reply.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
        let parsed = reply.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or(Value::Null);
        (status, parsed)
    }

    fn paired(&self, sign_in_key: Option<&ed25519_dalek::SigningKey>) -> Value {
        let mut asked = json!({"label": "Tablet"});
        if let Some(key) = sign_in_key {
            asked["sign_in_key"] = json!(hex(key.verifying_key().as_bytes()));
        }
        let (_, asked) = self.post("/api/pair", &asked);
        let pairing = asked["pairing"].as_str().unwrap_or_else(|| panic!("no pairing was handed back: {asked}")).to_string();
        let code = asked["code"].as_str().expect("no code was shown").to_string();
        let approved = self.fixture.cli(&["devices", "approve", &code]);
        assert!(approved.ok, "the device was not paired:\n{}", approved.all());
        let (_, after) = self.post("/api/pair/wait", &json!({"pairing": pairing}));
        assert_eq!(after["approved"], true, "the pairing was not approved: {after}");
        after
    }

    fn signed_hello(&self, device_id: &str, key: &ed25519_dalek::SigningKey) -> (Value, (u16, Value)) {
        let (_, challenge) = self.post("/api/hello", &json!({"device_id": device_id}));
        let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
        let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
        let signature = hex(&ed25519_dalek::Signer::sign(key, message.as_bytes()).to_bytes());
        let body = json!({"device_id": device_id, "nonce": nonce, "signature": signature});
        let answer = self.post("/api/hello", &body);
        (body, answer)
    }
}

fn from_the_address(source: std::net::Ipv4Addr, port: u16) -> TcpStream {
    use std::os::fd::FromRawFd;
    let at = |ip: std::net::Ipv4Addr, port: u16| libc::sockaddr_in { sin_family: libc::AF_INET as libc::sa_family_t, sin_port: port.to_be(), sin_addr: libc::in_addr { s_addr: u32::from(ip).to_be() }, sin_zero: [0; 8] };
    let length = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
    let local = at(source, 0);
    let remote = at(std::net::Ipv4Addr::LOCALHOST, port);
    // SAFETY: the descriptor is fresh and owned here, and both addresses live across the calls that read them.
    unsafe {
        let socket = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        assert!(socket >= 0, "a socket could not be made");
        assert_eq!(libc::bind(socket, (&local as *const libc::sockaddr_in).cast(), length), 0, "the socket could not take the source address {source}");
        assert_eq!(libc::connect(socket, (&remote as *const libc::sockaddr_in).cast(), length), 0, "the socket could not reach the door");
        TcpStream::from_raw_fd(socket)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn a_key(seed: u8) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[seed; 32])
}

fn signed_in(answer: &(u16, Value)) -> bool {
    answer.0 == 200 && answer.1["token"].as_str().is_some_and(|token| !token.is_empty())
}

#[test]
fn a_captured_sign_in_replayed_from_another_client_is_refused() {
    let door = Door::open("hello-replay");
    let key = a_key(7);
    let handed = door.paired(Some(&key));
    let (captured, first) = match (handed["device"].as_str(), handed["device_id"].as_str()) {
        (Some(secret), _) => {
            let body = json!({"device": secret});
            let answer = door.post("/api/hello", &body);
            (body, answer)
        }
        (None, Some(device_id)) => door.signed_hello(device_id, &key),
        (None, None) => panic!("pairing named no device and handed it nothing to sign in with: {handed}"),
    };
    assert!(signed_in(&first), "the control failed: the device's own sign-in was refused: {first:?}");
    let replayed = door.post("/api/hello", &captured);
    assert!(!signed_in(&replayed), "a sign-in seen on the network, sent again from another client, was let in: {captured} -> {replayed:?}");
    assert!(handed.get("device").is_none(), "pairing handed the device a secret to send at every sign-in: {handed}");
}

#[test]
fn a_signature_over_a_spent_nonce_is_refused() {
    let door = Door::open("hello-spent");
    let key = a_key(9);
    let handed = door.paired(Some(&key));
    let device_id = handed["device_id"].as_str().unwrap_or_default().to_string();
    let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
    let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
    let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
    let signature = hex(&ed25519_dalek::Signer::sign(&key, message.as_bytes()).to_bytes());
    let fresh = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signature}));
    assert!(signed_in(&fresh), "the control failed: a signature over a fresh nonce did not sign in: {fresh:?}");
    let resigned = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signature}));
    assert!(!signed_in(&resigned), "a signature over a nonce already spent signed in again: {resigned:?}");
    let other = a_key(10);
    let (_, forged) = door.signed_hello(&device_id, &other);
    assert!(!signed_in(&forged), "a key the device never enrolled signed in as it: {forged:?}");
    let book = std::fs::read_to_string(resolute::daemon::devices::book_path(&door.fixture.home())).unwrap();
    assert!(!book.contains(&hex(&key.to_bytes())), "the device book holds the device's private key");
}

#[test]
fn a_device_paired_before_signs_in_once_by_its_secret_and_enrolls_its_key() {
    let door = Door::open("hello-migrates");
    let handed = door.paired(None);
    let secret = handed["device"].as_str().unwrap_or_else(|| panic!("the control failed: a device paired by an older page got no secret: {handed}")).to_string();
    let key = a_key(11);
    let migrated = door.post("/api/hello", &json!({"device": secret, "sign_in_key": hex(key.verifying_key().as_bytes())}));
    assert!(signed_in(&migrated), "a device paired before signing by key could not sign in by its secret once: {migrated:?}");
    let device_id = migrated.1["this_device"].as_str().unwrap_or_default().to_string();
    let (_, by_key) = door.signed_hello(&device_id, &key);
    assert!(signed_in(&by_key), "the key enrolled while signing in by the secret does not sign the device in: {by_key:?}");
    let again = door.post("/api/hello", &json!({"device": secret, "sign_in_key": hex(a_key(12).verifying_key().as_bytes())}));
    assert!(!signed_in(&again), "the old secret enrolled a second key after the device had moved to its own: {again:?}");
}

#[test]
fn a_migrated_devices_old_secret_is_refused() {
    let door = Door::open("hello-old-secret");
    let handed = door.paired(None);
    let secret = handed["device"].as_str().unwrap_or_default().to_string();
    let key = a_key(13);
    let migrated = door.post("/api/hello", &json!({"device": secret, "sign_in_key": hex(key.verifying_key().as_bytes())}));
    assert!(signed_in(&migrated), "the control failed: the device did not migrate: {migrated:?}");
    let replayed = door.post("/api/hello", &json!({"device": secret}));
    assert!(!signed_in(&replayed), "the secret of a device that signs in by its key still signs in: {replayed:?}");
    let said = replayed.1["error"].as_str().unwrap_or_default();
    assert!(said.contains("When a device's sign-in is refused"), "the refusal does not name where the manual says what to do: {replayed:?}");
}

#[test]
fn the_page_signs_in_by_its_key_and_sends_an_old_secret_only_to_enroll_one() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/device-hello.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the device sign-in harness starts"),
    );
    let output = held.output().expect("the device sign-in harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "the harness passed without saying what it measured: {said}");
}

#[test]
fn hellos_asked_from_another_address_do_not_evict_the_devices_own() {
    let door = Door::open_at("hello-evict", "0.0.0.0");
    let key = a_key(31);
    let handed = door.paired(Some(&key));
    let device_id = handed["device_id"].as_str().expect("a key-paired device is named").to_string();
    let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
    let nonce = challenge["nonce"].as_str().expect("the device was given a nonce").to_string();
    for _ in 0..10 {
        let (status, _) = door.post_from("127.0.0.2", "/api/hello", &json!({"device_id": device_id}));
        assert_eq!(status, 200, "the control failed: another address could not ask for a hello");
    }
    let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
    let signature = hex(&ed25519_dalek::Signer::sign(&key, message.as_bytes()).to_bytes());
    let answer = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signature}));
    assert!(signed_in(&answer), "another address asking for hellos with only the device's id evicted the device's own nonce, so it can be kept from signing in: {answer:?}");
}

#[test]
fn a_hello_for_a_device_id_nobody_paired_is_answered_as_one_for_a_paired_device() {
    let door = Door::open("hello-shape");
    let key = a_key(32);
    let handed = door.paired(Some(&key));
    let device_id = handed["device_id"].as_str().expect("a key-paired device is named").to_string();
    let (known_status, known) = door.post("/api/hello", &json!({"device_id": device_id}));
    let (unknown_status, unknown) = door.post("/api/hello", &json!({"device_id": "0123456789ab"}));
    let shape = |answer: &Value| answer.as_object().map(|fields| fields.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    assert_eq!(known_status, 200, "the control failed: a paired device was not given a hello: {known}");
    assert_eq!((unknown_status, shape(&unknown)), (known_status, shape(&known)), "a hello for a device id nobody paired is answered differently, so anyone can tell which device ids exist: {unknown} against {known}");
    let nonce = unknown["nonce"].as_str().unwrap_or_default();
    let message = format!("resolute-device-hello/1\n{nonce}\n0123456789ab\n{ORIGIN}");
    let signature = hex(&ed25519_dalek::Signer::sign(&key, message.as_bytes()).to_bytes());
    let (status, refused) = door.post("/api/hello", &json!({"device_id": "0123456789ab", "nonce": nonce, "signature": signature}));
    assert_eq!((status, refused["paired"].clone()), (403, json!(false)), "a sign-in for a device id nobody paired was not refused as not paired: {refused}");
}

#[test]
fn a_pairing_id_is_compared_in_constant_time_wherever_it_is_matched() {
    let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/devices.rs")).expect("the device book source");
    let plain: Vec<&str> = source.lines().filter(|line| line.contains("row.id == pairing") || line.contains("pairing == row.id")).collect();
    assert!(source.contains("same_secret(&row.id, pairing)"), "the control failed: the device book matches no pairing id in constant time");
    assert!(plain.is_empty(), "a pairing id, which is a secret until approval, is compared with == where its neighbors use same_secret: {plain:?}");
}

#[test]
fn a_page_retries_an_unanswered_sign_in_with_the_key_it_prepared() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    assert!(root.join("dashboard/node_modules/typescript").is_dir(), "dashboard/node_modules/typescript is not there, and the page harness compiles the page with it. crates/resolute/ops/build-dashboard.sh installs what the page needs.");
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/sign-in-retry.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the sign-in retry harness starts"),
    );
    let result = held.output().expect("the sign-in retry harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 10, "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn one_address_asking_hellos_for_ids_it_made_up_or_knows_cannot_keep_a_device_out() {
    let door = Door::open_at("hello-flood", "0.0.0.0");
    let key = a_key(33);
    let device_id = door.paired(Some(&key))["device_id"].as_str().expect("a key-paired device is named").to_string();
    let other = a_key(34);
    let other_id = door.paired(Some(&other))["device_id"].as_str().expect("a second key-paired device is named").to_string();
    let (first, _) = door.post_from("127.0.0.2", "/api/hello", &json!({"device_id": "000000000000"}));
    assert_eq!(first, 200, "the control failed: a hello for a made-up id was not answered");
    for n in 1..1100u32 {
        door.post_from("127.0.0.2", "/api/hello", &json!({"device_id": format!("{n:012x}")}));
    }
    for n in 0..100 {
        let asked = if n % 2 == 0 { &device_id } else { &other_id };
        door.post_from("127.0.0.2", "/api/hello", &json!({"device_id": asked}));
    }
    let (status, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
    assert_eq!(status, 200, "one address asking hellos for ids it made up or knew filled the table, so a paired device is held out: {challenge}");
    let nonce = challenge["nonce"].as_str().unwrap_or_default();
    let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
    let signature = hex(&ed25519_dalek::Signer::sign(&key, message.as_bytes()).to_bytes());
    let answer = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signature}));
    assert!(signed_in(&answer), "after one address flooded hellos, the paired device could not sign in: {answer:?}");
}

fn p256_key() -> (ring::signature::EcdsaKeyPair, String) {
    let random = ring::rand::SystemRandom::new();
    let document = ring::signature::EcdsaKeyPair::generate_pkcs8(&ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING, &random).expect("a P-256 key");
    let pair = ring::signature::EcdsaKeyPair::from_pkcs8(&ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref(), &random).expect("the P-256 key reads back");
    let public = format!("p256:{}", hex(ring::signature::KeyPair::public_key(&pair).as_ref()));
    (pair, public)
}

fn signed_with_p256(pair: &ring::signature::EcdsaKeyPair, message: &str) -> String {
    hex(pair.sign(&ring::rand::SystemRandom::new(), message.as_bytes()).expect("a P-256 signature").as_ref())
}

#[test]
fn a_device_whose_browser_has_only_p256_pairs_and_signs_in_with_it() {
    let door = Door::open("hello-p256");
    let (pair, public) = p256_key();
    let (_, asked) = door.post("/api/pair", &json!({"label": "Tablet", "sign_in_key": public}));
    let pairing = asked["pairing"].as_str().unwrap_or_else(|| panic!("a P-256 sign-in key was refused at pairing: {asked}")).to_string();
    let code = asked["code"].as_str().expect("a code").to_string();
    assert!(door.fixture.cli(&["devices", "approve", &code]).ok, "the device was not approved");
    let (_, after) = door.post("/api/pair/wait", &json!({"pairing": pairing}));
    let device_id = after["device_id"].as_str().unwrap_or_else(|| panic!("a P-256 device was not named: {after}")).to_string();
    let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
    let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
    let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
    let answer = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signed_with_p256(&pair, &message)}));
    assert!(signed_in(&answer), "a device signing with its P-256 key was refused: {answer:?}");
    let (other, _) = p256_key();
    let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
    let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
    let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
    let forged = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signed_with_p256(&other, &message)}));
    assert!(!signed_in(&forged), "a P-256 key the device never enrolled signed in as it: {forged:?}");
}

#[test]
fn a_device_moves_to_a_new_key_in_a_signed_sign_in_until_its_page_is_heard() {
    let door = Door::open("hello-move");
    let old = a_key(41);
    let device_id = door.paired(Some(&old))["device_id"].as_str().expect("a key-paired device").to_string();
    let (new, public) = p256_key();
    let move_by = |key: &ed25519_dalek::SigningKey| {
        let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
        let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
        let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}\n{public}");
        let signature = hex(&ed25519_dalek::Signer::sign(key, message.as_bytes()).to_bytes());
        door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signature, "sign_in_key": public}))
    };
    for attempt in 1..=3 {
        let moved = move_by(&old);
        assert!(signed_in(&moved), "a device moving to a new key, whose answers never reached it, was refused on attempt {attempt}: {moved:?}");
    }
    let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
    let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
    let message = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
    let by_the_new = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signed_with_p256(&new, &message)}));
    assert!(signed_in(&by_the_new), "the key the device moved to does not sign it in: {by_the_new:?}");
    let replayed = move_by(&old);
    assert!(!signed_in(&replayed), "the old key still signs in after the new one was used, so a copied old key is still good: {replayed:?}");
    let book = std::fs::read_to_string(resolute::daemon::devices::book_path(&door.fixture.home())).unwrap();
    assert!(!book.contains(&hex(old.verifying_key().as_bytes())), "the device book still holds the key the device moved away from");
    let door = Door::open("hello-move-heard");
    let old = a_key(42);
    let device_id = door.paired(Some(&old))["device_id"].as_str().expect("a key-paired device").to_string();
    let (_, public) = p256_key();
    let sign_in = |with: Option<&str>| {
        let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
        let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
        let message = match with { Some(key) => format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}\n{key}"), None => format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}") };
        let signature = hex(&ed25519_dalek::Signer::sign(&old, message.as_bytes()).to_bytes());
        let mut body = json!({"device_id": device_id, "nonce": nonce, "signature": signature});
        if let Some(key) = with { body["sign_in_key"] = json!(key); }
        door.post("/api/hello", &body)
    };
    let moved = sign_in(Some(&public));
    let token = moved.1["token"].as_str().unwrap_or_else(|| panic!("the control failed: the move was refused: {moved:?}")).to_string();
    assert_eq!(door.post("/api/call", &json!({"type": "list"})).0, 401, "the control failed: a call without the token was taken");
    let called = call_with(&door, &token);
    assert_eq!(called, 200, "the control failed: the moved page could not call the daemon");
    let after = sign_in(Some(&public));
    assert!(!signed_in(&after), "the old key still signed in after the moved page was heard from, so a copied old key is still good: {after:?}");
}

fn call_with(door: &Door, token: &str) -> u16 {
    common::dashboard_password::unlock(&format!("127.0.0.1:{}",door.server.port), "resolute-box:1776", &json!({"token":token,"password_required":true,"password_set":true}));
    let body = json!({"type": "list"}).to_string();
    let mut wire = TcpStream::connect(("127.0.0.1", door.server.port)).unwrap();
    wire.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    write!(wire, "POST /api/call HTTP/1.1\r\nHost: resolute-box:1776\r\nOrigin: {ORIGIN}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut reply = String::new();
    let _ = wire.read_to_string(&mut reply);
    reply.split_whitespace().nth(1).and_then(|code| code.parse().ok()).unwrap_or(0)
}

#[test]
fn a_page_keeps_its_sign_in_key_where_no_page_script_can_read_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/sign-in-key.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the sign-in key harness starts"),
    );
    let result = held.output().expect("the sign-in key harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 5, "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn a_move_whose_new_key_was_changed_on_the_way_is_refused() {
    let door = Door::open("hello-move-tampered");
    let old = a_key(43);
    let device_id = door.paired(Some(&old))["device_id"].as_str().expect("a key-paired device").to_string();
    let (_, meant) = p256_key();
    let (_, planted) = p256_key();
    for signed_with_the_key in [true, false] {
        let (_, challenge) = door.post("/api/hello", &json!({"device_id": device_id}));
        let nonce = challenge["nonce"].as_str().unwrap_or_default().to_string();
        let lines = format!("resolute-device-hello/1\n{nonce}\n{device_id}\n{ORIGIN}");
        let message = if signed_with_the_key { format!("{lines}\n{meant}") } else { lines };
        let signature = hex(&ed25519_dalek::Signer::sign(&old, message.as_bytes()).to_bytes());
        let tampered = door.post("/api/hello", &json!({"device_id": device_id, "nonce": nonce, "signature": signature, "sign_in_key": planted}));
        assert!(!signed_in(&tampered), "a sign-in whose new key was swapped on the way moved the device to a key the device never made (signed {}): {tampered:?}", if signed_with_the_key { "with its new key" } else { "without one" });
    }
    let (_, again) = door.signed_hello(&device_id, &old);
    assert!(signed_in(&again), "after a refused tampered move the device's own key no longer signs it in: {again:?}");
    let book = std::fs::read_to_string(resolute::daemon::devices::book_path(&door.fixture.home())).unwrap();
    assert!(!book.contains(&planted), "the planted key reached the device book");
}

#[test]
fn an_unused_devices_signed_page_sign_in_expires_after_thirty_days() {
    let door = Door::open("hello-expired-device");
    let key = a_key(23);
    let handed = door.paired(Some(&key));
    let id = handed["device_id"].as_str().unwrap().to_string();
    let (_, fresh) = door.signed_hello(&id, &key);
    assert!(signed_in(&fresh), "the freshly paired device did not sign in: {fresh:?}");
    let path = resolute::daemon::devices::book_path(&door.fixture.home());
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let age = |seconds: i64| {
        let mut book: Value = serde_json::from_str(&common::reads::must_read(&path)).unwrap();
        let row = book["paired"].as_array_mut().unwrap().iter_mut().find(|row| row["id"] == id).unwrap();
        row["last_seen"] = json!(at - seconds);
        row["paired_at"] = json!(at - seconds);
        std::fs::write(&path, serde_json::to_vec(&book).unwrap()).unwrap();
    };
    age(29 * 24 * 60 * 60);
    let (_, recent) = door.signed_hello(&id, &key);
    assert!(signed_in(&recent), "a device used within thirty days expired early: {recent:?}");
    age(30 * 24 * 60 * 60 + 60);
    let (_, expired) = door.signed_hello(&id, &key);
    assert!(!signed_in(&expired), "a device unused past its pairing lifetime signed in: {expired:?}");
    assert!(expired.1.to_string().contains(resolute::daemon::devices::UNUSED_TOO_LONG), "the page did not explain how to pair again: {expired:?}");
    assert_eq!(resolute::daemon::devices::still_paired(&door.fixture.home(), &id), Ok(false));
}
