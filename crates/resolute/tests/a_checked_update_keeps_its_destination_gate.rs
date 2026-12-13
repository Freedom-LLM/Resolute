mod common;

use common::Fixture;
use resolute::update::apply::{self, Applied, Service};
use resolute::update::release::Fetched;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn binary(path: &Path, version: &str) {
    std::fs::write(path, format!("#!/bin/sh\necho resolute {version}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn release() -> Fetched {
    Fetched { version: "0.2.0".into(), artifact: "resolute-v0.2.0-x86_64-linux-musl".into(), binary: b"#!/bin/sh\necho resolute 0.2.0\n".to_vec(), signature: "signature".into() }
}

struct Swapping {
    path: PathBuf,
    held: PathBuf,
    outside: PathBuf,
    directory: bool,
}

impl Service for Swapping {
    fn daemon_running(&mut self) -> bool {
        if self.directory {
            std::fs::rename(&self.path, &self.held).unwrap();
        } else {
            std::fs::remove_file(&self.path).unwrap();
        }
        std::os::unix::fs::symlink(&self.outside, &self.path).unwrap();
        false
    }
    fn restart(&mut self) -> Result<(), String> { panic!("no daemon was running") }
    fn answering_pid(&mut self) -> Option<u32> { panic!("no daemon was running") }
    fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { panic!("no daemon was running") }
}

#[test]
fn changing_the_installation_alias_after_the_lock_does_not_change_the_binary_updated() {
    let fixture = Fixture::new("update-alias-swap");
    let installed = fixture.project().join("installed");
    let outside = fixture.project().join("other");
    let alias = fixture.project().join("resolute");
    binary(&installed, "0.1.0");
    binary(&outside, "0.9.0");
    let original_outside = std::fs::read(&outside).unwrap();
    std::os::unix::fs::symlink(&installed, &alias).unwrap();
    let mut service = Swapping { path: alias.clone(), held: PathBuf::new(), outside: outside.clone(), directory: false };
    let result = apply::install_release(&alias, &release(), &mut service, Duration::from_secs(5)).unwrap();
    assert!(matches!(result, Applied::Installed { .. }), "{result:?}");
    assert_eq!(std::fs::read(&outside).unwrap(), original_outside);
    assert_eq!(std::fs::read(&installed).unwrap(), release().binary, "the checked installation was not updated");
    assert_eq!(std::fs::read_link(&alias).unwrap(), outside, "the caller's changed alias was replaced");
}

#[test]
fn changing_the_installation_parent_after_the_lock_does_not_write_through_its_replacement() {
    let fixture = Fixture::new("update-parent-swap");
    let dir = fixture.project().join("bin");
    let held = fixture.project().join("held");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    binary(&dir.join("resolute"), "0.1.0");
    binary(&outside.join("resolute"), "0.9.0");
    let original_outside = std::fs::read(outside.join("resolute")).unwrap();
    let mut service = Swapping { path: dir.clone(), held: held.clone(), outside: outside.clone(), directory: true };
    let result = apply::install_release(&dir.join("resolute"), &release(), &mut service, Duration::from_secs(5)).unwrap();
    assert!(matches!(result, Applied::Installed { .. }), "{result:?}");
    assert_eq!(std::fs::read(outside.join("resolute")).unwrap(), original_outside, "the replacement parent was updated");
    assert_eq!(std::fs::read(held.join("resolute")).unwrap(), release().binary);
    assert!(!outside.join("resolute.previous").exists());
    assert!(!outside.join("resolute.minisig").exists());
}

#[test]
fn changing_the_binary_entry_after_the_lock_keeps_the_checked_binary_for_rollback() {
    let fixture = Fixture::new("update-binary-swap");
    let installed = fixture.project().join("resolute");
    let outside = fixture.root.join("other");
    binary(&installed, "0.1.0");
    binary(&outside, "0.9.0");
    let original = std::fs::read(&installed).unwrap();
    let original_outside = std::fs::read(&outside).unwrap();
    let mut service = Swapping { path: installed.clone(), held: PathBuf::new(), outside: outside.clone(), directory: false };
    let result = apply::install_release(&installed, &release(), &mut service, Duration::from_secs(5)).unwrap();
    assert!(matches!(result, Applied::Installed { .. }), "{result:?}");
    assert_eq!(std::fs::read(&outside).unwrap(), original_outside);
    let previous = apply::previous_of(&installed);
    assert!(!std::fs::symlink_metadata(&previous).unwrap().file_type().is_symlink(), "rollback kept the replacement link");
    assert_eq!(std::fs::read(previous).unwrap(), original, "rollback kept a replacement binary");
}
