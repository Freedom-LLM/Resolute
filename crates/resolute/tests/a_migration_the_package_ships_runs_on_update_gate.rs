mod common;

use common::Fixture;

fn package_at(fixture: &Fixture, version: &str, script: Option<(&str, &str)>) -> String {
    let package = fixture.root.join(format!("migscout-{version}"));
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        format!("[agent]\nname = \"migscout\"\nversion = \"{version}\"\nsummary = \"Keeps notes\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"keeper\"\npersona = \"Answer briefly.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n"),
    )
    .unwrap();
    if let Some((name, body)) = script {
        std::fs::write(package.join(name), body).unwrap();
    }
    package.display().to_string()
}

#[test]
fn a_migration_script_beside_the_manifest_runs_once_on_the_update_it_shipped_with() {
    let fixture = Fixture::new("package-migration");
    let first = fixture.cli(&["agent", "install", &package_at(&fixture, "1.0.0", None)]);
    assert!(first.ok, "{}", first.all());
    let armed = fixture.cli(&["agent", "activate", "migscout"]);
    assert!(armed.ok, "{}", armed.all());
    let memory = fixture.home().join("memory").join("agent_migscout");
    std::fs::create_dir_all(&memory).unwrap();
    std::fs::write(memory.join("MEMORY.md"), "# Memory\n").unwrap();

    let second = fixture.cli(&[
        "agent",
        "install",
        &package_at(&fixture, "2.0.0", Some(("migrate.sh", "printf migrated > \"$1/MIGRATED\"\n"))),
    ]);
    assert!(second.ok, "{}", second.all());
    assert!(
        !second.all().contains("registered - not yet activated") && second.all().contains("resolute agent update migscout"),
        "an install over an active agent says it is not activated, or does not name the update that loads it: {}",
        second.all()
    );
    let updated = fixture.cli(&["agent", "update", "migscout"]);
    assert!(updated.ok, "{}", updated.all());
    assert!(
        memory.join("MEMORY.md").is_file(),
        "control: the memory the update was to migrate is gone: {}",
        updated.all()
    );
    assert!(
        !updated.all().contains("ships no migration script"),
        "the package's migrate.sh was reported missing: {}",
        updated.all()
    );
    assert_eq!(
        common::reads::absent_or_read(&memory.join("MIGRATED")),
        "migrated",
        "the migration the package shipped did not run on its memory: {}",
        updated.all()
    );

    std::fs::remove_file(memory.join("MIGRATED")).unwrap();
    let third = fixture.cli(&["agent", "install", &package_at(&fixture, "3.0.0", None)]);
    assert!(third.ok, "{}", third.all());
    let again = fixture.cli(&["agent", "update", "migscout"]);
    assert!(
        again.all().contains("ships no migration script"),
        "a package without a script was not warned about: {}",
        again.all()
    );
    assert!(
        !memory.join("MIGRATED").exists(),
        "the script an earlier version shipped ran again for a version that ships none: {}",
        again.all()
    );
}
