mod common;

use common::Fixture;
use std::os::unix::fs::PermissionsExt;

fn a_package(fixture: &Fixture, version: &str) -> std::path::PathBuf {
    let package = fixture.root.join(format!("orderplug-{version}"));
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        format!("[plugin]\nname = \"orderplug\"\nversion = \"{version}\"\n\n[command]\nexec = \"true\"\ntimeout_sec = 2\n\n[permissions]\nfilesystem = \"none\"\n"),
    )
    .unwrap();
    std::fs::write(package.join("which.txt"), version).unwrap();
    package
}

#[test]
fn a_reinstall_whose_confinement_cannot_be_recorded_leaves_the_old_code_in_place() {
    let fixture = Fixture::new("reinstall-confinement-order");
    fixture.write_config("");
    let first = a_package(&fixture, "1.0.0");
    let confirmed = format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE);
    let installed = fixture.cli_stdin(&["plugins", "install", "--unconfined", first.to_str().unwrap()], &confirmed);
    assert!(installed.all().contains("Installed plugin `orderplug`"), "the control failed: the first version did not install:\n{}", installed.all());
    let live = fixture.home().join("plugins").join("orderplug").join("which.txt");
    assert_eq!(std::fs::read_to_string(&live).unwrap(), "1.0.0", "the control failed");
    fixture.write_config("[plugins.confinement]\norderplug = \"confined\"\n");
    let second = a_package(&fixture, "2.0.0");
    let kept = std::fs::metadata(fixture.home()).unwrap().permissions().mode();
    std::fs::set_permissions(fixture.home(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let again = fixture.cli_stdin(&["plugins", "install", "--unconfined", second.to_str().unwrap()], &confirmed);
    std::fs::set_permissions(fixture.home(), std::fs::Permissions::from_mode(kept)).unwrap();
    let now = common::reads::absent_or_read(&live);
    assert_eq!(now, "1.0.0", "a reinstall whose confinement choice could not be recorded put the new code live under a setting it was not given:\n{}", again.all());
    assert_ne!(again.code(), 0, "{}", again.all());
}

#[test]
fn a_topic_whose_file_is_gone_but_whose_index_entry_stayed_is_named_as_such() {
    let fixture = Fixture::new("forget-cut-short");
    fixture.write_config("");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = fixture.project().display().to_string();
    let ask = |args: serde_json::Value| resolute::memory::tool::run(&layout, &project, "a-session", None, args.as_object().unwrap());
    ask(serde_json::json!({"action": "write", "topic": "notes", "description": "kept notes", "content": "the notes"})).expect("the control failed: the topic was not written");
    let file = resolute::memory::project_dir(&layout, &project).join(resolute::memory::topic_file_name("notes"));
    assert!(file.is_file(), "the control failed: no topic file at {}", file.display());
    std::fs::remove_file(&file).unwrap();
    let said = match ask(serde_json::json!({"action": "read", "topic": "notes"})) {
        Ok(read) => panic!("a topic whose file is gone was read: {read:?}"),
        Err(said) => said,
    };
    assert!(said.contains("index"), "a topic the index still lists, whose file is gone, was reported as no topic at all, which hides that a forget was cut short: {said}");
}

#[test]
fn an_approval_that_cannot_be_put_on_the_device_record_does_not_pair_the_device() {
    let fixture = Fixture::new("approve-record-order");
    fixture.write_config("");
    let home = fixture.home();
    resolute::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
    let (_, code) = resolute::daemon::devices::ask_to_pair(&home, "Tablet", "100.64.0.7").expect("the control failed: no pairing code");
    let record = resolute::daemon::device_record::record_path(&home);
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::fs::write(&record, "").unwrap();
    std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o444)).unwrap();
    let approved = fixture.cli(&["devices", "approve", &code]);
    std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).unwrap();
    let book = resolute::daemon::devices::read_the_book(&home).expect("the book reads");
    assert!(book.paired.is_empty(), "a device was paired while its approval could not be put on the device record, so the record undercounts who can reach this machine:\n{}", approved.all());
    assert_ne!(approved.code(), 0, "{}", approved.all());
}

#[test]
fn a_reinstall_whose_copy_fails_leaves_the_old_code_under_the_stricter_setting() {
    let fixture = Fixture::new("reinstall-copy-fails");
    fixture.write_config("");
    let first = a_package(&fixture, "1.0.0");
    let confirmed = format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE);
    let installed = fixture.cli_stdin(&["plugins", "install", "--unconfined", first.to_str().unwrap()], &confirmed);
    assert!(installed.all().contains("Installed plugin `orderplug`"), "the control failed: the first version did not install:\n{}", installed.all());
    fixture.write_config("[plugins.confinement]\norderplug = \"confined\"\n");
    let second = a_package(&fixture, "2.0.0");
    let plugins = fixture.home().join("plugins");
    let installed_folder = plugins.join("orderplug");
    let kept = std::fs::metadata(&plugins).unwrap().permissions().mode();
    let kept_inside = std::fs::metadata(&installed_folder).unwrap().permissions().mode();
    std::fs::set_permissions(&installed_folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    std::fs::set_permissions(&plugins, std::fs::Permissions::from_mode(0o555)).unwrap();
    let again = fixture.cli_stdin(&["plugins", "install", "--unconfined", second.to_str().unwrap()], &confirmed);
    std::fs::set_permissions(&plugins, std::fs::Permissions::from_mode(kept)).unwrap();
    std::fs::set_permissions(&installed_folder, std::fs::Permissions::from_mode(kept_inside)).unwrap();
    assert_eq!(common::reads::absent_or_read(&installed_folder.join("which.txt")), "1.0.0", "the control failed: the copy did not fail, so nothing below is about a failed copy:\n{}", again.all());
    let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    assert!(config.contains("orderplug = \"confined\""), "a reinstall whose copy failed loosened the old code's confinement to the new, looser choice:\n{config}\n{}", again.all());
    assert!(again.all().contains("`orderplug` is left confined until it is installed again."), "a reinstall whose copy failed did not say the old plugin is now left confined:\n{}", again.all());
}

#[test]
fn an_approval_that_does_not_complete_is_not_recorded_as_done() {
    let fixture = Fixture::new("approve-not-done");
    fixture.write_config("");
    let home = fixture.home();
    resolute::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
    let (_, code) = resolute::daemon::devices::ask_to_pair(&home, "Tablet", "100.64.0.7").expect("the control failed: no pairing code");
    let record = resolute::daemon::device_record::record_path(&home);
    std::fs::write(&record, "").unwrap();
    let book_lock = resolute::storage::lock::lock_file_of(&resolute::daemon::devices::book_path(&home)).unwrap();
    let _ = std::fs::remove_file(&book_lock);
    std::fs::create_dir_all(&book_lock).unwrap();
    let approved = fixture.cli(&["devices", "approve", &code]);
    std::fs::remove_dir(&book_lock).unwrap();
    let book = resolute::daemon::devices::read_the_book(&home).expect("the book reads");
    assert!(book.paired.is_empty(), "the control failed: the pairing was saved, so nothing below is about one that did not complete:\n{}", approved.all());
    let written = std::fs::read_to_string(&record).unwrap();
    assert!(written.lines().any(|line| line.contains("devices approve")), "the control failed: the attempt is not on the device record at all:\n{written}");
    assert!(!written.lines().any(|line| line.contains("devices approve") && line.contains("\"done\"")), "a pairing that did not complete is on the device record as done:\n{written}\n{}", approved.all());
}
