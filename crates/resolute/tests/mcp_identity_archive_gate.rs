mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use common::Fixture;

fn identity_fixture(tag: &str, absolute: bool) -> (Fixture, Vec<u8>) {
    let fixture = Fixture::new(tag);
    let directory = fixture.home().join("transport");
    std::fs::create_dir_all(&directory).unwrap();
    let identity = directory.join("identity.der");
    let generated = std::process::Command::new("openssl").args(["genpkey", "-algorithm", "ED25519", "-outform", "DER", "-out"]).arg(&identity).output().unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    std::fs::set_permissions(&identity, std::fs::Permissions::from_mode(0o600)).unwrap();
    let bytes = std::fs::read(&identity).unwrap();
    assert!(bytes.len() > 32);
    std::fs::write(directory.join("certificate.der"), b"public certificate fixture").unwrap();
    let configured = if absolute { identity } else { PathBuf::from("transport/identity.der") };
    fixture.write_config(&format!("[mcp_server]\nidentity_file = {}\ncertificate_file = \"transport/certificate.der\"\n", serde_json::json!(configured.to_str().unwrap())));
    (fixture, bytes)
}

fn exported_members(fixture: &Fixture, with_secrets: bool) -> Vec<resolute::storage::archive::Entry> {
    let output = fixture.root.join(if with_secrets { "private.tar.gz" } else { "public.tar.gz" });
    let mut args = vec!["export", output.to_str().unwrap()];
    if with_secrets { args.push("--with-secrets"); }
    let said = fixture.cli(&args).all();
    assert!(output.is_file(), "the fixture exported nothing: {said}");
    resolute::storage::archive::read(std::fs::File::open(output).unwrap()).unwrap()
}

fn no_private_bytes(entries: &[resolute::storage::archive::Entry], key: &[u8]) {
    assert!(entries.iter().any(|entry| entry.path == Path::new("config.toml")), "the archive carried no configuration");
    assert!(entries.iter().any(|entry| entry.path == Path::new("transport/certificate.der") && entry.data == b"public certificate fixture"), "excluding the private identity also removed the public certificate");
    for entry in entries {
        assert!(!entry.data.windows(key.len()).any(|part| part == key), "the archive carries configured TLS private-key bytes in {}", entry.path.display());
    }
}

#[test]
fn a_default_export_omits_the_relative_configured_tls_private_key() {
    let (fixture, key) = identity_fixture("relative-identity-export", false);
    no_private_bytes(&exported_members(&fixture, false), &key);
}

#[test]
fn a_default_export_omits_the_absolute_configured_tls_private_key() {
    let (fixture, key) = identity_fixture("absolute-identity-export", true);
    no_private_bytes(&exported_members(&fixture, false), &key);
}

#[test]
fn a_hard_link_does_not_carry_the_private_identity_under_another_name() {
    let (fixture, key) = identity_fixture("linked-identity-export", false);
    std::fs::hard_link(fixture.home().join("transport/identity.der"), fixture.home().join("another-name.der")).unwrap();
    no_private_bytes(&exported_members(&fixture, false), &key);
}

#[test]
fn a_deliberate_export_with_secrets_can_carry_the_private_identity() {
    let (fixture, key) = identity_fixture("deliberate-identity-export", false);
    let entries = exported_members(&fixture, true);
    assert!(entries.iter().any(|entry| entry.path == Path::new("transport/identity.der") && entry.data == key), "the deliberate credential export omitted the configured private identity");
}

#[test]
fn an_encrypted_backup_restores_no_configured_tls_private_key() {
    let (fixture, key) = identity_fixture("identity-backup", false);
    let password = "correct horse battery";
    resolute::daemon::credentials::set_the_password(&fixture.home(), password).unwrap();
    let plan = resolute::backup::BackupPlan { enabled:true, time:"03:15".into(), days:vec!["every".into()], keep:2, folder:fixture.root.join("copies"), max_size:None };
    resolute::backup::initialize_backup_folder(&fixture.home(), &plan.folder, password, "this machine").unwrap();
    let snapshot = resolute::backup::create_backup_snapshot(&fixture.home(), &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let restored = fixture.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, password, &restored).unwrap();
    assert_eq!(std::fs::read(restored.join("transport/certificate.der")).unwrap(), b"public certificate fixture");
    assert!(!restored.join("transport/identity.der").exists(), "an encrypted backup restored configured TLS private-key bytes: {}", key.len());
}

fn dashboard_key_fixture(tag: &str) -> (Fixture, Vec<u8>, Vec<u8>) {
    let fixture = Fixture::new(tag);
    fixture.write_config("[dashboard]\nbind = \"192.0.2.10\"\n");
    let names = resolute::daemon::dashboard_tls::Names::for_listener("192.0.2.10", "", &[], Some("resolute-box"));
    resolute::daemon::dashboard_tls::certificate_for(&fixture.home(), &names).unwrap();
    let key = std::fs::read(resolute::daemon::dashboard_tls::key_path(&fixture.home())).unwrap();
    let certificate = std::fs::read(resolute::daemon::dashboard_tls::certificate_path(&fixture.home())).unwrap();
    assert!(key.len() > 32 && certificate.len() > 32);
    (fixture, key, certificate)
}

fn no_dashboard_key(entries: &[resolute::storage::archive::Entry], key: &[u8], certificate: &[u8]) {
    assert!(entries.iter().any(|entry| entry.path == Path::new("config.toml")), "the archive carried no configuration");
    assert!(entries.iter().any(|entry| entry.path == Path::new(resolute::daemon::dashboard_tls::CERTIFICATE_FILE) && entry.data == certificate), "leaving the dashboard's key out also left out its public certificate");
    for entry in entries {
        assert!(!entry.data.windows(key.len()).any(|part| part == key), "the archive carries the dashboard's TLS private key in {}", entry.path.display());
    }
}

#[test]
fn an_export_leaves_the_dashboards_tls_key_on_this_machine_even_with_secrets() {
    let (fixture, key, certificate) = dashboard_key_fixture("dashboard-key-export");
    no_dashboard_key(&exported_members(&fixture, false), &key, &certificate);
    no_dashboard_key(&exported_members(&fixture, true), &key, &certificate);
}

#[test]
fn an_encrypted_backup_restores_no_dashboard_tls_key() {
    let (fixture, key, certificate) = dashboard_key_fixture("dashboard-key-backup");
    let password = "correct horse battery";
    resolute::daemon::credentials::set_the_password(&fixture.home(), password).unwrap();
    let plan = resolute::backup::BackupPlan { enabled:true, time:"03:15".into(), days:vec!["every".into()], keep:2, folder:fixture.root.join("copies"), max_size:None };
    resolute::backup::initialize_backup_folder(&fixture.home(), &plan.folder, password, "this machine").unwrap();
    let snapshot = resolute::backup::create_backup_snapshot(&fixture.home(), &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let restored = fixture.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, password, &restored).unwrap();
    assert_eq!(std::fs::read(restored.join(resolute::daemon::dashboard_tls::CERTIFICATE_FILE)).unwrap(), certificate, "the backup did not carry the public certificate, so this measured nothing");
    assert!(!restored.join(resolute::daemon::dashboard_tls::KEY_FILE).exists(), "an encrypted backup restored the dashboard's TLS private key: {} bytes", key.len());
}
