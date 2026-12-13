mod common;

use common::Fixture;

fn a_fresh_home(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    std::fs::write(fixture.home().join("kept.txt"), "chosen bytes").unwrap();
    fixture
}

fn says_how_to_set_the_folder(out: &str) -> bool {
    out.contains("backup.folder") && out.contains("resolute backup enable") && !out.contains("No such file or directory (os error 2)\n")
}

#[test]
fn a_fresh_homes_backup_now_says_no_folder_is_set_and_how_to_set_one() {
    let fixture = a_fresh_home("backup-now-no-folder");
    let run = fixture.cli(&["backup", "now"]);
    let out = run.all();
    println!("{out}");
    assert!(!run.ok, "a backup with no folder set reported success:\n{out}");
    assert!(says_how_to_set_the_folder(&out), "a fresh home's `backup now` does not say that no folder is set and how to set one:\n{out}");
}

#[test]
fn a_fresh_homes_backup_list_and_restore_say_no_folder_is_set() {
    let fixture = a_fresh_home("backup-list-no-folder");
    let listed = fixture.cli(&["backup", "list"]);
    let restored = fixture.cli_stdin(&["backup", "restore", "00000000001800000000-0a1b2c3d4e5f6071"], "correct horse battery\n");
    println!("{}\n{}", listed.all(), restored.all());
    assert!(!listed.ok && says_how_to_set_the_folder(&listed.all()), "a fresh home's `backup list` does not say that no folder is set:\n{}", listed.all());
    assert!(!restored.ok && restored.all().contains("--folder"), "a fresh home's `backup restore` without --folder does not say to name one:\n{}", restored.all());
}

#[test]
fn a_backup_folder_that_does_not_exist_is_named() {
    let fixture = a_fresh_home("backup-now-missing-folder");
    let missing = fixture.root.join("drive-not-mounted");
    let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    fixture.write_config(&format!("{config}\n[backup]\nfolder = \"{}\"\n", missing.display()));
    let run = fixture.cli(&["backup", "now"]);
    let out = run.all();
    println!("{out}");
    assert!(!run.ok, "{out}");
    assert!(out.contains(&missing.display().to_string()), "the backup folder that does not exist is not named:\n{out}");
}

#[test]
fn a_backup_folder_that_cannot_be_reached_is_not_called_missing() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = a_fresh_home("backup-list-folder-unreachable");
    let shut = fixture.root.join("shut");
    let folder = shut.join("copies");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
    let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    fixture.write_config(&format!("{config}\n[backup]\nfolder = \"{}\"\n", folder.display()));
    let listed = fixture.cli(&["backup", "list"]);
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
    let out = listed.all();
    println!("{out}");
    assert!(!listed.ok, "{out}");
    assert!(out.contains(&folder.display().to_string()) && out.contains("cannot be read") && !out.contains("does not exist"), "a backup folder this account cannot reach was called missing:\n{out}");
}
