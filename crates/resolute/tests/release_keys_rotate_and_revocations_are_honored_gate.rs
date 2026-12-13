mod common;

use common::Fixture;
use std::path::{Path, PathBuf};
use std::process::Command;
use resolute::security::signing::PublicKey;

struct Keys { root: PathBuf, first: String, second: String }

impl Keys {
    fn new(root: &Path) -> Self {
        let mut public = Vec::new();
        for name in ["first", "second"] {
            let secret = root.join(format!("{name}.key"));
            let key = root.join(format!("{name}.pub"));
            let result = Command::new("minisign").args(["-G", "-W", "-f", "-s"]).arg(secret).arg("-p").arg(&key).output().unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            public.push(std::fs::read_to_string(key).unwrap().lines().nth(1).unwrap().to_string());
        }
        Self { root: root.to_path_buf(), first: public.remove(0), second: public.remove(0) }
    }

    fn sign(&self, name: &str, bytes: &[u8], comment: &str, label: &str) -> String {
        let message = self.root.join(label);
        let signature = self.root.join(format!("{label}.minisig"));
        std::fs::write(&message, bytes).unwrap();
        let result = Command::new("minisign").args(["-S", "-s"]).arg(self.root.join(format!("{name}.key"))).arg("-m").arg(message).arg("-x").arg(&signature).arg("-t").arg(comment).output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        std::fs::read_to_string(signature).unwrap()
    }

    fn metadata(&self, signer: &str) -> String {
        let body = serde_json::json!({"revoked": [&self.first]}).to_string();
        let signature = self.sign(signer, body.as_bytes(), "Release key revocations", "revocations");
        serde_json::json!({"body": body, "signature": signature}).to_string()
    }
}

fn ahead() -> String {
    format!("{}.0.0", resolute::update::Version::current().major + 1)
}

#[test]
fn the_next_release_key_verifies_during_the_overlap() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("second", bytes, "release", "release");
    let set = format!("{}\n{}", keys.first, keys.second);
    assert!(resolute::cli::version_cmd::signed_by(&set, &signature, bytes), "the embedded set did not accept the next key");
}

#[test]
fn a_revoked_release_key_no_longer_verifies() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("first", bytes, "release", "release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    assert!(!resolute::cli::version_cmd::signed_by(&format!("{}\n{}", keys.first, keys.second), &signature, bytes), "a revoked key still verified a release");
}

#[test]
fn the_revoked_key_cannot_authorize_its_own_revocation_list() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("first", bytes, "release", "release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("first"));
    assert!(!resolute::cli::version_cmd::signed_by(&format!("{}\n{}", keys.first, keys.second), &signature, bytes), "a revoked signer authorized the revocation list");
}

#[test]
fn a_revoked_package_signer_cannot_fall_through_to_community_trust() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"package manifest";
    let signature = keys.sign("first", bytes, "package", "manifest");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    let community = vec![("publisher".into(), keys.first.clone())];
    let signer = resolute::skills::install::signing_identity(bytes, &signature, Some(&format!("{}\n{}", keys.first, keys.second)), &community);
    assert_eq!(signer.matched, resolute::skills::signing::KeyMatch::None, "the revoked package signer remained trusted");
}

#[test]
fn the_version_verifier_uses_the_same_key_set() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"installed bytes";
    let signature = keys.sign("second", bytes, "binary", "installed");
    let exe = fixture.root.join("binary");
    let sig = fixture.root.join("binary.minisig");
    std::fs::write(&exe, bytes).unwrap();
    std::fs::write(&sig, signature).unwrap();
    let key = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    let (result, _) = resolute::cli::version_cmd::verify_binary_saying_why(&key, &exe, &sig);
    assert!(result.is_trustworthy(), "the version verifier rejected the next embedded key: {result:?}");
}

#[test]
fn authenticated_revocations_keep_the_surviving_key_and_survive_metadata_omission() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("second", bytes, "release", "release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    let set = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    let policy = resolute::security::signing::with_signature_metadata(&set, &signature).unwrap();
    assert_eq!(resolute::security::signing::verified_key(&policy, &signature, bytes).unwrap(), keys.second);
    let exe = fixture.root.join("installed");
    resolute::security::signing::remember_revocations(&fixture.home(), &policy).unwrap();
    let loaded = resolute::security::signing::keys_at(&fixture.home(), &set).unwrap();
    let old = keys.sign("first", bytes, "release", "old");
    assert!(resolute::security::signing::verified_key(&loaded, &old, bytes).unwrap_err().contains("revoked"));
    assert_eq!(resolute::security::signing::verified_key(&loaded, &signature, bytes).unwrap(), keys.second);
    let community = vec![("publisher".into(), keys.first.clone())];
    let denied = resolute::skills::install::signing_identity_with_policy(bytes, &old, &loaded, &community);
    assert_eq!(denied.matched, resolute::skills::signing::KeyMatch::None);
    let allowed = resolute::skills::install::signing_identity_with_policy(bytes, &signature, &loaded, &community);
    assert_eq!(allowed.matched, resolute::skills::signing::KeyMatch::Embedded);
    assert_eq!(allowed.key.as_deref(), Some(keys.second.as_str()));
    let sig = fixture.root.join("installed.minisig");
    std::fs::write(&exe, bytes).unwrap();
    std::fs::write(&sig, &old).unwrap();
    let (result, why) = resolute::cli::version_cmd::verify_binary_saying_why(&loaded, &exe, &sig);
    assert!(!result.is_trustworthy());
    assert!(why.unwrap().contains("revoked"));
    std::fs::write(&sig, &signature).unwrap();
    let (result, why) = resolute::cli::version_cmd::verify_binary_saying_why(&loaded, &exe, &sig);
    assert!(result.is_trustworthy());
    assert!(why.unwrap().contains(&keys.second));
    let used = resolute::skills::install::signing_identity(bytes, &signature, Some(&format!("{}\n{}", keys.first, keys.second)), &[]);
    assert_eq!(used.matched, resolute::skills::signing::KeyMatch::Embedded);
    assert_eq!(used.key.as_deref(), Some(keys.second.as_str()));
    let artifact = resolute::update::release::artifact_for(&ahead(), "x86_64-unknown-linux-musl").unwrap();
    let sig = keys.sign("second", bytes, &resolute::update::release::signed_comment(&artifact), "offered");
    let fetched = resolute::update::release::Fetched { version: ahead(), artifact, binary: bytes.to_vec(), signature: format!("{sig}release-revocations: {}\n", keys.metadata("second")) };
    assert_eq!(resolute::update::release::verify_release(&fetched, &set).unwrap(), keys.second);
}

#[test]
fn damaged_saved_revocations_and_unsigned_metadata_fail_closed() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let set = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    std::fs::write(resolute::security::signing::revocation_path(&fixture.home()), b"not a policy").unwrap();
    assert!(resolute::security::signing::keys_at(&fixture.home(), &set).is_err());
    let bytes = b"release bytes";
    let signature = keys.sign("second", bytes, "release", "release");
    let bad = format!("{signature}release-revocations: {{\"body\":\"{{}}\",\"signature\":\"unsigned\"}}\n");
    assert!(resolute::security::signing::verified_key(&set, &bad, bytes).is_err());
    let duplicate = format!("{signature}release-revocations: {}\nrelease-revocations: {}\n", keys.metadata("second"), keys.metadata("second"));
    assert!(resolute::security::signing::verified_key(&set, &duplicate, bytes).is_err());
}

#[test]
fn metadata_signed_by_the_next_key_keeps_an_unrevoked_current_key_valid() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("first", bytes, "release", "release");
    let body = serde_json::json!({"revoked": []}).to_string();
    let metadata_signature = keys.sign("second", body.as_bytes(), "Release key revocations", "empty-policy");
    let record = serde_json::json!({"body": body, "signature": metadata_signature}).to_string();
    let signature = format!("{signature}release-revocations: {record}\n");
    let key = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    assert_eq!(resolute::security::signing::verified_key(&key, &signature, bytes).unwrap(), keys.first);
    let checked = resolute::security::signing::verify(&key, Some(&signature), |key, signature| resolute::cli::version_cmd::signed_by(key, signature, bytes));
    assert!(checked.is_trustworthy());
}

#[test]
fn saving_revocations_never_changes_the_installation_directory_mode() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bin = fixture.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let set = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    let signature = keys.sign("second", b"release bytes", "release", "mode-release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    let policy = resolute::security::signing::with_signature_metadata(&set, &signature).unwrap();
    resolute::security::signing::remember_revocations(&fixture.home(), &policy).unwrap();
    assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755, "saving revocations tightened the installation directory");
    assert!(std::fs::read_dir(&bin).unwrap().next().is_none(), "saving revocations left state or a lock in the installation directory");
    assert_eq!(std::fs::metadata(fixture.home()).unwrap().permissions().mode() & 0o777, 0o700, "the revocation data root is not owner-only");
    let state = resolute::security::signing::revocation_path(&fixture.home());
    assert!(state.starts_with(fixture.home()));
    assert_eq!(std::fs::metadata(state).unwrap().permissions().mode() & 0o777, 0o600, "saved revocations are not owner-only");
}

#[test]
fn an_older_key_cannot_revoke_its_replacement() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let body = serde_json::json!({"revoked": [&keys.second]}).to_string();
    let record_signature = keys.sign("first", body.as_bytes(), "Release key revocations", "reverse-policy");
    let record = serde_json::json!({"body": body, "signature": record_signature}).to_string();
    let signature = keys.sign("first", b"release bytes", "release", "reverse-release");
    let signature = format!("{signature}release-revocations: {record}\n");
    let set = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    assert!(resolute::security::signing::with_signature_metadata(&set, &signature).is_err(), "the older key revoked its replacement");
}

#[test]
fn saved_revocations_keep_their_order_across_another_key_rotation() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let public = fixture.root.join("third.pub");
    let result = Command::new("minisign").args(["-G", "-W", "-f", "-s"]).arg(fixture.root.join("third.key")).arg("-p").arg(&public).output().unwrap();
    assert!(result.status.success());
    let third = std::fs::read_to_string(public).unwrap().lines().nth(1).unwrap().to_string();
    let old_set = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    let old = keys.sign("second", b"release bytes", "release", "old-policy-release");
    let old = format!("{old}release-revocations: {}\n", keys.metadata("second"));
    let policy = resolute::security::signing::with_signature_metadata(&old_set, &old).unwrap();
    resolute::security::signing::remember_revocations(&fixture.home(), &policy).unwrap();
    let expanded = PublicKey::Embedded(format!("{}\n{}\n{third}", keys.first, keys.second));
    let policy = resolute::security::signing::keys_at(&fixture.home(), &expanded).unwrap();
    let body = serde_json::json!({"revoked": [&keys.second]}).to_string();
    let signed = keys.sign("third", body.as_bytes(), "Release key revocations", "third-policy");
    let record = serde_json::json!({"body": body, "signature": signed}).to_string();
    let newest = keys.sign("third", b"release bytes", "release", "newest-release");
    let newest = format!("{newest}release-revocations: {record}\n");
    let policy = resolute::security::signing::with_signature_metadata(&policy, &newest).unwrap();
    resolute::security::signing::remember_revocations(&fixture.home(), &policy).unwrap();
    let loaded = resolute::security::signing::keys_at(&fixture.home(), &expanded).unwrap();
    assert_eq!(resolute::security::signing::verified_key(&loaded, &newest, b"release bytes").unwrap(), third);
    let middle = keys.sign("second", b"release bytes", "release", "middle-release");
    assert!(resolute::security::signing::verified_key(&loaded, &middle, b"release bytes").unwrap_err().contains("revoked"));
    let first = keys.sign("first", b"release bytes", "release", "first-release");
    assert!(resolute::security::signing::verified_key(&loaded, &first, b"release bytes").unwrap_err().contains("revoked"));
}

#[test]
fn an_installation_that_skipped_a_release_ignores_an_unknown_signer() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let public = fixture.root.join("third.pub");
    assert!(Command::new("minisign").args(["-G", "-W", "-f", "-s"]).arg(fixture.root.join("third.key")).arg("-p").arg(&public).output().unwrap().status.success());
    let body = serde_json::json!({"revoked": [&keys.first]}).to_string();
    let record_signature = keys.sign("third", body.as_bytes(), "Release key revocations", "future-policy");
    let record = serde_json::json!({"body": body, "signature": record_signature}).to_string();
    let bytes = b"release bytes";
    let artifact = resolute::update::release::artifact_for(&ahead(), "x86_64-unknown-linux-musl").unwrap();
    let signature = keys.sign("second", bytes, &resolute::update::release::signed_comment(&artifact), "offered-release");
    let fetched = resolute::update::release::Fetched { version: ahead(), artifact, binary: bytes.to_vec(), signature: format!("{signature}release-revocations: {record}\n") };
    let old = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    assert_eq!(resolute::update::release::verify_release(&fetched, &old).unwrap(), keys.second);
}

#[test]
fn an_installation_that_skipped_a_release_ignores_an_unknown_target() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let public = fixture.root.join("third.pub");
    assert!(Command::new("minisign").args(["-G", "-W", "-f", "-s"]).arg(fixture.root.join("third.key")).arg("-p").arg(&public).output().unwrap().status.success());
    let third = std::fs::read_to_string(public).unwrap().lines().nth(1).unwrap().to_string();
    let body = serde_json::json!({"revoked": [third]}).to_string();
    let record_signature = keys.sign("second", body.as_bytes(), "Release key revocations", "future-target-policy");
    let record = serde_json::json!({"body": body, "signature": record_signature}).to_string();
    let bytes = b"release bytes";
    let signature = keys.sign("second", bytes, "release", "offered-release");
    let signature = format!("{signature}release-revocations: {record}\n");
    let old = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    assert_eq!(resolute::security::signing::verified_key(&old, &signature, bytes).unwrap(), keys.second);
}

#[test]
fn multiple_proofs_allow_each_installation_to_use_its_known_survivor() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let body = serde_json::json!({"revoked": []}).to_string();
    let proofs = [keys.sign("first", body.as_bytes(), "policy", "first-proof"), keys.sign("second", body.as_bytes(), "policy", "second-proof")];
    let record = serde_json::json!({"body": body, "signatures": proofs});
    let bytes = b"release bytes";
    let signature = keys.sign("first", bytes, "release", "multiple-release");
    let signature = format!("{signature}release-revocations: {record}\n");
    assert_eq!(resolute::security::signing::verified_key(&PublicKey::Embedded(keys.first.clone()), &signature, bytes).unwrap(), keys.first);
}

#[test]
fn cached_revocations_survive_removal_of_their_signer_from_the_key_set() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("second", bytes, "release", "cache-release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    let all = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    let policy = resolute::security::signing::with_signature_metadata(&all, &signature).unwrap();
    resolute::security::signing::remember_revocations(&fixture.home(), &policy).unwrap();
    let reduced = resolute::security::signing::keys_at(&fixture.home(), &PublicKey::Embedded(keys.first.clone())).unwrap();
    let old = keys.sign("first", bytes, "release", "cache-old");
    assert!(resolute::security::signing::verified_key(&reduced, &old, bytes).unwrap_err().contains("revoked"));
}

#[test]
fn a_bad_known_proof_is_refused_even_when_its_target_is_unknown() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let body = serde_json::json!({"revoked": [&keys.second]}).to_string();
    let proof = keys.sign("first", b"different policy", "policy", "bad-proof");
    let record = serde_json::json!({"body": body, "signature": proof});
    let signature = keys.sign("first", b"release bytes", "release", "bad-known-release");
    let signature = format!("{signature}release-revocations: {record}\n");
    assert!(resolute::security::signing::verified_key(&PublicKey::Embedded(keys.first.clone()), &signature, b"release bytes").is_err());
}

#[test]
fn ignored_unknown_metadata_is_not_saved_for_a_later_key_set() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let signature = keys.sign("first", b"release bytes", "release", "ignored-release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    let old = PublicKey::Embedded(keys.first.clone());
    let policy = resolute::security::signing::with_signature_metadata(&old, &signature).unwrap();
    resolute::security::signing::remember_revocations(&fixture.home(), &policy).unwrap();
    assert!(!resolute::security::signing::revocation_path(&fixture.home()).exists());
    assert_eq!(resolute::security::signing::verified_key(&policy, &signature, b"release bytes").unwrap(), keys.first);
}

#[test]
fn installed_metadata_is_cached_before_a_later_release_omits_it() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let bytes = b"release bytes";
    let signature = keys.sign("second", bytes, "release", "bootstrap-release");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    let installed = fixture.root.join("installed.minisig");
    std::fs::write(&installed, signature).unwrap();
    let set = PublicKey::Embedded(format!("{}\n{}", keys.first, keys.second));
    let policy = resolute::security::signing::keys_with_installed_signature(&fixture.home(), &set, &installed).unwrap();
    let old = keys.sign("first", bytes, "release", "bootstrap-old");
    assert!(resolute::security::signing::verified_key(&policy, &old, bytes).unwrap_err().contains("revoked"));
    let reloaded = resolute::security::signing::keys_at(&fixture.home(), &set).unwrap();
    assert!(resolute::security::signing::verified_key(&reloaded, &old, bytes).unwrap_err().contains("revoked"));
}

#[test]
fn packaging_accepts_the_next_key_and_refuses_a_revoked_signer() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = fixture.root.join("package");
    std::fs::create_dir_all(root.join("dist")).unwrap();
    std::fs::create_dir_all(root.join("packaging")).unwrap();
    for entry in std::fs::read_dir(crate_root.join("packaging")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() { std::fs::copy(entry.path(), root.join("packaging").join(entry.file_name())).unwrap(); }
    }
    for file in ["VERSION", "LICENSE", "THIRD-PARTY-LICENSES", "packaging/apparmor/resolute", "packaging/apparmor/manage.sh", "packaging/systemd/resolute.service", "packaging/systemd/resolute.socket"] {
        let to = root.join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(crate_root.join(file), to).unwrap();
    }
    let version = std::fs::read_to_string(root.join("VERSION")).unwrap().trim().to_string();
    let name = format!("resolute-v{version}-x86_64-linux-musl");
    let artifact = root.join("dist").join(&name);
    let bytes = b"unexecuted artifact";
    std::fs::write(&artifact, bytes).unwrap();
    let hash = Command::new("sha256sum").arg(&name).current_dir(root.join("dist")).output().unwrap();
    assert!(hash.status.success());
    std::fs::write(root.join("dist").join(format!("{name}.sha256")), hash.stdout).unwrap();
    let run = || Command::new("sh").arg(root.join("packaging/build-deb.sh")).arg("amd64").env("RESOLUTE_BUILD_HOST", "packager").env("RESOLUTE_HOME", fixture.home()).env("RESOLUTE_MINISIGN_PUBKEY", &keys.first).env("RESOLUTE_MINISIGN_NEXT_PUBKEY", &keys.second).env("RESOLUTE_PACKAGE_VERIFIER", env!("CARGO_BIN_EXE_resolute-release-verifier")).output().unwrap();
    let signature = keys.sign("second", bytes, "artifact", "packaged-next");
    std::fs::write(root.join("dist").join(format!("{name}.minisig")), signature).unwrap();
    let answer = run();
    assert!(answer.status.success(), "next key refused: {}", String::from_utf8_lossy(&answer.stderr));
    let signature = keys.sign("first", bytes, "artifact", "packaged-old");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    std::fs::write(root.join("dist").join(format!("{name}.minisig")), signature).unwrap();
    let answer = run();
    assert!(!answer.status.success(), "a revoked signer was packaged");
    assert!(String::from_utf8_lossy(&answer.stderr).contains("revoked"));
    let signature = keys.sign("second", bytes, "artifact", "packaged-survivor");
    let signature = format!("{signature}release-revocations: {}\n", keys.metadata("second"));
    std::fs::write(root.join("dist").join(format!("{name}.minisig")), signature).unwrap();
    assert!(run().status.success(), "the surviving signer was refused");
    let signature = keys.sign("first", bytes, "artifact", "packaged-omission");
    std::fs::write(root.join("dist").join(format!("{name}.minisig")), signature).unwrap();
    let answer = run();
    assert!(!answer.status.success(), "omitted metadata restored a retired package signer");
    assert!(String::from_utf8_lossy(&answer.stderr).contains("revoked"));
}

#[test]
fn the_signing_script_requires_proofs_from_every_unrevoked_embedded_key() {
    let fixture = Fixture::new("");
    let keys = Keys::new(&fixture.root);
    let root = fixture.root.join("release-tree");
    std::fs::create_dir_all(root.join("ops")).unwrap();
    std::fs::create_dir_all(root.join("dist")).unwrap();
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::copy(crate_root.join("ops/sign-release.sh"), root.join("ops/sign-release.sh")).unwrap();
    std::fs::create_dir_all(root.join("install")).unwrap();
    std::fs::copy(crate_root.join("install/install.sh"), root.join("install/install.sh")).unwrap();
    std::fs::write(root.join("VERSION"), "1.0.0\n").unwrap();
    let name = "resolute-1.0.0-source.tar.gz";
    std::fs::write(root.join("dist").join(name), b"source bytes").unwrap();
    let hash = Command::new("sha256sum").arg(name).current_dir(root.join("dist")).output().unwrap();
    assert!(hash.status.success());
    std::fs::write(root.join("dist").join(format!("{name}.sha256")), hash.stdout).unwrap();
    let body = serde_json::json!({"revoked": []}).to_string();
    let first = keys.sign("first", body.as_bytes(), "policy", "ops-first");
    let second = keys.sign("second", body.as_bytes(), "policy", "ops-second");
    let record = fixture.root.join("policy.json");
    std::fs::write(&record, serde_json::json!({"body": body, "signature": first}).to_string()).unwrap();
    let run = || Command::new("sh").arg(root.join("ops/sign-release.sh")).env("RESOLUTE_SECRET_KEY", keys.root.join("first.key")).env("RESOLUTE_MINISIGN_PUBKEY", &keys.first).env("RESOLUTE_MINISIGN_NEXT_PUBKEY", &keys.second).env("RESOLUTE_REVOCATIONS_FILE", &record).output().unwrap();
    let answer = run();
    assert!(!answer.status.success(), "signing published metadata without every trusted key's proof");
    assert!(String::from_utf8_lossy(&answer.stderr).contains("every still-trusted embedded key"));
    std::fs::write(&record, serde_json::json!({"body": body, "signatures": [first, second]}).to_string()).unwrap();
    let answer = run();
    assert!(answer.status.success(), "complete proofs refused: {}", String::from_utf8_lossy(&answer.stderr));
}
