mod common;

use common::Fixture;
use serde_json::json;

#[test]
fn an_unknown_message_recipient_gets_the_installed_names() {
    let fixture = Fixture::new("message-recipient-notice");
    let layout = resolute::storage::Layout::at(fixture.home());
    let installed = resolute::agents::builtin::known(&layout);
    assert!(!installed.is_empty(), "the fixture has no installed agent to name");
    let args = json!({"recipient":"absent-recipient", "message_type":"question", "content":"Which source?"});
    let refusal = resolute::tools::message::run(&layout, Default::default(), "sender", args.as_object().unwrap(), Default::default(), None).unwrap_err();
    assert!(installed.iter().all(|agent| refusal.contains(&agent.name)) && refusal.contains("Installed agents:"), "the refusal did not give the model the installed names: {refusal}");
    assert!(!refusal.contains("resolute agent list"), "the model was sent to an operator command: {refusal}");
}

#[test]
fn spawn_names_the_mode_and_skill_constraints_it_inherits() {
    let summary = resolute::tools::NATIVE.iter().find(|tool| tool.name == "Spawn").unwrap().summary;
    assert!(summary.contains("parent's mode policy") && summary.contains("skill fences") && !summary.contains("no inherited mode"), "the model was told a child escapes its parent's mode: {summary}");
}

#[test]
fn both_entry_points_restore_an_abandoned_placement_before_proceeding() {
    use sha2::Digest;
    use std::os::unix::fs::PermissionsExt;
    for args in [vec!["update", "--yes"], vec!["update", "check"], vec!["daemon", "start"]] {
        let fixture = Fixture::new("abandoned-update-entry");
        let executable = fixture.root.join("resolute");
        let previous = resolute::update::apply::previous_of(&executable);
        std::fs::copy(common::BIN, &executable).unwrap();
        let original = b"#!/bin/sh\necho restored\n";
        std::fs::write(&previous, original).unwrap();
        std::fs::set_permissions(&previous, std::fs::Permissions::from_mode(0o755)).unwrap();
        let placed = std::fs::read(&executable).unwrap();
        let record = json!({"version":"0.3.0", "original":sha2::Sha256::digest(original).to_vec(), "placed":sha2::Sha256::digest(&placed).to_vec(), "home":fixture.home()});
        let pending = executable.with_file_name("resolute.unconfirmed");
        std::fs::write(&pending, serde_json::to_vec(&record).unwrap()).unwrap();
        let output = std::process::Command::new(&executable).args(args).env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).stdin(std::process::Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && said.contains("cut short") && said.contains("put back") && said.contains("Run the restored command again"), "the entry point used an unconfirmed release: {said}");
        assert_eq!(std::fs::read(&executable).unwrap(), original);
        assert!(!pending.exists());
        let outcome = resolute::daemon::updates::known_releases(&fixture.home());
        assert!(!outcome.installed && outcome.outcome.as_deref().is_some_and(|text| text.contains("put back")), "the restored state was not recorded: {outcome:?}");
    }
}
