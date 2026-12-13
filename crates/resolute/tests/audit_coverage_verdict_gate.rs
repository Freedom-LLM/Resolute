mod common;
use common::Fixture;
use std::os::unix::fs::PermissionsExt;

#[test]
fn no_coverage_is_not_a_clean_audit() {
    let fixture = Fixture::new("audit-coverage");
    let empty = fixture.cli(&["audit", "--redaction"]);
    assert!(!empty.ok && empty.all().contains("Nothing to scan"), "{}", empty.all());
    assert!(!empty.all().contains("No unredacted secrets found"));
    std::fs::create_dir_all(fixture.home().join("memory")).unwrap();
    std::fs::write(fixture.home().join("memory/notes.md"), "ordinary text\n").unwrap();
    let clean = fixture.cli(&["audit", "--redaction"]);
    assert!(clean.ok && clean.all().contains("1 files") && clean.all().contains("No unredacted secrets found"), "{}", clean.all());
    assert_ne!(empty.code, clean.code);
}

#[test]
fn unreadable_inputs_and_configuration_cannot_produce_a_clean_verdict() {
    let fixture = Fixture::new("audit-unreadable");
    let memory = fixture.home().join("memory");
    std::fs::create_dir_all(&memory).unwrap();
    let note = memory.join("notes.md");
    std::fs::write(&note, "ordinary text\n").unwrap();
    std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = fixture.cli(&["audit", "--redaction"]);
    assert!(!unreadable.ok && unreadable.all().contains("incomplete"), "{}", unreadable.all());
    assert!(!unreadable.all().contains("No unredacted secrets found"));
    std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o600)).unwrap();
    fixture.write_config("[broken");
    let broken = fixture.cli(&["audit", "--redaction"]);
    assert!(!broken.ok && broken.all().contains("audit unavailable"), "{}", broken.all());
    assert!(!broken.all().contains("No unredacted secrets found"));
}
