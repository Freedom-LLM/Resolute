#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicKey {
    Embedded(String),
    Absent,
    Ring { keys: Vec<String>, records: Vec<RevocationRecord> },
    Invalid(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevocationRecord {
    pub body: String,
    pub signatures: Vec<String>,
}

impl RevocationRecord {
    fn parse_revocation_record(value: &serde_json::Value) -> Result<Self, String> {
        let object = value.as_object().ok_or_else(|| "The revocation record must be an object.".to_string())?;
        if object.len() != 2 { return Err("The revocation record must contain its body and either signature or signatures.".into()); }
        let body = object.get("body").and_then(serde_json::Value::as_str).ok_or_else(|| "The revocation record needs its signed body.".to_string())?;
        let signatures = if let Some(signature) = object.get("signature") {
            vec![signature.as_str().ok_or_else(|| "The revocation signature must be text.".to_string())?.to_string()]
        } else {
            let signatures = object.get("signatures").and_then(serde_json::Value::as_array).filter(|values| !values.is_empty()).ok_or_else(|| "The revocation record needs a nonempty signature list.".to_string())?;
            signatures.iter().map(|value| value.as_str().map(str::to_string).ok_or_else(|| "Every revocation signature must be text.".to_string())).collect::<Result<Vec<_>, _>>()?
        };
        Ok(Self { body: body.to_string(), signatures })
    }
    fn revocation_value(&self) -> serde_json::Value {
        match self.signatures.as_slice() {
            [signature] => serde_json::json!({"body": self.body, "signature": signature}),
            signatures => serde_json::json!({"body": self.body, "signatures": signatures}),
        }
    }
}

fn parse_records(bytes: &[u8]) -> Result<Vec<RevocationRecord>, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|why| why.to_string())?;
    value.as_array().ok_or_else(|| "The saved revocation records must be a list.".to_string())?.iter().map(RevocationRecord::parse_revocation_record).collect()
}

pub const REVOCATION_PREFIX: &str = "release-revocations: ";
const POLICY_LIMIT: usize = 64 * 1024;

fn roots(key: &PublicKey) -> Result<Vec<String>, String> {
    match key {
        PublicKey::Embedded(text) => Ok(text.lines().map(str::trim).filter(|key| !key.is_empty()).map(str::to_string).collect()),
        PublicKey::Ring { keys, .. } => Ok(keys.clone()),
        PublicKey::Absent => Ok(Vec::new()),
        PublicKey::Invalid(why) => Err(why.clone()),
    }
}

fn raw_verifies(key: &str, signature: &str, bytes: &[u8]) -> bool {
    let Ok(key) = minisign_verify::PublicKey::from_base64(key) else { return false; };
    let Ok(signature) = minisign_verify::Signature::decode(signature) else { return false; };
    key.verify(bytes, &signature, true).is_ok()
}

fn ignored_metadata_notice() {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::output::tell_whoever_acted("This build cannot evaluate revocation metadata that uses keys it does not embed. Newly offered unknown metadata was ignored; revocations already saved remain in force. Artifacts still require a trusted, unrevoked embedded signer. The operator needs a current trusted build to evaluate the skipped metadata.");
    }
}

fn signature_id(signature: &str) -> Result<[u8; 8], String> {
    use base64::Engine;
    minisign_verify::Signature::decode(signature).map_err(|why| format!("The revocation signature is malformed: {why}. The release maintainer must repair it before retrying."))?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(signature.lines().nth(1).unwrap_or_default()).map_err(|why| why.to_string())?;
    bytes.get(2..10).and_then(|id| id.try_into().ok()).ok_or_else(|| "The revocation signature has no valid key identifier.".to_string())
}

fn key_id(key: &str) -> Option<[u8; 8]> {
    use base64::Engine;
    minisign_verify::PublicKey::from_base64(key).ok()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(key).ok()?;
    bytes.get(2..10)?.try_into().ok()
}

fn evaluated_records(records: &[RevocationRecord], keys: &[String], initial: &[String], saved: bool) -> Result<(Vec<String>, Vec<RevocationRecord>), String> {
    let mut revoked = initial.to_vec();
    let mut accepted = Vec::new();
    for record in records {
        if record.body.len() + record.signatures.iter().map(String::len).sum::<usize>() > POLICY_LIMIT { return Err("The signing-key revocation record exceeds its size limit. Nothing is trusted; the operator must obtain bounded, signed revocation metadata from the release maintainer.".into()); }
        if record.signatures.is_empty() { return Err("The revocation record has no signature. The release maintainer must sign the metadata before retrying.".into()); }
        let ids = record.signatures.iter().map(|signature| signature_id(signature)).collect::<Result<Vec<_>, _>>()?;
        let declared: serde_json::Value = serde_json::from_str(&record.body).map_err(|why| format!("The signing-key revocation list is invalid: {why}. Nothing is trusted; the release maintainer must repair the signed metadata before retrying."))?;
        let object = declared.as_object().filter(|object| object.len() == 1).ok_or_else(|| "The revocation list must contain only its revoked key list. The release maintainer must repair the metadata before retrying.".to_string())?;
        let declared = object.get("revoked").and_then(serde_json::Value::as_array).ok_or_else(|| "The revocation metadata needs a revoked key list. The release maintainer must repair the metadata before retrying.".to_string())?;
        let mut next = revoked.clone();
        let mut targets = Vec::new();
        let mut unknown_target = false;
        for value in declared {
            let key = value.as_str().ok_or_else(|| "A revoked key is not text. The release maintainer must repair the metadata before retrying.".to_string())?.to_string();
            if minisign_verify::PublicKey::from_base64(&key).is_err() { return Err("The revocation list names an invalid public key. Nothing is trusted; the release maintainer must repair the signed metadata before retrying.".into()); }
            match keys.iter().position(|known| known == &key) {
                Some(position) => targets.push(position),
                None => unknown_target = true,
            }
            if !next.contains(&key) { next.push(key); }
        }
        let mut known_signatures = Vec::new();
        let mut unknown_signer = false;
        for (signature, id) in record.signatures.iter().zip(ids) {
            match keys.iter().position(|key| key_id(key) == Some(id)) {
                Some(position) => known_signatures.push((position, signature)),
                None => { unknown_signer = true; ignored_metadata_notice(); },
            }
        }
        if !known_signatures.is_empty() && !known_signatures.iter().any(|(position, signature)| raw_verifies(&keys[*position], signature, record.body.as_bytes())) {
            return Err("The revocation metadata has no valid proof from its known signers. Nothing is trusted; the release maintainer must repair the signed metadata before retrying.".into());
        }
        let authorized = known_signatures.iter().any(|(position, signature)| !next.contains(&keys[*position]) && targets.iter().all(|target| *target < *position) && raw_verifies(&keys[*position], signature, record.body.as_bytes()));
        if unknown_target || known_signatures.is_empty() || (!authorized && unknown_signer) {
            ignored_metadata_notice();
            if saved { revoked = next.into_iter().filter(|key| keys.contains(key)).collect(); }
            continue;
        }
        if !authorized {
            return Err("The signing-key revocation list is not signed by a trusted, unrevoked key newer than every key it revokes. A revoked key cannot authorize its own list, and an older key cannot revoke its replacement. Nothing is trusted; the operator must obtain metadata signed by an eligible newer embedded key from the release maintainer.".into());
        }
        revoked = next;
        accepted.push(record.clone());
    }
    Ok((revoked, accepted))
}

fn revoked_by(records: &[RevocationRecord], keys: &[String]) -> Result<Vec<String>, String> {
    evaluated_records(records, keys, &[], true).map(|(revoked, _)| revoked)
}

pub fn active_keys(key: &PublicKey) -> Result<Vec<String>, String> {
    let keys = roots(key)?;
    let revoked = match key { PublicKey::Ring { records, .. } => revoked_by(records, &keys)?, _ => Vec::new() };
    Ok(keys.into_iter().filter(|key| !revoked.contains(key)).collect())
}

pub fn key_text(key: &PublicKey) -> Option<String> {
    active_keys(key).ok()?;
    roots(key).ok().filter(|keys| !keys.is_empty()).map(|keys| keys.join("\n"))
}

pub fn with_signature_metadata(key: &PublicKey, signature: &str) -> Result<PublicKey, String> {
    if signature.len() > POLICY_LIMIT { return Err("The release signature metadata exceeds its size limit. Nothing was verified; the release maintainer must publish bounded metadata before retrying.".into()); }
    let mut records = match key { PublicKey::Ring { records, .. } => records.clone(), _ => Vec::new() };
    let mut seen = false;
    for line in signature.lines().skip(4).filter(|line| !line.trim().is_empty()) {
        let body = line.strip_prefix(REVOCATION_PREFIX).ok_or_else(|| "The signature carries unknown trailing metadata. Nothing was verified; the release maintainer must repair the signature metadata before retrying.".to_string())?;
        if seen { return Err("The signature carries more than one revocation list. Nothing was verified; the release maintainer must publish one unambiguous signed list before retrying.".into()); }
        seen = true;
        let value: serde_json::Value = serde_json::from_str(body).map_err(|why| why.to_string())?;
        let record = RevocationRecord::parse_revocation_record(&value)?;
        if !records.contains(&record) {
            let keys = roots(key)?;
            let initial = revoked_by(&records, &keys)?;
            let (_, accepted) = evaluated_records(std::slice::from_ref(&record), &keys, &initial, false)?;
            if accepted.contains(&record) { records.push(record); }
        }
    }
    let keys = roots(key)?;
    revoked_by(&records, &keys)?;
    Ok(PublicKey::Ring { keys, records })
}

pub fn standard_signature(signature: &str) -> String {
    if signature.lines().skip(4).any(|line| line.starts_with(REVOCATION_PREFIX)) {
        signature.lines().take(4).collect::<Vec<_>>().join("\n") + "\n"
    } else { signature.to_string() }
}

pub fn verified_key(key: &PublicKey, signature: &str, bytes: &[u8]) -> Result<String, String> {
    let policy = with_signature_metadata(key, signature)?;
    let keys = active_keys(&policy)?;
    for key in &keys {
        if raw_verifies(key, signature, bytes) { return Ok(key.clone()); }
    }
    if let PublicKey::Ring { keys: all, records } = &policy {
        let revoked = revoked_by(records, all)?;
        if revoked.iter().any(|key| raw_verifies(key, signature, bytes)) {
            return Err("The artifact is signed by a revoked key and is refused. The operator must obtain a release or package re-signed by an unrevoked embedded key.".into());
        }
    }
    Err("The artifact is not signed by any trusted, unrevoked key. Nothing was verified; the operator must obtain the matching signed artifact from its trusted publisher.".into())
}

pub fn revocation_path(data_root: &std::path::Path) -> std::path::PathBuf {
    data_root.join("release-revocations.json")
}

fn read_records(path: &std::path::Path) -> Result<Vec<RevocationRecord>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(why) => return Err(format!("The saved signing-key revocations could not be read: {why}. Nothing is trusted; the operator must repair the revocation file ownership and permissions before retrying.")),
    };
    if !file.metadata().map_err(|why| why.to_string())?.is_file() { return Err("The saved signing-key revocations are not an ordinary file. Nothing is trusted; the operator must restore the authenticated revocation file before retrying.".into()); }
    let mut bytes = Vec::new();
    file.take((POLICY_LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(|why| why.to_string())?;
    if bytes.len() > POLICY_LIMIT { return Err("The saved signing-key revocations exceed their size limit. Nothing is trusted; the operator must restore bounded authenticated metadata before retrying.".into()); }
    parse_records(&bytes).map_err(|why| format!("The saved signing-key revocations are invalid: {why}. Nothing is trusted; the operator must restore authenticated metadata before retrying."))
}

pub fn keys_at(data_root: &std::path::Path, key: &PublicKey) -> Result<PublicKey, String> {
    let keys = roots(key)?;
    let mut records = read_records(&revocation_path(data_root))?;
    let mut revoked = revoked_by(&records, &keys)?;
    if let PublicKey::Ring { records: held, .. } = key {
        for record in held {
            if records.contains(record) { continue; }
            let (next, accepted) = evaluated_records(std::slice::from_ref(record), &keys, &revoked, false)?;
            revoked = next;
            for record in accepted { if !records.contains(&record) { records.push(record); } }
        }
    }
    Ok(PublicKey::Ring { keys, records })
}

pub fn remember_revocations(data_root: &std::path::Path, key: &PublicKey) -> Result<(), String> {
    let PublicKey::Ring { records, .. } = key else { return Ok(()); };
    if records.is_empty() { return Ok(()); }
    let path = revocation_path(data_root);
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() { return Err("The signing-key revocations could not be locked for saving. Nothing was installed; the operator must repair the data folder permissions and retry.".into()); }
    let merged = keys_at(data_root, key)?;
    let PublicKey::Ring { records, .. } = merged else { unreachable!() };
    let bytes = serde_json::to_vec(&records.iter().map(RevocationRecord::revocation_value).collect::<Vec<_>>()).map_err(|why| why.to_string())?;
    if bytes.len() > POLICY_LIMIT { return Err("The accumulated signing-key revocations exceed their size limit. Nothing was installed; the operator must obtain a fresh trusted build with the retired keys removed.".into()); }
    crate::storage::atomic::write_replace(&path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).map_err(|why| format!("The authenticated signing-key revocations could not be saved: {why}. Nothing was installed; the operator must repair the data folder ownership and permissions before retrying."))
}

pub fn keys_with_installed_signature(data_root: &std::path::Path, key: &PublicKey, signature: &std::path::Path) -> Result<PublicKey, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let key = keys_at(data_root, key)?;
    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(signature) {
        Ok(file) => file,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(key),
        Err(why) => return Err(format!("The installed signature metadata could not be read: {why}. The operator must repair the signature file ownership and permissions before retrying.")),
    };
    if !file.metadata().map_err(|why| why.to_string())?.is_file() { return Err("The installed signature metadata is not an ordinary file. The operator must restore the publisher's signature file before retrying.".into()); }
    let mut bytes = Vec::new();
    file.take((POLICY_LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(|why| why.to_string())?;
    if bytes.len() > POLICY_LIMIT { return Err("The installed signature metadata exceeds its size limit. The operator must restore bounded publisher metadata before retrying.".into()); }
    let signature = String::from_utf8(bytes).map_err(|why| why.to_string())?;
    let policy = with_signature_metadata(&key, &signature)?;
    if policy != key { remember_revocations(data_root, &policy)?; }
    keys_at(data_root, &policy)
}

pub fn embedded_key() -> PublicKey {
    let mut keys: Vec<String> = option_env!("RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS").unwrap_or("").split_whitespace().map(str::to_string).collect();
    keys.extend([option_env!("RESOLUTE_MINISIGN_PUBKEY"), option_env!("RESOLUTE_MINISIGN_NEXT_PUBKEY")].into_iter().flatten().map(str::trim).filter(|key| !key.is_empty()).map(str::to_string));
    if keys.is_empty() { return PublicKey::Absent; }
    let key = PublicKey::Ring { keys, records: Vec::new() };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(why) => return PublicKey::Invalid(format!("The executable location could not be read: {why}. The operator must repair the installation before retrying.")),
    };
    let signature = crate::cli::version_cmd::signature_path_for(&exe);
    let Some(data) = crate::storage::Layout::held_by_this_process() else {
        return PublicKey::Invalid("This process was handed no data root, so the publisher key revocations it must honor are not known and no key is trusted. The operator runs the command as themselves, from their own terminal.".into());
    };
    match keys_with_installed_signature(data.root(), &key, &signature) {
        Ok(key) => key,
        Err(why) => PublicKey::Invalid(why),
    }
}

pub const SIGNATURE_SUFFIX: &str = ".minisig";

pub static ARTIFACT_KINDS: &[&str] = &[".tar.gz", ".deb", ".rpm"];

pub fn requires_signature(filename: &str) -> bool {
    ARTIFACT_KINDS.iter().any(|kind| filename.ends_with(kind))
}

pub fn signature_path(artifact: &str) -> String {
    format!("{artifact}{SIGNATURE_SUFFIX}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verification {
    Verified,
    Failed,
    MissingSignature,
    UnreadableSignature,
    NoEmbeddedKey,
}

pub const FAILED_MESSAGE: &str =
    "Binary signature verification failed. Do not trust this installation. The operator must download the artifact and its matching .minisig file from the official release source and verify them again.";

pub const NO_KEY_MESSAGE: &str = "This build has no embedded signing key and cannot verify itself. Development builds \
     are unsigned; the operator must download a release from the official source to get a verifiable binary.";

impl Verification {
    pub fn exit(self) -> crate::cli::Exit {
        if self.is_trustworthy() {
            crate::cli::Exit::Success
        } else {
            crate::cli::Exit::General
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Verification::Verified => "Signature verified.",
            Verification::Failed => FAILED_MESSAGE,
            Verification::MissingSignature => {
                "No signature file found alongside this artifact. Do not trust this installation. The operator must download the matching .minisig file from the official release source and place it alongside the artifact."
            }
            Verification::UnreadableSignature => {
                "The signature file beside this artifact is there but could not be read, so nothing was verified. This is not a missing signature. Do not trust this installation until it is verified: the operator must make the .minisig file readable and run `resolute version --verify` again."
            }
            Verification::NoEmbeddedKey => NO_KEY_MESSAGE,
        }
    }

    pub fn is_trustworthy(self) -> bool {
        self == Verification::Verified
    }
}

pub fn verify(
    key: &PublicKey,
    signature: Option<&str>,
    mut check: impl FnMut(&str, &str) -> bool,
) -> Verification {
    if *key == PublicKey::Absent { return Verification::NoEmbeddedKey; }
    let Some(signature) = signature else { return Verification::MissingSignature; };
    let Ok(policy) = with_signature_metadata(key, signature) else { return Verification::Failed; };
    let Ok(keys) = active_keys(&policy) else { return Verification::Failed; };
    let plain = standard_signature(signature);
    if keys.iter().any(|key| check(key, &plain)) { Verification::Verified } else { Verification::Failed }
}

pub const ROTATION_OVERLAP_MONTHS: u32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reproducibility {
    pub build_env_hash: String,
    pub target: String,
    pub lockfile_hash: String,
    pub rust_version: String,
}

pub const REPRODUCIBILITY_STATEMENT: &str = "Reproducible builds are a goal, not a guarantee. The build environment is documented \
     (Cargo.lock, Dockerfile, build script) for best-effort reproduction. Static musl \
     linking improves reproducibility; system library differences may still cause hash \
     differences. The same environment hash means the same target, toolchain, \
     lockfile and version, not the same bytes: compare the binary's SHA256 to know \
     whether those match.";

impl Reproducibility {
    pub fn render(&self) -> String {
        format!(
            "target:           {}\n\
             rust:             {}\n\
             cargo.lock:       {}\n\
             build env hash:   {}\n\n\
             {REPRODUCIBILITY_STATEMENT}",
            self.target, self.rust_version, self.lockfile_hash, self.build_env_hash
        )
    }
}

pub fn build_env_hash(inputs: &[(&str, &str)]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let mut sorted: Vec<&(&str, &str)> = inputs.iter().collect();
    sorted.sort_by_key(|(name, _)| *name);
    for (name, value) in sorted {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(value.as_bytes());
        hasher.update(b"\n");
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_information_claims_no_more_than_its_hash_covers() {
        let said = super::REPRODUCIBILITY_STATEMENT;
        assert!(said.contains("SHA256"), "the statement does not say how the bytes are compared: {said}");
        assert!(
            !said.contains("the binary is reproducible") && said.contains("not the same bytes"),
            "the statement says a matching environment hash makes the binary reproducible, and the hash covers the environment only: {said}"
        );
    }

    fn key() -> PublicKey {
        PublicKey::Embedded("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into())
    }

    #[test]
    fn the_three_artifact_kinds_need_signatures() {
        for artifact in [
            "resolute-0.1.0-x86_64.tar.gz",
            "resolute_0.1.0_amd64.deb",
            "resolute-0.1.0.x86_64.rpm",
        ] {
            assert!(requires_signature(artifact), "{artifact}");
        }
        assert!(!requires_signature("README.md"));
        assert!(!requires_signature("resolute"));
    }

    #[test]
    fn a_signature_sits_beside_its_artifact() {
        assert_eq!(
            signature_path("resolute-0.1.0.tar.gz"),
            "resolute-0.1.0.tar.gz.minisig"
        );
    }

    #[test]
    fn a_good_signature_verifies() {
        let result = verify(&key(), Some("sig"), |_, _| true);
        assert_eq!(result, Verification::Verified);
        assert!(result.is_trustworthy());
        assert_eq!(result.exit(), crate::cli::Exit::Success);
    }

    #[test]
    fn a_bad_signature_fails_with_the_declared_message_and_exit_one() {
        let result = verify(&key(), Some("sig"), |_, _| false);
        assert_eq!(result, Verification::Failed);
        assert!(!result.is_trustworthy());
        assert_eq!(result.exit(), crate::cli::Exit::General);
        assert_eq!(result.message(), FAILED_MESSAGE);
        assert!(result.message().contains("Do not trust this installation."));
    }

    #[test]
    fn a_missing_signature_is_not_a_pass() {
        let result = verify(&key(), None, |_, _| true);
        assert_eq!(result, Verification::MissingSignature);
        assert!(!result.is_trustworthy());
    }

    #[test]
    fn a_build_with_no_embedded_key_cannot_report_itself_verified() {
        let result = verify(&PublicKey::Absent, Some("sig"), |_, _| true);
        assert_eq!(result, Verification::NoEmbeddedKey);
        assert!(!result.is_trustworthy());
        assert_eq!(result.exit(), crate::cli::Exit::General);
        assert!(result.message().contains("cannot verify itself"));
    }

    #[test]
    fn the_embedded_key_is_read_from_the_build_not_the_environment_at_runtime() {
        unsafe { std::env::set_var("RESOLUTE_MINISIGN_PUBKEY", "attacker-supplied-key") };
        assert_eq!(embedded_key(), PublicKey::Absent);
        unsafe { std::env::remove_var("RESOLUTE_MINISIGN_PUBKEY") };
    }

    #[test]
    fn every_failure_mode_tells_the_operator_not_to_trust_it() {
        for result in [
            Verification::Failed,
            Verification::MissingSignature,
            Verification::UnreadableSignature,
            Verification::NoEmbeddedKey,
        ] {
            assert!(!result.message().is_empty());
            assert!(!result.is_trustworthy());
        }
    }

    #[test]
    fn the_overlap_window_is_the_declared_one() {
        assert_eq!(ROTATION_OVERLAP_MONTHS, 6);
    }

    #[test]
    fn the_build_env_hash_is_stable_and_order_independent() {
        let a = build_env_hash(&[("rust", "1.97.1"), ("target", "x86_64-unknown-linux-musl")]);
        let b = build_env_hash(&[("target", "x86_64-unknown-linux-musl"), ("rust", "1.97.1")]);
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn a_different_environment_hashes_differently() {
        let a = build_env_hash(&[("rust", "1.97.1")]);
        let b = build_env_hash(&[("rust", "1.98.0")]);
        assert_ne!(a, b);
    }

    #[test]
    fn build_info_reports_the_comparable_facts_and_claims_nothing_more() {
        let info = Reproducibility {
            build_env_hash: build_env_hash(&[("rust", "1.97.1")]),
            target: "x86_64-unknown-linux-musl".into(),
            lockfile_hash: "abc123".into(),
            rust_version: "1.97.1".into(),
        };
        let rendered = info.render();
        assert!(rendered.contains("x86_64-unknown-linux-musl"));
        assert!(rendered.contains("1.97.1"));
        assert!(rendered.contains(&info.build_env_hash));
        assert!(rendered.contains("goal, not a guarantee"));
        assert!(rendered.contains("not the same bytes"));
        assert!(!rendered.to_lowercase().contains("binary is reproducible"));
    }
}
