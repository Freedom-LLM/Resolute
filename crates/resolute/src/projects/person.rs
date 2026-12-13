use curve25519_dalek::montgomery::MontgomeryPoint;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use ring::aead;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const STORE_DIR: &str = "person";
pub const STORE_FILE: &str = "keys.json";
const STORE_FORMAT: u64 = 1;
const MOST_STORE_BYTES: u64 = 4096;
const MOST_STORE_ROUNDS: u32 = 4 * crate::daemon::credentials::ITERATIONS;
const MEMBER_ID_DOMAIN: &[u8] = b"resolute projects member id v1\0";
const CERTIFICATE_DOMAIN: &[u8] = b"resolute projects x25519 key certified by the person key v1\0";
const STORE_KEY_DOMAIN: &[u8] = b"resolute person store key v1\0";
const SEALED_KEYS_DOMAIN: &[u8] = b"resolute person keys v1\0";
const DETECTOR_DOMAIN: &[u8] = b"resolute person private key detector v1\0";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Public {
    signing: [u8; 32],
    encryption: [u8; 32],
    certificate: [u8; 64],
}

impl Public {
    pub fn member_id(&self) -> String {
        let mut named = MEMBER_ID_DOMAIN.to_vec();
        named.extend_from_slice(&self.signing);
        as_hex(ring::digest::digest(&ring::digest::SHA256, &named).as_ref())
    }

    fn certificate_holds(&self) -> Result<(), String> {
        let refused = |what: &str| {
            format!("The X25519 key of member {} is not certified by its person key: {what}. Nothing signed by or encrypted to it is trusted. The member must be invited again from a working installation.", self.member_id())
        };
        let signer = VerifyingKey::from_bytes(&self.signing).map_err(|_| refused("the person key is not a valid Ed25519 key"))?;
        if signer.is_weak() {
            return Err(refused("the person key is a small-order Ed25519 point"));
        }
        signer
            .verify_strict(&certificate_statement(&self.signing, &self.encryption), &Signature::from_bytes(&self.certificate))
            .map_err(|_| refused("the certificate signature does not verify"))?;
        match MontgomeryPoint(self.encryption).to_edwards(0) {
            Some(point) if point.is_small_order() => Err(refused("the X25519 key is a small-order point")),
            Some(point) if point.to_montgomery().to_bytes() != self.encryption => Err(refused("the X25519 key is not in its one canonical encoding")),
            Some(_) => Ok(()),
            None => Err(refused("the X25519 key is not a point on the curve")),
        }
    }
}

pub struct Unlocked {
    signing: SigningKey,
    encryption: Zeroizing<[u8; 32]>,
    public: Public,
}

impl Unlocked {
    fn matches_its_public_keys(&self) -> bool {
        self.signing.verifying_key().to_bytes() == self.public.signing && MontgomeryPoint::mul_base_clamped(*self.encryption).to_bytes() == self.public.encryption
    }
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Unlocked {{ member: {} }}", self.public.member_id())
    }
}

pub fn detector_of(secret: &[u8; 32]) -> [u8; 32] {
    let mut named = DETECTOR_DOMAIN.to_vec();
    named.extend_from_slice(secret);
    let mut detector = [0u8; 32];
    detector.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, &named).as_ref());
    detector
}

pub fn detectors_at(home: &Path) -> Result<Vec<[u8; 32]>, String> {
    let unreadable = |why: String| {
        format!(
            "The person key store {} exists, but its detectors cannot be read ({why}), so a planted copy of this installation's private key is not recognized in tool output, logs or pages. The operator repairs the store or restores it from an encrypted backup taken before the damage; until then the key does not sign either.",
            person_key_path(home).display()
        )
    };
    let Some((_, stored)) = read_store(home).map_err(unreadable)? else {
        return Ok(Vec::new());
    };
    let listed = stored["detectors"].as_array().ok_or_else(|| unreadable("the store lists no detectors".into()))?;
    let detectors: Vec<[u8; 32]> = listed.iter().filter_map(|held| hex_of_length::<32>(held.as_str())).collect();
    if detectors.len() != 2 || listed.len() != 2 {
        return Err(unreadable("the detectors are not two 32-byte values".into()));
    }
    Ok(detectors)
}

const MOST_SLID_BYTES: usize = 256 * 1024;

pub fn bytes_hold_a_held_key(bytes: &[u8], held: &[[u8; 32]]) -> bool {
    if bytes.len() < 32 {
        return false;
    }
    let step = if bytes.len() <= MOST_SLID_BYTES { 1 } else { 32 };
    (0..=bytes.len() - 32).step_by(step).any(|at| bytes[at..at + 32].try_into().is_ok_and(|window: [u8; 32]| held.contains(&detector_of(&window))))
}

pub fn hex_digits_hold_a_held_key(digits: &[u8], held: &[[u8; 32]]) -> bool {
    (0..2).any(|parity| {
        let bytes: Vec<u8> = digits[parity.min(digits.len())..]
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|pair| std::str::from_utf8(pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok()))
            .collect();
        bytes_hold_a_held_key(&bytes, held)
    })
}

pub fn base64_run_holds_a_held_key(run: &str, held: &[[u8; 32]]) -> bool {
    use base64::Engine;
    let edge = |from_start: bool, length: usize| -> Option<&str> {
        if run.len() < length {
            return None;
        }
        if from_start { run.get(..length) } else { run.get(run.len() - length..) }
    };
    let mut pieces = vec![run];
    for length in [43, 44, 86, 88] {
        pieces.extend(edge(true, length));
        pieces.extend(edge(false, length));
    }
    pieces.into_iter().map(|piece| piece.trim_end_matches('=')).filter(|piece| piece.len() == 43 || piece.len() == 86).any(|piece| {
        [base64::engine::general_purpose::STANDARD_NO_PAD, base64::engine::general_purpose::URL_SAFE_NO_PAD]
            .iter()
            .filter_map(|engine| engine.decode(piece).ok())
            .any(|bytes| bytes.as_chunks::<32>().0.iter().any(|window| held.contains(&detector_of(window))))
    })
}

fn certificate_statement(signing: &[u8; 32], encryption: &[u8; 32]) -> Vec<u8> {
    framed(CERTIFICATE_DOMAIN, &[signing, encryption])
}

fn framed(domain: &[u8], fields: &[&[u8]]) -> Vec<u8> {
    let mut framed = domain.to_vec();
    for field in fields {
        framed.extend_from_slice(&(field.len() as u64).to_be_bytes());
        framed.extend_from_slice(field);
    }
    framed
}

fn as_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_of_length<const N: usize>(text: Option<&str>) -> Option<[u8; N]> {
    let text = text?;
    if text.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (at, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn hex_bytes(text: Option<&str>) -> Option<Vec<u8>> {
    let text = text?;
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

fn fresh_random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "This machine gave no random bytes, so no person key was made or changed. The Linux administrator must repair the system random source.".to_string())?;
    Ok(bytes)
}

fn person_key_path(home: &Path) -> PathBuf {
    home.join(STORE_DIR).join(STORE_FILE)
}

fn wrapping_key_from(password: &str, salt: &[u8], rounds: NonZeroU32) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt, password.as_bytes(), key.as_mut());
    key
}

fn seal_with(key: &[u8; 32], bound: &[u8], plain: &[u8]) -> Result<([u8; 12], Vec<u8>), String> {
    let nonce = fresh_random::<12>()?;
    let sealing = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| "The person key store could not be sealed.".to_string())?);
    let mut body = plain.to_vec();
    sealing
        .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(bound), &mut body)
        .map_err(|_| "The person key store could not be sealed.".to_string())?;
    Ok((nonce, body))
}

fn open_sealed(key: &[u8; 32], bound: &[u8], nonce: [u8; 12], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let opening = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).ok()?);
    let mut body = Zeroizing::new(sealed.to_vec());
    let plain = opening.open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(bound), body.as_mut_slice()).ok()?;
    Some(Zeroizing::new(plain.to_vec()))
}

fn store_key_bound(member_id: &str) -> Vec<u8> {
    let mut bound = STORE_KEY_DOMAIN.to_vec();
    bound.extend_from_slice(member_id.as_bytes());
    bound
}

fn sealed_keys_bound(public: &Public) -> Vec<u8> {
    let mut bound = SEALED_KEYS_DOMAIN.to_vec();
    bound.extend_from_slice(&public.signing);
    bound.extend_from_slice(&public.encryption);
    bound.extend_from_slice(&public.certificate);
    bound
}

fn certified(signing: &SigningKey, encryption: &[u8; 32]) -> Public {
    let signing_public = signing.verifying_key().to_bytes();
    let encryption_public = MontgomeryPoint::mul_base_clamped(*encryption).to_bytes();
    let certificate = signing.sign(&certificate_statement(&signing_public, &encryption_public)).to_bytes();
    Public { signing: signing_public, encryption: encryption_public, certificate }
}

fn wrapped_store_key(store_key: &[u8; 32], password: &str, member_id: &str) -> Result<Value, String> {
    let salt = fresh_random::<16>()?;
    let rounds = crate::daemon::credentials::ITERATIONS;
    let wrapping = wrapping_key_from(password, &salt, NonZeroU32::new(rounds).unwrap_or(NonZeroU32::MIN));
    let (nonce, sealed) = seal_with(&wrapping, &store_key_bound(member_id), store_key)?;
    Ok(json!({
        "kdf": "pbkdf2-sha256",
        "iterations": rounds,
        "salt": as_hex(&salt),
        "nonce": as_hex(&nonce),
        "sealed": as_hex(&sealed),
    }))
}

fn store_text(public: &Public, detectors: [[u8; 32]; 2], wrapped: Value, keys_nonce: [u8; 12], sealed_keys: &[u8]) -> Vec<u8> {
    json!({
        "format": STORE_FORMAT,
        "detectors": [as_hex(&detectors[0]), as_hex(&detectors[1])],
        "member_id": public.member_id(),
        "signing_public": as_hex(&public.signing),
        "encryption_public": as_hex(&public.encryption),
        "certificate": as_hex(&public.certificate),
        "wrapped_store_key": wrapped,
        "keys": { "nonce": as_hex(&keys_nonce), "sealed": as_hex(sealed_keys) },
    })
    .to_string()
    .into_bytes()
}

fn damaged_store(home: &Path, what: &str) -> String {
    format!(
        "The person key store {} is damaged ({what}), so this installation cannot sign or decrypt for Projects. Nothing was signed. The operator can restore the file from an encrypted backup taken before the damage; without one, this installation needs a new person key and a fresh invite to each project.",
        person_key_path(home).display()
    )
}

fn sealed_under_another_password(home: &Path) -> String {
    format!(
        "The person key store {} does not open with the current user password: it was sealed under an earlier one, which happens when the password was reset without the old one, or set anew after a restore onto another machine. Nothing was signed. The operator can run `{}` and supply the earlier Projects key password when asked, then choose the desired sign-in password so this key is rewrapped. The operator can also restore the store from an encrypted backup; otherwise this installation needs a new person key and a fresh invite to each project.",
        person_key_path(home).display(),
        crate::daemon::credentials::reset_command()
    )
}

fn stored_public(home: &Path, stored: &Value) -> Result<Public, String> {
    if stored["format"].as_u64() != Some(STORE_FORMAT) {
        return Err(damaged_store(home, "its format is not one this version reads"));
    }
    let public = Public {
        signing: hex_of_length(stored["signing_public"].as_str()).ok_or_else(|| damaged_store(home, "the person key is unreadable"))?,
        encryption: hex_of_length(stored["encryption_public"].as_str()).ok_or_else(|| damaged_store(home, "the X25519 key is unreadable"))?,
        certificate: hex_of_length(stored["certificate"].as_str()).ok_or_else(|| damaged_store(home, "the certificate is unreadable"))?,
    };
    if stored["member_id"].as_str() != Some(public.member_id().as_str()) {
        return Err(damaged_store(home, "the member id is not the person key's fingerprint"));
    }
    public.certificate_holds().map_err(|why| damaged_store(home, &why))?;
    Ok(public)
}

fn opened_store_key(home: &Path, stored: &Value, public: &Public, password: &str) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
    let wrapped = &stored["wrapped_store_key"];
    let unreadable = || damaged_store(home, "the wrapped store key is unreadable");
    if wrapped["kdf"].as_str() != Some("pbkdf2-sha256") {
        return Err(unreadable());
    }
    let rounds = wrapped["iterations"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n <= MOST_STORE_ROUNDS).and_then(NonZeroU32::new).ok_or_else(unreadable)?;
    let salt = hex_of_length::<16>(wrapped["salt"].as_str()).ok_or_else(unreadable)?;
    let nonce = hex_of_length::<12>(wrapped["nonce"].as_str()).ok_or_else(unreadable)?;
    let sealed = hex_bytes(wrapped["sealed"].as_str()).ok_or_else(unreadable)?;
    let wrapping = wrapping_key_from(password, &salt, rounds);
    let Some(opened) = open_sealed(&wrapping, &store_key_bound(&public.member_id()), nonce, &sealed) else {
        return Ok(None);
    };
    let mut store_key = Zeroizing::new([0u8; 32]);
    if opened.len() != store_key.len() {
        return Err(damaged_store(home, "the store key has the wrong length"));
    }
    store_key.copy_from_slice(&opened);
    Ok(Some(store_key))
}

fn read_store(home: &Path) -> Result<Option<(Vec<u8>, Value)>, String> {
    let path = person_key_path(home);
    let mut bytes = Vec::new();
    match crate::storage::atomic::open_regular_file(&path, true).and_then(|file| std::io::Read::read_to_end(&mut std::io::Read::take(file, MOST_STORE_BYTES + 1), &mut bytes)) {
        Ok(read) if read as u64 > MOST_STORE_BYTES => Err(damaged_store(home, &format!("it is larger than the {MOST_STORE_BYTES} bytes a person key store holds"))),
        Ok(_) => {
            let stored = serde_json::from_slice(&bytes).map_err(|_| damaged_store(home, "it is not JSON"))?;
            Ok(Some((bytes, stored)))
        }
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(format!("The person key store {} cannot be read: {why}. Nothing was signed. The operator must make it a readable regular file owned by the account that runs Resolute.", path.display())),
    }
}

fn open_person_key(home: &Path, password: &str) -> Result<Unlocked, String> {
    let (_, stored) = read_store(home)?.ok_or_else(|| {
        format!("This installation has no person key yet ({} is absent), so it cannot sign for Projects. The operator makes it by setting the user password with `resolute setup credentials`.", person_key_path(home).display())
    })?;
    let public = stored_public(home, &stored)?;
    let store_key = opened_store_key(home, &stored, &public, password)?.ok_or_else(|| sealed_under_another_password(home))?;
    opened_person_key(home, &stored, public, &store_key)
}

fn opened_person_key(home: &Path, stored: &Value, public: Public, store_key: &[u8; 32]) -> Result<Unlocked, String> {
    let keys = &stored["keys"];
    let nonce = hex_of_length::<12>(keys["nonce"].as_str()).ok_or_else(|| damaged_store(home, "the sealed keys are unreadable"))?;
    let sealed = hex_bytes(keys["sealed"].as_str()).ok_or_else(|| damaged_store(home, "the sealed keys are unreadable"))?;
    let plain = open_sealed(store_key, &sealed_keys_bound(&public), nonce, &sealed).ok_or_else(|| damaged_store(home, "the sealed keys fail authentication"))?;
    if plain.len() != 64 {
        return Err(damaged_store(home, "the sealed keys have the wrong length"));
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    seed.copy_from_slice(&plain[..32]);
    let mut encryption = Zeroizing::new([0u8; 32]);
    encryption.copy_from_slice(&plain[32..]);
    let unlocked = Unlocked { signing: SigningKey::from_bytes(&seed), encryption, public };
    if !unlocked.matches_its_public_keys() {
        return Err(damaged_store(home, "the private keys do not match the public keys"));
    }
    Ok(unlocked)
}

fn make_person_key_once(home: &Path, password: &str) -> Result<Unlocked, String> {
    use std::os::unix::fs::DirBuilderExt;
    let directory = home.join(STORE_DIR);
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(why) => return Err(format!("{} could not be made: {why}. No person key was made. The operator must make the data home writable by the account that runs Resolute.", directory.display())),
    }
    crate::storage::perms::tighten_directory(&directory)
        .map_err(|why| format!("{} could not be made private: {why}. No person key was made. The operator must give it mode 0700 and the account that runs Resolute.", directory.display()))?;
    let seed = Zeroizing::new(fresh_random::<32>()?);
    let signing = SigningKey::from_bytes(&seed);
    let encryption = Zeroizing::new(fresh_random::<32>()?);
    let public = certified(&signing, &encryption);
    let store_key = Zeroizing::new(fresh_random::<32>()?);
    let mut plain = Zeroizing::new(Vec::with_capacity(64));
    plain.extend_from_slice(seed.as_ref());
    plain.extend_from_slice(encryption.as_ref());
    let (keys_nonce, sealed_keys) = seal_with(&store_key, &sealed_keys_bound(&public), &plain)?;
    let wrapped = wrapped_store_key(&store_key, password, &public.member_id())?;
    let path = person_key_path(home);
    let detectors = [detector_of(&seed), detector_of(&encryption)];
    match crate::storage::atomic::write_new(&path, &store_text(&public, detectors, wrapped, keys_nonce, &sealed_keys), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private) {
        Ok(()) => {
            crate::sandbox::redaction::watch_for_held_keys(home, &detectors);
            Ok(Unlocked { signing, encryption, public })
        }
        Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "This installation already has its person key ({}). It is made once: a new person key is a new member, who needs a fresh invite to each project. Nothing was changed.",
            path.display()
        )),
        Err(why) => Err(format!("{} could not be written: {why}. No person key was made. The operator must make the data home writable by the account that runs Resolute, then set the user password again.", path.display())),
    }
}

pub fn keep_the_person_key_after_the_password_is_set(home: &Path, password: &str) -> Result<String, String> {
    match read_store(home)? {
        None => make_person_key_once(home, password).map(|made| what_the_person_key_did("was made", &made.public.member_id())),
        Some(_) => open_person_key(home, password).map(|unlocked| what_the_person_key_did("was kept", &unlocked.public.member_id())),
    }
}

pub(crate) fn person_key_store_is_present(home: &Path) -> Result<bool, String> {
    let path = person_key_path(home);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(why) => Err(format!("The Projects person key store {} could not be examined ({why}), so the user password was not changed. The operator repairs its ownership and permissions, then retries.", path.display())),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum RootResetKey<'a> {
    Absent,
    Password(&'a str),
    Unavailable,
}

enum PasswordChange<'a> {
    Authenticated(&'a str),
    RootReset(RootResetKey<'a>),
}

pub fn with_the_person_key_rewrapped(home: &Path, earlier: &str, next: &str, change: impl FnOnce() -> Result<(), String>) -> Result<String, String> {
    change_with_the_person_key(home, PasswordChange::Authenticated(earlier), next, change)
}

pub(crate) fn with_the_person_key_for_root_reset(home: &Path, key: RootResetKey<'_>, next: &str, change: impl FnOnce() -> Result<(), String>) -> Result<String, String> {
    change_with_the_person_key(home, PasswordChange::RootReset(key), next, change)
}

fn change_without_an_existing_person_key(home: &Path, next: &str, change: impl FnOnce() -> Result<(), String>) -> Result<String, String> {
    change()?;
    keep_the_person_key_after_the_password_is_set(home, next).map_err(|why| format!("The user password was changed, but its person key could not be prepared: {why}. The operator signs in with the new password and repairs the person key store before retrying."))
}

fn change_with_the_person_key(home: &Path, authority: PasswordChange<'_>, next: &str, change: impl FnOnce() -> Result<(), String>) -> Result<String, String> {
    let path = person_key_path(home);
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() {
        return Err(format!("The person key store {} is busy, so the user password was not changed. The operator retries when the other password change finishes.", path.display()));
    }
    let (earlier, require_existing) = match authority {
        PasswordChange::Authenticated(earlier) => {
            let key_guard = crate::storage::lock::exclusive(&home.join(crate::backup::BACKUP_MACHINE_KEY));
            if !key_guard.was_taken() { return Err("The machine backup key is busy or cannot be locked, so the user password was not changed. The operator retries after the other key operation finishes or repairs the data-root permissions.".into()); }
            crate::daemon::credentials::recheck_a_password_change_with_key_held(home, earlier)?;
            (Some(earlier), false)
        }
        PasswordChange::RootReset(key) => {
            let present = person_key_store_is_present(home)?;
            let was_present = !matches!(key, RootResetKey::Absent);
            if present != was_present {
                return Err(format!("The Projects person key store {} changed while this reset was being answered, so the user password was not changed. The operator checks the store and runs `resolute setup credentials` again as Linux root.", path.display()));
            }
            match key {
                RootResetKey::Absent => (None, false),
                RootResetKey::Password(earlier) => (Some(earlier), true),
                RootResetKey::Unavailable => (None, true),
            }
        }
    };
    let Some(earlier) = earlier else {
        if !require_existing { return change_without_an_existing_person_key(home, next, change); }
        change()?;
        return Ok("The existing Projects person key was not rewrapped and still needs its earlier password. This reset does not unlock that identity. If the operator cannot unlock or restore the key, existing Project memberships cannot be used; replacing it creates a new member who needs fresh invites.".into());
    };
    let Some((previous, mut stored)) = read_store(home)? else {
        if require_existing {
            return Err(format!("The Projects person key store {} disappeared while this reset ran, so the user password was not changed. The operator checks the store or restores it, then runs `resolute setup credentials` again as Linux root.", path.display()));
        }
        return change_without_an_existing_person_key(home, next, change);
    };
    let public = stored_public(home, &stored)?;
    let store_key = opened_store_key(home, &stored, &public, earlier)?.ok_or_else(|| {
        let reset = crate::daemon::credentials::reset_command_naming(std::env::current_exe().ok().as_deref(), Some(home.as_os_str()));
        format!("The person key store {} does not open with the supplied password, so the user password was not changed. On Linux, the operator runs `{reset}` and supplies the earlier Projects key password when asked, or repairs the store or restores it from an encrypted backup before changing the password again.", path.display())
    })?;
    opened_person_key(home, &stored, public.clone(), &store_key)?;
    stored["wrapped_store_key"] = wrapped_store_key(&store_key, next, &public.member_id())?;
    let write = |bytes: &[u8]| crate::storage::atomic::write_replace(&path, bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private);
    write(stored.to_string().as_bytes())
        .map_err(|why| format!("The user password was not changed: the person key store {} could not be rewrapped ({why}). The operator must make it writable by the account that runs Resolute.", path.display()))?;
    if let Err(why) = change() {
        return match write(&previous) {
            Ok(()) => Err(why),
            Err(restore) => Err(format!("{why} The person key store {} now opens only with the password that was refused, and could not be put back ({restore}). Keep both passwords until the operator sets the user password again.", path.display())),
        };
    }
    Ok(what_the_person_key_did("was kept", &public.member_id()))
}

pub(crate) fn what_the_person_key_did(done: &str, member: &str) -> String {
    format!("Your key for shared Projects {done}; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {member}.")
}

static HELD: std::sync::Mutex<Vec<(PathBuf, Unlocked)>> = std::sync::Mutex::new(Vec::new());

pub fn lock_the_person_key(home: &Path) {
    HELD.lock().unwrap_or_else(|poison| poison.into_inner()).retain(|(at, _)| at != home);
}

pub fn unlock_the_person_key(home: &Path, password: &str) -> Result<String, String> {
    let (unlocked, done) = match read_store(home)? {
        None => (make_person_key_once(home, password)?, "was made and is open"),
        Some(_) => (open_person_key(home, password)?, "is open"),
    };
    crate::sandbox::redaction::watch_for_held_keys(home, &[detector_of(&unlocked.signing.to_bytes()), detector_of(&unlocked.encryption)]);
    let said = what_the_person_key_did(done, &unlocked.public.member_id());
    let mut held = HELD.lock().unwrap_or_else(|poison| poison.into_inner());
    held.retain(|(at, _)| at != home);
    held.push((home.to_path_buf(), unlocked));
    Ok(said)
}

#[cfg_attr(not(test), expect(dead_code))]
pub(crate) mod signing {
    use super::*;

    const MEMBER_LINE_DOMAIN: &[u8] = b"resolute projects member line v1\0";
    const OWNER_ACT_DOMAIN: &[u8] = b"resolute projects owner or manager act v1\0";

    pub(crate) fn signed_member_line(home: &Path, project: &str, line: &[u8]) -> Result<(String, [u8; 64]), String> {
        let held = HELD.lock().unwrap_or_else(|poison| poison.into_inner());
        let (_, unlocked) = held.iter().find(|(at, _)| at == home).ok_or_else(|| {
            format!(
                "The person key of this installation is locked: Resolute has started since the user password was last entered, and the key opens only with it. Nothing was signed. The operator unlocks it by signing in to the dashboard with the user password. The store is {}.",
                person_key_path(home).display()
            )
        })?;
        Ok((unlocked.public.member_id(), unlocked.signing.sign(&framed(MEMBER_LINE_DOMAIN, &[project.as_bytes(), line])).to_bytes()))
    }

    pub(crate) fn member_line_verifies(public: &Public, project: &str, line: &[u8], signature: &[u8; 64]) -> bool {
        public.certificate_holds().is_ok()
            && VerifyingKey::from_bytes(&public.signing).is_ok_and(|signer| signer.verify_strict(&framed(MEMBER_LINE_DOMAIN, &[project.as_bytes(), line]), &Signature::from_bytes(signature)).is_ok())
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum OwnerAct {
        Approve,
        BreakLock,
        Invite,
        RemoveMember,
        Delegate,
        PinRotation,
        SetReferee,
        ChangeAdministrator,
    }

    impl OwnerAct {
        pub const ALL: [OwnerAct; 8] = [OwnerAct::Approve, OwnerAct::BreakLock, OwnerAct::Invite, OwnerAct::RemoveMember, OwnerAct::Delegate, OwnerAct::PinRotation, OwnerAct::SetReferee, OwnerAct::ChangeAdministrator];

        fn act_wire_name(self) -> &'static str {
            match self {
                OwnerAct::Approve => "approve",
                OwnerAct::BreakLock => "break-lock",
                OwnerAct::Invite => "invite",
                OwnerAct::RemoveMember => "remove-member",
                OwnerAct::Delegate => "delegate",
                OwnerAct::PinRotation => "pin-rotation",
                OwnerAct::SetReferee => "set-referee",
                OwnerAct::ChangeAdministrator => "change-administrator",
            }
        }

        pub(crate) fn act_in_words(self) -> &'static str {
            match self {
                OwnerAct::Approve => "Approving a submission",
                OwnerAct::BreakLock => "Breaking another member's lock",
                OwnerAct::Invite => "Inviting a member",
                OwnerAct::RemoveMember => "Removing a member",
                OwnerAct::Delegate => "Naming a stand-in",
                OwnerAct::PinRotation => "Changing the host certificate pin",
                OwnerAct::SetReferee => "Setting or changing the referee",
                OwnerAct::ChangeAdministrator => "Changing the system administrator",
            }
        }

        pub(crate) fn who_may(self) -> &'static str {
            match self {
                OwnerAct::Approve | OwnerAct::BreakLock => "the owner, a co-owner or a manager of the project",
                OwnerAct::Invite | OwnerAct::RemoveMember => "the owner or a co-owner of the project",
                OwnerAct::SetReferee | OwnerAct::PinRotation | OwnerAct::Delegate => "the owner of the project",
                OwnerAct::ChangeAdministrator => "the owner of the project, with the system administrator",
            }
        }
    }

    pub struct ActRequest<'a> {
        pub act: OwnerAct,
        pub project: &'a str,
        pub targets: &'a [[u8; 32]],
        pub epoch: u64,
        pub auto_approved: bool,
    }

    #[derive(Debug)]
    pub struct SignedAct {
        pub statement: Vec<u8>,
        pub signature: [u8; 64],
        pub member_id: String,
    }

    fn act_statement(request: &ActRequest, member_id: &str) -> Vec<u8> {
        let targets: Vec<u8> = request.targets.iter().flatten().copied().collect();
        framed(OWNER_ACT_DOMAIN, &[request.act.act_wire_name().as_bytes(), request.project.as_bytes(), &request.epoch.to_be_bytes(), &targets, member_id.as_bytes()])
    }

    fn step_up_refusal(request: &ActRequest) -> String {
        let because = if request.auto_approved {
            "The owner's own edit is approved automatically, but that approval is still an owner act"
        } else {
            "It is an owner or manager act"
        };
        format!(
            "{} needs the user password entered again for this act, and none was given. {because}, and it is signed only with a fresh step-up. Nothing was signed. It can be done by {}, entering the user password when Resolute asks for it.",
            request.act.act_in_words(),
            request.act.who_may()
        )
    }

    pub(crate) fn sign_owner_act(home: &Path, request: &ActRequest, step_up: Option<&str>) -> Result<SignedAct, String> {
        let password = step_up.filter(|typed| !typed.is_empty()).ok_or_else(|| step_up_refusal(request))?;
        crate::daemon::credentials::check_sign_in_password(home, password, &format!("step-up for {}", request.act.act_wire_name()))
            .map_err(|why| format!("{} was not signed: the user password entered for it was refused. {why}", request.act.act_in_words()))?;
        let unlocked = open_person_key(home, password)?;
        let member_id = unlocked.public.member_id();
        let statement = act_statement(request, &member_id);
        Ok(SignedAct { signature: unlocked.signing.sign(&statement).to_bytes(), statement, member_id })
    }

    pub(crate) fn owner_act_verifies(public: &Public, request: &ActRequest, signed: &SignedAct) -> bool {
        let Ok(signer) = VerifyingKey::from_bytes(&public.signing) else {
            return false;
        };
        let statement = act_statement(request, &public.member_id());
        signed.member_id == public.member_id() && signed.statement == statement && public.certificate_holds().is_ok() && signer.verify_strict(&statement, &Signature::from_bytes(&signed.signature)).is_ok()
    }
}

#[cfg(test)]
pub(crate) fn a_planted_copy_of_the_person_key(home: &Path, password: &str) -> String {
    as_hex(&a_planted_raw_copy_of_the_person_key(home, password))
}

#[cfg(test)]
pub(crate) fn a_planted_raw_copy_of_the_person_key(home: &Path, password: &str) -> [u8; 32] {
    open_person_key(home, password).unwrap().signing.to_bytes()
}

#[cfg(test)]
mod tests {
    use super::signing::{ActRequest, OwnerAct, member_line_verifies, owner_act_verifies, sign_owner_act, signed_member_line};
    use super::*;

    const PASSWORD: &str = "correct horse battery";

    fn home(tag: &str) -> PathBuf {
        let home = crate::storage::scratch::root().join(format!("person-key-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    #[test]
    fn the_person_key_is_made_once_and_a_second_make_changes_nothing() {
        let home = home("once");
        let made = make_person_key_once(&home, PASSWORD).unwrap().public;
        let first = std::fs::read(person_key_path(&home)).unwrap();
        let again = make_person_key_once(&home, PASSWORD).unwrap_err();
        assert!(again.contains("made once") && again.contains("fresh invite"), "{again}");
        assert_eq!(std::fs::read(person_key_path(&home)).unwrap(), first, "a second make replaced the person key");
        let kept = keep_the_person_key_after_the_password_is_set(&home, PASSWORD).unwrap();
        assert_eq!(kept, format!("Your key for shared Projects was kept; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {}.", made.member_id()));
        assert_eq!(std::fs::read(person_key_path(&home)).unwrap(), first, "setting the password again replaced the person key");
        assert_eq!(open_person_key(&home, PASSWORD).unwrap().public, made);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_member_id_is_the_person_key_fingerprint_and_two_installations_differ() {
        let one = home("id-one");
        let two = home("id-two");
        let first = make_person_key_once(&one, PASSWORD).unwrap().public;
        let second = make_person_key_once(&two, PASSWORD).unwrap().public;
        let mut named = MEMBER_ID_DOMAIN.to_vec();
        named.extend_from_slice(&first.signing);
        let expected: String = ring::digest::digest(&ring::digest::SHA256, &named).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(first.member_id(), expected);
        assert_eq!(first.member_id().len(), 64);
        assert!(first.member_id().bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_ne!(first.member_id(), second.member_id());
        assert_ne!(first.encryption, second.encryption);
        std::fs::remove_dir_all(one).unwrap();
        std::fs::remove_dir_all(two).unwrap();
    }

    #[test]
    fn the_x25519_certificate_verifies_and_a_swapped_key_or_forged_signature_does_not() {
        let home = home("certificate");
        let public = make_person_key_once(&home, PASSWORD).unwrap().public;
        public.certificate_holds().unwrap();
        let unlocked = open_person_key(&home, PASSWORD).unwrap();
        assert_eq!(MontgomeryPoint::mul_base_clamped(*unlocked.encryption).to_bytes(), public.encryption);
        let other = certified(&SigningKey::from_bytes(&[7u8; 32]), &[9u8; 32]);
        let swapped = Public { encryption: other.encryption, ..public.clone() };
        assert!(swapped.certificate_holds().unwrap_err().contains("does not verify"));
        let mut forged = public.clone();
        forged.certificate[0] ^= 1;
        assert!(forged.certificate_holds().unwrap_err().contains("does not verify"));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_correctly_signed_certificate_for_a_second_encoding_of_a_valid_x25519_key_is_refused() {
        let signer = SigningKey::from_bytes(&[7u8; 32]);
        let signing = signer.verifying_key().to_bytes();
        let canonical = certified(&signer, &[9u8; 32]);
        canonical.certificate_holds().unwrap();
        let mut second = canonical.encryption;
        second[31] |= 0x80;
        assert_eq!(MontgomeryPoint(second).to_edwards(0).map(|point| point.to_montgomery().to_bytes()), Some(canonical.encryption), "the planted encoding is not the same point, so the row below would measure something else");
        let signed = Public { signing, encryption: second, certificate: signer.sign(&certificate_statement(&signing, &second)).to_bytes() };
        let refused = signed.certificate_holds().unwrap_err();
        assert!(refused.contains("canonical encoding"), "{refused}");
    }

    #[test]
    fn a_store_asking_for_more_rounds_than_the_cap_is_refused_as_damaged_before_any_derivation() {
        let home = home("rounds");
        make_person_key_once(&home, PASSWORD).unwrap();
        let path = person_key_path(&home);
        let mut held: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        held["wrapped_store_key"]["iterations"] = json!(u32::MAX);
        std::fs::write(&path, held.to_string()).unwrap();
        let (said, heard) = std::sync::mpsc::channel();
        let opening = home.clone();
        std::thread::spawn(move || said.send(open_person_key(&opening, PASSWORD).map(|_| ())));
        let refused = heard
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a store asking for u32::MAX rounds was still deriving after 5 s instead of being refused")
            .unwrap_err();
        assert!(refused.contains("damaged") && refused.contains("wrapped store key"), "{refused}");
        held["wrapped_store_key"]["iterations"] = json!(crate::daemon::credentials::ITERATIONS);
        std::fs::write(&path, held.to_string()).unwrap();
        open_person_key(&home, PASSWORD).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_correctly_signed_certificate_for_an_all_zero_or_small_order_x25519_key_is_refused() {
        let signer = SigningKey::from_bytes(&[7u8; 32]);
        let signing = signer.verifying_key().to_bytes();
        let ordinary = certified(&signer, &[9u8; 32]);
        ordinary.certificate_holds().unwrap();
        let mut one = [0u8; 32];
        one[0] = 1;
        for small in [[0u8; 32], one] {
            let signed = Public { signing, encryption: small, certificate: signer.sign(&certificate_statement(&signing, &small)).to_bytes() };
            let refused = signed.certificate_holds().unwrap_err();
            assert!(refused.contains("small-order"), "a correctly signed certificate for the small-order X25519 key {small:?} was not refused for its order: {refused}");
        }
    }

    #[test]
    fn the_store_holds_no_private_key_in_the_clear_and_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let home = home("custody");
        make_person_key_once(&home, PASSWORD).unwrap();
        let unlocked = open_person_key(&home, PASSWORD).unwrap();
        let text = std::fs::read_to_string(person_key_path(&home)).unwrap();
        for secret in [unlocked.signing.to_bytes(), *unlocked.encryption] {
            assert!(!text.contains(&as_hex(&secret)), "a private key is in the store in the clear");
            assert!(!text.contains(&base64::Engine::encode(&base64::engine::general_purpose::STANDARD, secret)), "a private key is in the store in base64");
        }
        assert!(!text.contains(PASSWORD));
        let held: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(held["detectors"], json!([as_hex(&detector_of(&unlocked.signing.to_bytes())), as_hex(&detector_of(&unlocked.encryption))]));
        assert_eq!(std::fs::metadata(home.join(STORE_DIR)).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(person_key_path(&home)).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_wrong_password_or_a_tampered_store_opens_nothing() {
        let home = home("tamper");
        make_person_key_once(&home, PASSWORD).unwrap();
        let wrong = open_person_key(&home, "incorrect horse battery").unwrap_err();
        assert!(wrong.contains("earlier one") && wrong.contains("fresh invite"), "{wrong}");
        let path = person_key_path(&home);
        let held: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let other = certified(&SigningKey::from_bytes(&[7u8; 32]), &[9u8; 32]);
        let mut swapped = held.clone();
        swapped["encryption_public"] = json!(as_hex(&other.encryption));
        std::fs::write(&path, swapped.to_string()).unwrap();
        assert!(open_person_key(&home, PASSWORD).unwrap_err().contains("does not verify"));
        let mut resealed = held.clone();
        let sealed = resealed["keys"]["sealed"].as_str().unwrap().to_string();
        let flipped = format!("{}{}", if sealed.starts_with('0') { "1" } else { "0" }, &sealed[1..]);
        resealed["keys"]["sealed"] = json!(flipped);
        std::fs::write(&path, resealed.to_string()).unwrap();
        assert!(open_person_key(&home, PASSWORD).unwrap_err().contains("fail authentication"));
        std::fs::write(&path, held.to_string()).unwrap();
        open_person_key(&home, PASSWORD).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_password_change_rewraps_the_person_key_and_a_refused_change_puts_it_back() {
        let home = home("rewrap");
        crate::daemon::credentials::set_the_password(&home, PASSWORD).unwrap();
        let made = make_person_key_once(&home, PASSWORD).unwrap().public;
        let next = "battery staple horse";
        let refused = with_the_person_key_rewrapped(&home, PASSWORD, next, || Err("the verifier could not be written".into())).unwrap_err();
        assert_eq!(refused, "the verifier could not be written");
        assert_eq!(open_person_key(&home, PASSWORD).unwrap().public, made, "a refused change left the person key under the refused password");
        let kept = with_the_person_key_rewrapped(&home, PASSWORD, next, || Ok(())).unwrap();
        assert_eq!(kept, format!("Your key for shared Projects was kept; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {}.", made.member_id()));
        assert_eq!(open_person_key(&home, next).unwrap().public, made);
        assert!(open_person_key(&home, PASSWORD).is_err(), "the earlier password still opens the person key after a change");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_restarted_daemon_holds_no_unlocked_key_and_signs_only_after_the_password_is_entered() {
        let other = home("held-other");
        let home = home("held");
        let public = make_person_key_once(&home, PASSWORD).unwrap().public;
        let locked = signed_member_line(&home, "project-one", b"claim drawings/plan.pdf").unwrap_err();
        assert!(locked.contains("locked") && locked.contains("signing in to the dashboard with the user password") && locked.contains("Nothing was signed"), "{locked}");
        assert!(unlock_the_person_key(&home, "incorrect horse battery").is_err());
        assert!(signed_member_line(&home, "project-one", b"claim drawings/plan.pdf").unwrap_err().contains("locked"), "a refused password unlocked the person key");
        assert_eq!(unlock_the_person_key(&home, PASSWORD).unwrap(), format!("Your key for shared Projects is open; nothing to do now. It is sealed under your user password, and shared Projects know you by its member id {}.", public.member_id()));
        let (member, signature) = signed_member_line(&home, "project-one", b"claim drawings/plan.pdf").unwrap();
        assert_eq!(member, public.member_id());
        assert!(member_line_verifies(&public, "project-one", b"claim drawings/plan.pdf", &signature), "a normal daemon signature does not verify against the certified person key");
        assert!(!member_line_verifies(&public, "project-two", b"claim drawings/plan.pdf", &signature), "a signature for one project verified for another");
        assert!(!member_line_verifies(&public, "project-one", b"claim drawings/plan.pdf ", &signature), "a signature verified for a changed line");
        assert!(signed_member_line(&other, "project-one", b"line").unwrap_err().contains("locked"), "one installation's unlocked key signed for another data home");
        std::fs::remove_dir_all(home).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn unlocking_an_installation_without_a_person_key_makes_it_once_and_holds_it() {
        let home = home("unlock-makes");
        let said = unlock_the_person_key(&home, PASSWORD).unwrap();
        assert!(said.starts_with("Your key for shared Projects was made and is open; nothing to do now.") && said.contains("member id "), "{said}");
        let made = std::fs::read(person_key_path(&home)).unwrap();
        let again = unlock_the_person_key(&home, PASSWORD).unwrap();
        assert!(again.starts_with("Your key for shared Projects is open; nothing to do now.") && again.contains("member id "), "{again}");
        assert_eq!(std::fs::read(person_key_path(&home)).unwrap(), made);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_planted_private_key_is_withheld_by_every_redactor_and_the_daemon_log_without_being_named() {
        use base64::Engine;
        let home = home("planted");
        let unlocked = make_person_key_once(&home, PASSWORD).unwrap();
        let seed = unlocked.signing.to_bytes();
        let encryption = *unlocked.encryption;
        let ordinary = [0x5au8; 32];
        let planted = [
            as_hex(&seed),
            as_hex(&encryption).to_uppercase(),
            format!("{}{}", as_hex(&seed), as_hex(&unlocked.public.signing)),
            base64::engine::general_purpose::STANDARD.encode(seed),
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(encryption),
            base64::engine::general_purpose::URL_SAFE.encode(seed),
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(encryption),
        ];
        let text: String = planted.iter().enumerate().map(|(index, form)| format!("form {index}: {form}\n")).chain([format!("ordinary: {}\n", as_hex(&ordinary))]).collect();
        let redactor = crate::sandbox::redaction::Redactor::new();
        let (redacted, report) = redactor.redact(&text);
        assert!(redacted.contains(&as_hex(&ordinary)), "the control failed: an ordinary 32-byte value was withheld, so nothing here tells a redactor from a shredder: {redacted}");
        assert!(report.types.get(crate::sandbox::redaction::HELD_KEY).is_some_and(|found| *found >= planted.len()), "{redacted}");
        assert_eq!(redactor.survives(&planted[3]), Some(crate::sandbox::redaction::HELD_KEY.to_string()));
        assert_eq!(redactor.survives(&as_hex(&ordinary)), None);
        let logged = crate::sandbox::redaction::for_the_daemon_log(&text);
        let kept = crate::sandbox::redaction::KeptBack::holding(crate::sandbox::redaction::Redactor::new()).up_to_date().redact(&text).0;
        for (index, form) in planted.iter().enumerate() {
            assert!(!redacted.contains(form.as_str()), "planted form {index} survived a session redactor: {redacted}");
            assert!(!logged.contains(form.as_str()), "planted form {index} reached the daemon log: {logged}");
            assert!(!kept.contains(form.as_str()), "planted form {index} reached a page through what the daemon keeps back: {kept}");
        }
        assert!(logged.contains("[REDACTED:person_key]") && kept.contains("[REDACTED:person_key]"));
        std::fs::remove_dir_all(home).unwrap();
    }
    fn dumped_as(bytes: &[u8]) -> Vec<(&'static str, String)> {
        use base64::Engine;
        let printable = |chunk: &[u8]| -> String { chunk.iter().map(|byte| if byte.is_ascii_graphic() { *byte as char } else { '.' }).collect() };
        let xxd_plain: String = bytes.chunks(30).map(|chunk| format!("{}\n", as_hex(chunk))).collect();
        let xxd: String = bytes.chunks(16).enumerate().map(|(line, chunk)| {
            let groups: Vec<String> = chunk.chunks(2).map(as_hex).collect();
            format!("{:08x}: {:<39}  {}\n", line * 16, groups.join(" "), printable(chunk))
        }).collect();
        let hexdump: String = bytes.chunks(16).enumerate().map(|(line, chunk)| {
            let pairs: Vec<String> = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
            let (left, right) = pairs.split_at(pairs.len().min(8));
            format!("{:08x}  {}  {}  |{}|\n", line * 16, left.join(" "), right.join(" "), printable(chunk))
        }).chain([format!("{:08x}\n", bytes.len())]).collect();
        let od_plain: String = bytes.chunks(16).map(|chunk| chunk.iter().map(|byte| format!(" {byte:02x}")).collect::<String>() + "\n").collect();
        let od: String = bytes.chunks(16).enumerate().map(|(line, chunk)| format!("{:07o}{}\n", line * 16, chunk.iter().map(|byte| format!(" {byte:02x}")).collect::<String>())).chain([format!("{:07o}\n", bytes.len())]).collect();
        let colon = bytes.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(":");
        let spaced = bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ");
        vec![
            ("xxd -p", xxd_plain),
            ("xxd", xxd),
            ("hexdump -C", hexdump),
            ("od -An -tx1", od_plain),
            ("od -tx1", od),
            ("colon hex", colon),
            ("spaced upper hex", spaced),
            ("hex with a hex-letter prefix and suffix", format!("a{}f", as_hex(bytes))),
            ("base64 at the end of a path", format!("/srv/out/{}", base64::engine::general_purpose::STANDARD.encode(bytes))),
            ("base64url at the start of a path", format!("{}/tail.txt", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))),
        ]
    }

    #[test]
    fn a_private_key_shown_by_dump_tools_or_joined_into_a_path_is_withheld_and_the_same_shapes_of_an_ordinary_value_are_not() {
        let home = home("dumped");
        let unlocked = make_person_key_once(&home, PASSWORD).unwrap();
        let redactor = crate::sandbox::redaction::Redactor::new();
        for secret in [unlocked.signing.to_bytes(), *unlocked.encryption] {
            for (shape, shown) in dumped_as(&secret) {
                let text = format!("before {shape}\n{shown}\nafter the {shape}\n");
                let (redacted, report) = redactor.redact(&text);
                let first = shown.lines().next().unwrap();
                assert!(report.types.contains_key(crate::sandbox::redaction::HELD_KEY) && !redacted.contains(first), "a private key shown as {shape} survived: {redacted}");
                assert!(redacted.contains(&format!("after the {shape}")), "withholding {shape} took the line after it: {redacted}");
                assert_eq!(redactor.survives(&text), Some(crate::sandbox::redaction::HELD_KEY.to_string()), "{shape}");
            }
        }
        for (shape, shown) in dumped_as(&[0x5au8; 32]) {
            let text = format!("before {shape}\n{shown}\nafter the {shape}\n");
            assert_eq!(redactor.redact(&text).0, text, "the control failed: an ordinary value shown as {shape} was withheld");
        }
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn lockdown_drops_the_held_person_key() {
        let home = home("lockdown");
        unlock_the_person_key(&home, PASSWORD).unwrap();
        signed_member_line(&home, "project-one", b"line").unwrap();
        crate::daemon::devices::lock_down(&home).unwrap();
        let refused = signed_member_line(&home, "project-one", b"line").unwrap_err();
        assert!(refused.contains("locked"), "a lockdown left the person key signing: {refused}");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_store_whose_detectors_cannot_be_read_is_reported_not_skipped() {
        let home = home("detectors");
        assert_eq!(detectors_at(&home), Ok(Vec::new()), "an installation without a store has nothing to report");
        make_person_key_once(&home, PASSWORD).unwrap();
        assert_eq!(detectors_at(&home).unwrap().len(), 2);
        let path = person_key_path(&home);
        let mut held: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        held["detectors"] = json!(["not hex"]);
        std::fs::write(&path, held.to_string()).unwrap();
        let said = detectors_at(&home).unwrap_err();
        assert!(said.contains("exists, but its detectors cannot be read") && said.contains("restores it from an encrypted backup"), "{said}");
        std::fs::write(&path, "{").unwrap();
        assert!(detectors_at(&home).unwrap_err().contains("not recognized"));
        std::fs::remove_dir_all(home).unwrap();
    }

    fn request<'a>(act: OwnerAct, targets: &'a [[u8; 32]], auto_approved: bool) -> ActRequest<'a> {
        ActRequest { act, project: "project-one", targets, epoch: 3, auto_approved }
    }

    #[test]
    fn every_owner_and_manager_act_without_a_step_up_is_refused_saying_who_can_do_it() {
        let home = home("step-up-refused");
        crate::daemon::credentials::set_the_password(&home, PASSWORD).unwrap();
        make_person_key_once(&home, PASSWORD).unwrap();
        let targets = [[1u8; 32]];
        let who = |act: OwnerAct| match act {
            OwnerAct::Approve | OwnerAct::BreakLock => "It can be done by the owner, a co-owner or a manager of the project, entering",
            OwnerAct::Invite | OwnerAct::RemoveMember => "It can be done by the owner or a co-owner of the project, entering",
            OwnerAct::SetReferee | OwnerAct::PinRotation | OwnerAct::Delegate => "It can be done by the owner of the project, entering",
            OwnerAct::ChangeAdministrator => "It can be done by the owner of the project, with the system administrator, entering",
        };
        for act in OwnerAct::ALL {
            for step_up in [None, Some("")] {
                let refused = sign_owner_act(&home, &request(act, &targets, false), step_up).unwrap_err();
                assert!(refused.starts_with(act.act_in_words()) && refused.contains("needs the user password entered again") && refused.contains("Nothing was signed") && refused.contains(who(act)), "{act:?}: {refused}");
            }
        }
        let auto = sign_owner_act(&home, &request(OwnerAct::Approve, &targets, true), None).unwrap_err();
        assert!(auto.contains("approved automatically") && auto.contains("still an owner act") && auto.contains("Nothing was signed"), "an owner auto-approval without step-up was not refused as one: {auto}");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_wrong_step_up_is_refused_and_counted_and_a_right_one_signs_an_act_bound_to_its_project_operation_targets_and_epoch() {
        let home = home("step-up-signs");
        crate::daemon::credentials::set_the_password(&home, PASSWORD).unwrap();
        let public = make_person_key_once(&home, PASSWORD).unwrap().public;
        let targets = [[1u8; 32], [2u8; 32]];
        let approve = request(OwnerAct::Approve, &targets, true);
        let wrong = sign_owner_act(&home, &approve, Some("incorrect horse battery")).unwrap_err();
        assert!(wrong.starts_with("Approving a submission was not signed") && wrong.contains(crate::daemon::credentials::WRONG), "{wrong}");
        let signed = sign_owner_act(&home, &approve, Some(PASSWORD)).unwrap();
        assert_eq!(signed.member_id, public.member_id());
        assert!(owner_act_verifies(&public, &approve, &signed), "a stepped-up owner act does not verify against the certified person key");
        let other_targets = [[1u8; 32], [3u8; 32]];
        for (what, changed) in [
            ("operation", request(OwnerAct::BreakLock, &targets, true)),
            ("targets", request(OwnerAct::Approve, &other_targets, true)),
            ("project", ActRequest { project: "project-two", ..request(OwnerAct::Approve, &targets, true) }),
            ("epoch", ActRequest { epoch: 4, ..request(OwnerAct::Approve, &targets, true) }),
        ] {
            assert!(!owner_act_verifies(&public, &changed, &signed), "an act signed for one {what} verified for another");
        }
        for _ in 0..3 {
            assert!(sign_owner_act(&home, &approve, Some("incorrect horse battery")).is_err());
        }
        let held = sign_owner_act(&home, &approve, Some(PASSWORD)).unwrap_err();
        assert!(held.contains("locked for"), "three wrong step-ups did not hold the password like three wrong sign-ins: {held}");
        std::fs::remove_dir_all(home).unwrap();
    }
}

#[cfg(test)]
mod a_password_change_cannot_reuse_stale_authority {
    use super::*;

    const EARLIER: &str = "earlier password phrase";
    const FIRST: &str = "first replacement password phrase";
    const SECOND: &str = "second replacement password phrase";

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(label: &str) -> Self {
            let root = crate::storage::scratch::root().join(format!("password-authority-{label}-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn initialized(label: &str) -> Self {
            let fixture = Self::new(label);
            crate::daemon::credentials::set_the_password(&fixture.0, EARLIER).unwrap();
            make_person_key_once(&fixture.0, EARLIER).unwrap();
            fixture
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn a_password_change_authorized_before_another_change_cannot_replace_its_successor() {
        let control = Fixture::initialized("control");
        let member = open_person_key(&control.0, EARLIER).unwrap().public;
        crate::daemon::credentials::check_sign_in_password(&control.0, EARLIER, "fixture").unwrap();
        with_the_person_key_rewrapped(&control.0, EARLIER, FIRST, || crate::daemon::credentials::set_the_password(&control.0, FIRST)).unwrap();
        assert_eq!(open_person_key(&control.0, FIRST).unwrap().public, member);
        crate::daemon::credentials::check_sign_in_password(&control.0, FIRST, "fixture").unwrap();

        let fixture = Fixture::initialized("race");
        let member = open_person_key(&fixture.0, EARLIER).unwrap().public;
        let ready = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let home = &fixture.0;
            let ready = &ready;
            let launch = |next: &'static str| scope.spawn(move || {
                let checked = crate::daemon::credentials::check_sign_in_password(home, EARLIER, "fixture");
                ready.wait();
                checked.unwrap();
                (next, with_the_person_key_rewrapped(home, EARLIER, next, || crate::daemon::credentials::set_the_password(home, next)))
            });
            let first = launch(FIRST);
            let second = launch(SECOND);
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|(_, result)| result.is_ok()).count(), 1, "both changes reused authority from the earlier password");
        let (winner, _) = results.iter().find(|(_, result)| result.is_ok()).unwrap();
        let (_, refused) = results.iter().find(|(_, result)| result.is_err()).unwrap();
        let why = refused.as_ref().unwrap_err();
        assert!(why.contains("password changed while") && why.contains("operator") && why.contains("current password"), "{why}");
        crate::daemon::credentials::check_sign_in_password(&fixture.0, winner, "fixture").unwrap();
        assert_eq!(open_person_key(&fixture.0, winner).unwrap().public, member);
    }

    #[test]
    fn a_password_change_with_an_unreadable_current_verifier_refuses_without_claiming_a_concurrent_change() {
        let fixture = Fixture::initialized("verifier");
        let path = crate::daemon::credentials::password_path(&fixture.0);
        let key_before = std::fs::read(person_key_path(&fixture.0)).unwrap();
        std::fs::write(&path, b"not JSON").unwrap();
        let result = with_the_person_key_rewrapped(&fixture.0, EARLIER, FIRST, || crate::daemon::credentials::set_the_password(&fixture.0, FIRST));
        let why = result.expect_err("an unreadable current verifier still authorized a password change");
        assert!(!why.starts_with("The user password changed while"), "an unreadable verifier was reported as a concurrent change: {why}");
        assert!(std::fs::read(&path).unwrap() == b"not JSON", "the refused change replaced the verifier");
        assert!(std::fs::read(person_key_path(&fixture.0)).unwrap() == key_before, "the refused change replaced the person key");
    }

    #[test]
    fn a_password_change_with_a_damaged_person_key_refuses_before_the_verifier_changes() {
        let fixture = Fixture::initialized("damaged");
        let before = std::fs::read(fixture.0.join("admin_password.json")).unwrap();
        std::fs::write(person_key_path(&fixture.0), b"not JSON").unwrap();
        let result = with_the_person_key_rewrapped(&fixture.0, EARLIER, FIRST, || crate::daemon::credentials::set_the_password(&fixture.0, FIRST));
        assert!(result.is_err(), "an unreadable existing person key was treated as missing");
        assert!(std::fs::read(fixture.0.join("admin_password.json")).unwrap() == before, "the refused change replaced the verifier");
        assert!(std::fs::read(person_key_path(&fixture.0)).unwrap() == b"not JSON", "the refused change replaced the existing key store");
    }

    #[test]
    fn a_password_change_with_sealed_keys_that_fail_authentication_refuses_before_the_verifier_changes() {
        let fixture = Fixture::initialized("sealed");
        let path = person_key_path(&fixture.0);
        let verifier = std::fs::read(crate::daemon::credentials::password_path(&fixture.0)).unwrap();
        let mut stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let mut sealed = hex_bytes(stored["keys"]["sealed"].as_str()).unwrap();
        sealed[0] ^= 1;
        stored["keys"]["sealed"] = json!(as_hex(&sealed));
        let damaged = stored.to_string().into_bytes();
        std::fs::write(&path, &damaged).unwrap();
        let refused = open_person_key(&fixture.0, EARLIER).unwrap_err();
        assert!(refused.contains("sealed keys fail authentication"), "the damaged-key control did not reach sealed-key authentication: {refused}");
        let result = with_the_person_key_rewrapped(&fixture.0, EARLIER, FIRST, || crate::daemon::credentials::set_the_password(&fixture.0, FIRST));
        assert!(result.is_err(), "a store with unusable sealed keys still changed the password");
        assert!(std::fs::read(crate::daemon::credentials::password_path(&fixture.0)).unwrap() == verifier, "the refused change replaced the verifier");
        assert!(std::fs::read(&path).unwrap() == damaged, "the refused change replaced the damaged person key");
    }

    #[test]
    fn a_password_change_with_an_unopenable_person_key_is_refused_before_the_verifier_changes() {
        let fixture = Fixture::initialized("mismatch");
        crate::daemon::credentials::set_the_password(&fixture.0, FIRST).unwrap();
        let before = std::fs::read(fixture.0.join("admin_password.json")).unwrap();
        let result = with_the_person_key_rewrapped(&fixture.0, FIRST, SECOND, || crate::daemon::credentials::set_the_password(&fixture.0, SECOND));
        assert!(result.is_err(), "a mismatched person-key wrapper still changed the password");
        let why = result.as_ref().unwrap_err();
        assert!(why.contains("person key store") && why.contains("operator") && why.contains("repair"), "{why}");
        assert!(why.contains("setup credentials") && why.contains("earlier Projects key password"), "the mismatched wrapper names no separate root recovery: {why}");
        assert!(std::fs::read(fixture.0.join("admin_password.json")).unwrap() == before, "the refused change replaced the verifier");
        assert!(open_person_key(&fixture.0, EARLIER).is_ok());
    }
}
