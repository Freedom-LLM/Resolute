mod common;

use resolute::storage::{Layout, atomic, perms::{self, Class, Policy}};
use std::os::unix::fs::PermissionsExt;

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn hash_stays_private(kind: &str) {
    let fixture = common::Fixture::new(kind);
    fixture.write_config("");
    let home = fixture.home();
    let layout = Layout::at(&home);
    let path = match kind {
        "administrator" => {
            resolute::daemon::credentials::set_the_password(&home, "a fixture password phrase").unwrap();
            resolute::daemon::credentials::password_path(&home)
        }
        "pairing" => {
            resolute::daemon::credentials::set_the_password(&home, "a fixture password phrase").unwrap();
            let (pairing, code) = resolute::daemon::devices::ask_to_pair(&home, "fixture", "192.0.2.1").unwrap();
            resolute::daemon::devices::approve_code(&home, &code, resolute::daemon::levels::Level::Write).unwrap();
            assert!(resolute::daemon::devices::approval_for(&home, &pairing).unwrap().is_some(), "the paired device never received its key");
            resolute::daemon::devices::book_path(&home)
        }
        "device-key" => {
            let made = fixture.cli_at_terminal(&["devices", "keys", "add", "fixture", "--agent", "example"]);
    assert!(made.ok, "the device key fixture could not be issued: {}", made.stderr);
            home.join("device_keys.json")
        }
        _ => unreachable!(),
    };
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let hash = match kind {
        "administrator" => &value["hash"],
        "pairing" => &value["paired"][0]["secret_sha256"],
        "device-key" => &value[0]["sha256"],
        _ => unreachable!(),
    };
    assert_eq!(hash.as_str().unwrap_or_default().len(), 64, "the fixture did not persist its credential hash");
    assert_eq!(mode(&path), 0o600, "{kind} hash was created readable by another account");
    let policy = Policy::from_config(Some("0640")).unwrap();
    let data = layout.daemon_log();
    atomic::write_replace(&data, b"ordinary data\n", policy, Class::Data).unwrap();
    assert_eq!(mode(&data), 0o640, "ordinary data did not follow the chosen mode");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    perms::sweep(&layout, policy, &resolute::daemon::log::DaemonLog::stderr_only());
    assert_eq!(mode(&path), 0o600, "{kind} hash stayed group-readable after the startup sweep");
    assert_eq!(mode(&data), 0o640, "tightening authority also narrowed ordinary data");
}

#[test]
fn the_administrator_hash_stays_private_under_a_shared_data_policy() {
    hash_stays_private("administrator");
}

#[test]
fn the_pairing_hashes_stay_private_under_a_shared_data_policy() {
    hash_stays_private("pairing");
}

#[test]
fn the_device_key_hashes_stay_private_under_a_shared_data_policy() {
    hash_stays_private("device-key");
}

fn private_writer(source: &str, name: &str, writes: usize) {
    let start = source.find(name).unwrap();
    let body = &source[start..];
    let body = &body[..body.find("\n}").unwrap()];
    assert!(!body.contains("Class::Data"), "{name} still assigns credential hashes to the data class");
    assert_eq!(body.matches("Class::Private").count(), writes, "{name} does not protect every hash write, including rollback");
}

#[test]
fn administrator_hash_creation_and_rollback_use_the_private_class() {
    let source = include_str!("../src/daemon/credentials.rs");
    private_writer(source, "fn set_the_password_checked(", 0);
    private_writer(source, "fn set_the_password_if_current(", 0);
    private_writer(source, "fn set_the_password_authorized_checked(", 2);
    let product = without_test_modules(source);
    let writes = product.matches("atomic::write_replace(").count() + product.matches("atomic::write_new(").count();
    let attempts = product.find("fn save_attempts(").expect("the attempt counter's writer was not found");
    let attempts = &product[attempts..];
    let attempts = &attempts[..attempts.find("\n}").unwrap()];
    assert_eq!(attempts.matches("Class::Data").count(), 1, "the attempt counter is the one data-class write in this file");
    assert_eq!(product.matches("Class::Data").count(), 1, "a credentials writer outside the attempt counter uses the data class");
    assert_eq!(writes, product.matches("Class::Private").count() + 1, "a credentials write does not name the private class");
    assert!(writes >= 3, "the census found {writes} writes; it is not reading the writers");
}

fn without_test_modules(source: &str) -> String {
    let mut product = String::new();
    let mut rest = source;
    while let Some(start) = rest.find("#[cfg(test)]\nmod ") {
        product.push_str(&rest[..start]);
        let body = &rest[start..];
        rest = &body[body.find("\n}\n").map_or(body.len(), |end| end + 3)..];
    }
    product.push_str(rest);
    product
}

#[test]
fn pairing_hash_writes_use_the_private_class() {
    private_writer(include_str!("../src/daemon/devices.rs"), "fn write_the_book(", 1);
}

#[test]
fn device_key_hash_writes_use_the_private_class() {
    private_writer(include_str!("../src/daemon/device_door.rs"), "fn save_device_book(", 1);
}

#[test]
fn the_manual_names_all_three_hash_files_as_owner_only() {
    let manual = include_str!("../docs/manual.md");
    let start = manual.find("`file_permissions` sets the mode").unwrap();
    let paragraph = manual[start..].split("\n\n").next().unwrap();
    for name in ["`admin_password.json`", "`devices.json`", "`device_keys.json`"] {
        assert!(paragraph.contains(name), "the owner-only list does not name {name}");
    }
    assert!(paragraph.contains("stay owner-only (0600) whatever it says"));
}
