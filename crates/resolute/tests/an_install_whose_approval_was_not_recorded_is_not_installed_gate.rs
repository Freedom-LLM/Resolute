mod common;

use common::Fixture;

fn package(fixture: &Fixture) -> std::path::PathBuf {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"Scout checks every source.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    dir
}

#[test]
fn gate_an_agent_whose_approval_could_not_be_recorded_is_not_installed_and_a_rerun_installs_it() {
    let fixture = Fixture::new("agent-approval-unrecorded");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let dir = package(&fixture);
    let installed_at = resolute::storage::Layout::at(fixture.home()).agents().join("scout");
    let record = installed_at.join(".approval.toml");
    std::fs::create_dir_all(record.join("in-the-way")).unwrap();

    let first = fixture.cli_stdin(&["agent", "install", dir.to_str().unwrap()], &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE));
    let listed = fixture.cli(&["agent", "list"]);
    let manifest_written = installed_at.join("resolute.toml").exists();
    println!("{}\n{}", first.all(), listed.all());

    std::fs::remove_dir_all(&record).unwrap();
    let again = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    println!("{}", again.all());

    assert!(!first.ok, "an agent was installed with no record of what was approved: {}", first.all());
    assert!(first.all().contains("approved"), "the refusal does not say what could not be recorded: {}", first.all());
    assert!(!manifest_written, "the manifest was written for an install that was refused");
    assert!(!listed.all().contains("scout"), "a refused install is listed: {}", listed.all());
    assert!(again.ok, "the same install run again did not complete: {}", again.all());
    assert!(record.is_file(), "the rerun did not record what was approved");
}
