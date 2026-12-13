use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ed25519_dalek::{Signer, SigningKey};

pub const KEY_FILE: &str = "dashboard-identity.key";

pub const SIGNED_AS: &str = "resolute-daemon-hello/1";

pub const CHALLENGE_HEADER: &str = "X-Resolute-Challenge";

static HELD: Mutex<Option<(PathBuf, SigningKey)>> = Mutex::new(None);

pub const IN_THE_LINK: &str = "&k=";

pub const ONLY_PROVE: &str = "only_prove";

pub fn the_key_a_link_carries() -> Option<String> {
    let held = HELD.lock().unwrap_or_else(|why| why.into_inner());
    held.as_ref().map(|(_, key)| super::protocol::to_hex(key.verifying_key().as_bytes()))
}

pub fn identity_key_path(root: &Path) -> PathBuf {
    root.join(KEY_FILE)
}

fn fresh_seed() -> Result<[u8; 32], String> {
    use std::io::Read;
    let mut seed = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut seed))
        .map_err(|why| format!("cannot read /dev/urandom for the dashboard identity key: {why}"))?;
    Ok(seed)
}

fn load_or_make(root: &Path) -> Result<SigningKey, String> {
    let path = identity_key_path(root);
    let refused = |why: String| format!("the dashboard identity key cannot be used: {why}. The operator must make it a regular file owned by the account the daemon runs as with mode 0600, or remove it so the daemon makes a new one; a browser that signed in before then refuses this machine until it opens the link `resolute dashboard` prints, which carries the new key");
    match super::dashboard_tls::read_bounded(&path, true).map_err(refused)? {
        Some(bytes) => {
            let text = String::from_utf8(bytes).map_err(|_| refused("it is not text".into()))?;
            let seed: [u8; 32] = super::protocol::from_hex(text.trim())
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| refused("it does not hold a 32-byte key".into()))?;
            Ok(SigningKey::from_bytes(&seed))
        }
        None => {
            let seed = fresh_seed()?;
            crate::storage::atomic::write_replace(&path, super::protocol::to_hex(&seed).as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private)
                .map_err(|why| refused(why.to_string()))?;
            Ok(SigningKey::from_bytes(&seed))
        }
    }
}

pub fn signing_key(root: &Path) -> Result<SigningKey, String> {
    let mut held = HELD.lock().unwrap_or_else(|why| why.into_inner());
    if let Some((at, key)) = held.as_ref()
        && at == root
    {
        return Ok(key.clone());
    }
    let key = load_or_make(root)?;
    *held = Some((root.to_path_buf(), key.clone()));
    Ok(key)
}

pub fn signed_bytes(challenge: &str, origin: &str, outcome: &str) -> Vec<u8> {
    [SIGNED_AS, challenge, origin, outcome].join("\n").into_bytes()
}

pub fn a_challenge(said: &str) -> Option<&str> {
    let said = said.trim();
    (said.len() == 64 && said.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())).then_some(said)
}

pub fn outcome_of(body: &serde_json::Value) -> String {
    if let Some(nonce) = body.get("nonce").and_then(serde_json::Value::as_str) {
        return format!("nonce {nonce}");
    }
    if body.get("token").and_then(serde_json::Value::as_str).is_some_and(|token| !token.is_empty()) {
        return "token".into();
    }
    if body.get("paired") == Some(&serde_json::Value::Bool(false)) {
        return "unpaired".into();
    }
    "refused".into()
}

struct Asked {
    root: PathBuf,
    challenge: String,
    origin: String,
}

thread_local! {
    static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
}

pub struct Answering;

impl Drop for Answering {
    fn drop(&mut self) {
        ASKED.with(|asked| *asked.borrow_mut() = None);
    }
}

pub fn speaks_for(origin: &str, reached: Option<std::net::SocketAddr>, every_loopback_held: impl Fn(u16) -> bool, behind_a_proxy: bool) -> bool {
    let Some(reached) = reached else { return false };
    let Some(name) = super::dashboard::origin_authority(origin).and_then(super::dashboard::authority_name) else { return false };
    match name.parse::<std::net::IpAddr>() {
        Ok(named) => named.to_canonical() == reached.ip().to_canonical(),
        Err(_) if name.eq_ignore_ascii_case("localhost") => every_loopback_held(reached.port()),
        Err(_) => !super::dashboard::host_is_loopback(name) && (behind_a_proxy || !reached.ip().is_loopback()),
    }
}

pub fn answering(root: &Path, challenge: Option<&str>, origin: &str, reached: Option<std::net::SocketAddr>, behind_a_proxy: bool) -> Answering {
    let asked = challenge
        .and_then(a_challenge)
        .filter(|_| speaks_for(origin, reached, super::carried::holds_every_loopback, behind_a_proxy))
        .map(|challenge| Asked { root: root.to_path_buf(), challenge: challenge.to_string(), origin: origin.to_string() });
    ASKED.with(|held| *held.borrow_mut() = asked);
    Answering
}

pub fn signed_copy(body: &serde_json::Value) -> Option<serde_json::Value> {
    let signature = ASKED.with(|asked| {
        let asked = asked.borrow();
        let asked = asked.as_ref()?;
        let key = signing_key(&asked.root).ok()?;
        let signed = key.sign(&signed_bytes(&asked.challenge, &asked.origin, &outcome_of(body)));
        Some(serde_json::json!({
            "key": super::protocol::to_hex(key.verifying_key().as_bytes()),
            "signature": super::protocol::to_hex(&signed.to_bytes()),
        }))
    })?;
    let mut copy = body.clone();
    copy.as_object_mut()?.insert("daemon".into(), signature);
    Some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    fn a_root(tag: &str) -> PathBuf {
        let root = crate::storage::scratch::root().join(format!("page-identity-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn checks(signed: &serde_json::Value, challenge: &str, origin: &str, outcome: &str) -> bool {
        let key: [u8; 32] = super::super::protocol::from_hex(signed["daemon"]["key"].as_str().unwrap()).unwrap().try_into().unwrap();
        let signature: [u8; 64] = super::super::protocol::from_hex(signed["daemon"]["signature"].as_str().unwrap()).unwrap().try_into().unwrap();
        VerifyingKey::from_bytes(&key).unwrap().verify(&signed_bytes(challenge, origin, outcome), &Signature::from_bytes(&signature)).is_ok()
    }

    #[test]
    fn every_hello_answer_is_signed_over_the_pages_challenge_origin_and_outcome() {
        let root = a_root("signed");
        let challenge = "ab".repeat(32);
        let origin = "http://127.0.0.1:1776";
        let signed = {
            let _answering = answering(&root, Some(&challenge), origin, Some("127.0.0.1:1776".parse().unwrap()), false);
            [
                signed_copy(&serde_json::json!({"nonce": "n1", "expires_in": 60})).unwrap(),
                signed_copy(&serde_json::json!({"token": "t1"})).unwrap(),
                signed_copy(&serde_json::json!({"error": "not paired", "paired": false})).unwrap(),
                signed_copy(&serde_json::json!({"error": "full", "again": true})).unwrap(),
            ]
        };
        for (answer, outcome) in signed.iter().zip(["nonce n1", "token", "unpaired", "refused"]) {
            assert!(checks(answer, &challenge, origin, outcome), "the answer {answer} is not signed for outcome {outcome}");
        }
        assert!(!checks(&signed[2], &challenge, origin, "token"), "a signed refusal also verifies as a token answer, so a relay could pass one off as the other");
        assert!(!checks(&signed[1], &"cd".repeat(32), origin, "token"), "a signature verifies for another page's challenge");
        assert!(!checks(&signed[1], &challenge, "http://127.0.0.1:1777", "token"), "a signature verifies for another origin");
        assert_eq!(signed[0]["daemon"]["key"], signed[1]["daemon"]["key"], "the daemon signed two answers with two keys");
        assert!(signed_copy(&serde_json::json!({"token": "outside"})).is_none(), "an answer outside a hello was signed");
        {
            let _answering = answering(&root, Some("not-hex"), origin, Some("127.0.0.1:1776".parse().unwrap()), false);
            assert!(signed_copy(&serde_json::json!({"token": "t"})).is_none(), "a malformed challenge was signed");
        }
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(identity_key_path(&root)).unwrap().permissions().mode() & 0o777, 0o600, "the identity key is readable by others");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_daemon_signs_only_for_the_address_the_page_reached() {
        let at = |text: &str| Some(text.parse::<std::net::SocketAddr>().unwrap());
        let both = |_: u16| true;
        let one = |_: u16| false;
        assert!(speaks_for("http://127.0.0.1:1776", at("127.0.0.1:1776"), one, false), "the control failed: the address the page reached was not signed for");
        assert!(speaks_for("http://[::1]:1776", at("[::1]:1776"), one, false), "the control failed: an IPv6 page that reached ::1 was not signed for");
        assert!(!speaks_for("http://[::1]:1776", at("127.0.0.1:1776"), both, false), "a daemon holding 127.0.0.1 signed for [::1], where another account can listen and pass hellos on");
        assert!(!speaks_for("http://127.0.0.2:1776", at("127.0.0.1:1776"), both, false), "a daemon reached at 127.0.0.1 signed for another loopback address");
        assert!(!speaks_for("http://localhost:1776", at("127.0.0.1:1776"), one, false), "a daemon holding only one loopback family signed for localhost, which the browser may reach on the other");
        assert!(speaks_for("http://localhost:1776", at("127.0.0.1:1776"), both, false), "a daemon holding both loopback families refused to sign for localhost");
        assert!(speaks_for("https://box.local:1776", at("10.0.0.5:1776"), one, false), "the control failed: a page reached by the machine's name was not signed for");
        assert!(!speaks_for("http://127.0.0.1:1776", None, both, false), "an answer with no known listener address was signed");
        assert!(!speaks_for("http://box.local:1776", at("127.0.1.1:1776"), both, false), "a name that resolves to a loopback address was signed for whatever address the connection reached, so another account listening there could pass hellos on with the page's Origin");
        assert!(speaks_for("https://dash.example:8443", at("127.0.0.1:1776"), one, true), "the control failed: a page through a declared front on this machine was not signed for");
        assert!(!speaks_for("https://dash.example:8443", at("127.0.0.1:1776"), one, false), "a name reached over loopback with no declared front was signed for");
    }

    #[test]
    fn the_printed_link_carries_the_daemon_key_and_the_token_is_read_up_to_it() {
        let root = a_root("link");
        signing_key(&root).unwrap();
        let live = crate::daemon::dashboard::Live { bind: "127.0.0.1".into(), port: 1, how: crate::daemon::dashboard::Bound::Preferred, launch: Some("ab".repeat(32)), home: None, fingerprint: None, reissued: None };
        let link = live.launch_url();
        let (_, fragment) = link.split_once(crate::daemon::dashboard::LAUNCH_FRAGMENT).expect("the link carries no launch token");
        let (token, key) = fragment.split_once(IN_THE_LINK).unwrap_or_else(|| panic!("the printed link carries no daemon key, so a browser pinned to an old key can never be moved to this one: {link}"));
        assert_eq!(token, "ab".repeat(32), "the key in the link changed the token");
        assert!(key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()), "the link's key is not a public key: {key}");
        let body = serde_json::json!({ crate::daemon::browser::LAUNCH_FIELD: fragment }).to_string();
        assert_eq!(crate::daemon::browser::launch_field(&body).as_deref(), Some(token), "a launch token sent with the key behind it was not read up to the key, so every reader that sends the whole fragment would be refused");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_printed_link_carries_the_key_only_where_the_daemon_signs() {
        let root = a_root("localhost-link");
        signing_key(&root).unwrap();
        let at = |bind: &str| crate::daemon::dashboard::Live { bind: bind.into(), port: 1, how: crate::daemon::dashboard::Bound::Preferred, launch: Some("ab".repeat(32)), home: None, fingerprint: None, reissued: None };
        let numeric = at("127.0.0.1").launch_url();
        assert!(numeric.contains(IN_THE_LINK), "the control failed: a link to 127.0.0.1, which the daemon signs for, carries no key: {numeric}");
        let named = at("localhost");
        assert!(!named.signs_where_it_points(), "with dashboard.bind = localhost, which holds one loopback family, the link is said to point where the daemon signs");
        let link = named.launch_url();
        assert!(!link.contains(IN_THE_LINK), "with dashboard.bind = localhost the printed link carries the daemon key although the daemon never signs for localhost, so every browser that opens it is refused as another machine: {link}");
        assert!(link.contains(&format!("{}{}", crate::daemon::dashboard::LAUNCH_FRAGMENT, "ab".repeat(32))), "the link for a localhost bind lost its launch token: {link}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_identity_key_stays_on_this_machine_and_out_of_every_backup() {
        assert!(crate::backup::stays_on_this_machine(std::path::Path::new(KEY_FILE)), "a backup carries the dashboard identity key, so whoever holds the backup can sign as this daemon to every pinned page");
        assert!(crate::backup::stays_on_this_machine(std::path::Path::new(crate::daemon::dashboard_tls::KEY_FILE)), "the control failed: the TLS key is not on the list either");
    }

    #[test]
    fn the_identity_key_survives_a_restart_and_a_readable_one_is_refused() {
        let root = a_root("kept");
        let first = load_or_make(&root).unwrap().verifying_key();
        assert_eq!(load_or_make(&root).unwrap().verifying_key(), first, "a restart made a new identity, so every pinned page would refuse the daemon");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(identity_key_path(&root), std::fs::Permissions::from_mode(0o644)).unwrap();
        let refused = load_or_make(&root).expect_err("an identity key others can read was used");
        assert!(refused.contains("0600") && refused.contains("operator must"), "the refusal does not say who fixes it and how: {refused}");
        let _ = std::fs::remove_dir_all(root);
    }
}
