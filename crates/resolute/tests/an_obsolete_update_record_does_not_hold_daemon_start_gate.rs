mod common;

use common::Fixture;
use resolute::update::apply::{Recovery, recover_unconfirmed};
use sha2::Digest;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn record_for(exe: &Path, phase: u64) -> (PathBuf, Vec<u8>) {
    let record = PathBuf::from(format!("{}.unconfirmed", exe.display()));
    let bytes = serde_json::to_vec(&serde_json::json!({"version": "0.3.0", "original": sha2::Sha256::digest(b"old release bytes").to_vec(), "placed": sha2::Sha256::digest(b"new release bytes").to_vec(), "home": null, "phase": phase})).unwrap();
    std::fs::write(&record, &bytes).unwrap();
    (record, bytes)
}

#[test]
fn a_record_of_another_installation_is_preserved_aside_without_changing_the_binary() {
    for phase in [0, 1, 2] {
        let fixture = Fixture::new("");
        let exe = fixture.root.join("resolute");
        let installed = b"a separately reinstalled release";
        std::fs::write(&exe, installed).unwrap();
        let previous = resolute::update::apply::previous_of(&exe);
        std::fs::write(&previous, b"old release bytes").unwrap();
        let (record, bytes) = record_for(&exe, phase);
        let result = recover_unconfirmed(&exe).expect("a record of another installation still blocks recovery");
        let Recovery::Notice(said) = result else { panic!("the obsolete record was not reported as a notice: {result:?}"); };
        assert!(!record.exists());
        assert_eq!(std::fs::read(&exe).unwrap(), installed);
        assert_eq!(std::fs::read(previous).unwrap(), b"old release bytes");
        let moved: Vec<_> = std::fs::read_dir(&fixture.root).unwrap().map(|entry| entry.unwrap().path())
            .filter(|path| path.file_name().unwrap().to_string_lossy().contains("unconfirmed.obsolete")).collect();
        assert_eq!(moved.len(), 1, "the obsolete record was lost or not moved once: {said}");
        assert_eq!(std::fs::read(&moved[0]).unwrap(), bytes);
        assert!(said.contains(record.to_str().unwrap()) && said.contains(moved[0].to_str().unwrap()) && said.contains("inspect"), "{said}");
        assert_eq!(recover_unconfirmed(&exe).unwrap(), Recovery::Nothing);
    }
}

#[test]
fn a_reinstalled_daemon_starts_after_preserving_its_obsolete_record() {
    let fixture = Fixture::new("");
    fixture.write_config("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='local0offline0key0064'\n[daemon]\nshutdown_grace_secs=1\n");
    let exe = fixture.root.join("resolute");
    std::fs::copy(common::BIN, &exe).unwrap();
    let (record, _) = record_for(&exe, 0);
    let stderr = fixture.root.join("stderr");
    let mut daemon = common::processes::Owned::adopt(Command::new(&exe).args(["daemon", "start"])
        .current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(&stderr).unwrap()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(15);
    while std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).is_err() {
        assert!(matches!(daemon.try_wait(), Ok(None)) && Instant::now() < deadline, "the reinstalled daemon remained down: {}", std::fs::read_to_string(&stderr).unwrap());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!record.exists());
    let said = std::fs::read_to_string(&stderr).unwrap();
    assert!(said.contains("unconfirmed") && said.contains("obsolete") && said.contains("inspect"), "{said}");
    fixture.stop_daemon();
    assert!(daemon.wait().unwrap().success());
}

#[test]
fn an_undecided_record_of_the_installed_release_still_refuses_start() {
    for installed_is_new in [false, true] {
        let fixture = Fixture::new("");
        fixture.write_config("[model]\nbackend='custom'\nid='test/model'\nbase_url='http://127.0.0.1:1'\napi_key='local0offline0key0064'\n[daemon]\nshutdown_grace_secs=1\n");
        let exe = fixture.root.join("resolute");
        std::fs::copy(common::BIN, &exe).unwrap();
        let binary = std::fs::read(&exe).unwrap();
        let known = sha2::Sha256::digest(&binary).to_vec();
        let other = sha2::Sha256::digest(b"old release bytes").to_vec();
        let (original, placed) = if installed_is_new { std::fs::write(resolute::update::apply::previous_of(&exe), b"old release bytes").unwrap(); (other, known) } else { (known, other) };
        let record = PathBuf::from(format!("{}.unconfirmed", exe.display()));
        std::fs::write(&record, serde_json::to_vec(&serde_json::json!({"version": "0.3.0", "original": original, "placed": placed, "home": null, "phase": 0})).unwrap()).unwrap();
        let out = Command::new(&exe).args(["daemon", "start"]).current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1").stdin(Stdio::null()).output().unwrap();
        assert!(!out.status.success(), "the daemon started while the matching update was undecided");
        assert!(!fixture.home().join("resolute.sock").exists());
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(said.contains("cut short") && said.contains("restored"), "{said}");
    }
}

#[test]
fn a_decided_record_of_the_installed_release_keeps_its_mismatched_decision() {
    for phase in [1, 2] {
        let fixture = Fixture::new("");
        let exe = fixture.root.join("resolute");
        let installed: &[u8] = if phase == 1 { b"old release bytes" } else { b"new release bytes" };
        std::fs::write(&exe, installed).unwrap();
        let (record, bytes) = record_for(&exe, phase);
        let why = recover_unconfirmed(&exe).unwrap_err();
        assert!(why.contains("decided placement"), "{why}");
        assert_eq!(std::fs::read(&exe).unwrap(), installed);
        assert_eq!(std::fs::read(&record).unwrap(), bytes);
    }
}
