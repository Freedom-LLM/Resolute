mod common;

use std::os::unix::fs::PermissionsExt;
use resolute::events::chain::KEY_FILE;

fn key_fixture() -> (common::Fixture, Vec<u8>) {
    let fixture = common::Fixture::new("history-key-archive");
    fixture.write_config("");
    std::fs::write(fixture.home().join("reviewed-note.md"), "Keep this reviewed note").unwrap();
    let key: Vec<u8> = (33..65).collect();
    let path = fixture.home().join(KEY_FILE);
    std::fs::write(&path, &key).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    (fixture, key)
}

#[test]
fn an_export_never_carries_the_installation_key_even_when_secrets_are_requested() {
    for secrets in [false, true] {
        let (fixture, key) = key_fixture();
        std::fs::hard_link(fixture.home().join(KEY_FILE), fixture.home().join("ordinary-copy.bin")).unwrap();
        let archive = fixture.root.join("copy.tar.gz");
        let mut args = vec!["export", archive.to_str().unwrap()];
        if secrets { args.push("--with-secrets"); }
        let result = fixture.cli(&args);
        assert!(result.ok, "{}", result.all());
        let entries = resolute::storage::archive::read(std::fs::File::open(&archive).unwrap()).unwrap();
        assert!(entries.iter().any(|entry| entry.path == std::path::Path::new("config.toml")));
        assert!(!entries.iter().any(|entry| entry.path == std::path::Path::new(KEY_FILE) || entry.data.windows(key.len()).any(|bytes| bytes == key)), "the installation key traveled in an export with secrets={secrets}");
    }
}

#[test]
fn an_encrypted_backup_never_carries_the_installation_key_or_its_alias() {
    let (fixture, key) = key_fixture();
    std::fs::hard_link(fixture.home().join(KEY_FILE), fixture.home().join("ordinary-copy.bin")).unwrap();
    let password = "correct horse battery";
    resolute::daemon::credentials::set_the_password(&fixture.home(), password).unwrap();
    let plan = resolute::backup::BackupPlan { enabled:true, time:"03:15".into(), days:vec!["every".into()], keep:2, folder:fixture.root.join("copies"), max_size:None };
    resolute::backup::initialize_backup_folder(&fixture.home(), &plan.folder, password, "this machine").unwrap();
    let snapshot = resolute::backup::create_backup_snapshot(&fixture.home(), &plan, 1, u64::MAX).unwrap().snapshot.unwrap();
    let restored = fixture.root.join("restored");
    common::restore_snapshot(&plan.folder, &snapshot, password, &restored).unwrap();
    assert_eq!(std::fs::read_to_string(restored.join("reviewed-note.md")).unwrap(), "Keep this reviewed note");
    for path in [restored.join(KEY_FILE), restored.join("ordinary-copy.bin")] {
        assert!(!path.exists(), "an encrypted backup restored an installation key under {} ({} bytes)", path.display(), key.len());
    }
}

#[test]
fn an_import_cannot_install_a_foreign_session_authentication_key() {
    let (fixture, _key) = key_fixture();
    let archive = fixture.root.join("foreign.tar.gz");
    resolute::storage::archive::write_dir_checked(&fixture.home(), std::fs::File::create(&archive).unwrap(), &|_| true, &|_| None, &|_, _| Ok(())).unwrap();
    let destination = fixture.root.join("imported");
    let result = fixture.cli(&["import", archive.to_str().unwrap(), "--into", destination.to_str().unwrap()]);
    assert!(result.ok, "{}", result.all());
    assert_eq!(std::fs::read_to_string(destination.join("reviewed-note.md")).unwrap(), "Keep this reviewed note");
    assert!(!destination.join(KEY_FILE).exists(), "a foreign archive installed its own session authentication key");
}
