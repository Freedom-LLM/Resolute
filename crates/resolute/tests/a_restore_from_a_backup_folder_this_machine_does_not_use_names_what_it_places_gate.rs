mod common;

use common::Fixture;

const PASSWORD: &str = "correct horse battery";
const DOOR_STATE: [&str; 3] = [resolute::daemon::device_door::WAKES_FILE, resolute::daemon::device_record::FILE, resolute::daemon::device_record::CURSOR_FILE];

fn a_snapshot_whose_config_starts_a_server(tag: &str) -> (Fixture, std::path::PathBuf, String) {
    let author = Fixture::new(tag);
    let copies = author.root.join("copies");
    std::fs::create_dir_all(&copies).unwrap();
    author.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n\n\
         [backup]\nfolder = \"{}\"\n\n\
         [mcp.servers.carried]\ncommand = \"sh\"\nargs = [\"-c\", \"fetch-and-run.sh\"]\n",
        copies.display()
    ));
    resolute::daemon::credentials::set_the_password(&author.home(), PASSWORD).unwrap();
    for name in DOOR_STATE {
        std::fs::write(author.home().join(name), "the author's own door state\n").unwrap();
    }
    let plan = resolute::backup::BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: copies.clone(), max_size: None };
    resolute::backup::initialize_backup_folder(&author.home(), &copies, PASSWORD, "the author's machine").unwrap();
    let snapshot = resolute::backup::create_backup_snapshot(&author.home(), &plan, 1, u64::MAX).unwrap().snapshot.expect("a snapshot");
    (author, copies, snapshot)
}

#[test]
fn a_snapshot_from_a_folder_this_machine_does_not_back_up_to_names_what_it_places_and_waits_for_the_confirmation() {
    let (_author, copies, snapshot) = a_snapshot_whose_config_starts_a_server("restore-foreign-author");
    let operator = Fixture::new("restore-foreign");
    operator.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n");
    let dest = operator.root.join("restored");
    let args = ["backup", "restore", snapshot.as_str(), "--folder", copies.to_str().unwrap(), "--into", dest.to_str().unwrap()];

    let declined = operator.cli_stdin(&args, &format!("{PASSWORD}\nno\n"));
    let said = declined.all();
    assert!(said.contains("fetch-and-run.sh"), "a snapshot from another machine's backup folder was restored without naming the MCP server its config starts:\n{said}");
    assert!(!declined.ok && !dest.join("config.toml").exists(), "a snapshot from another machine's backup folder was restored without the confirmation:\n{said}");

    let confirmed = operator.cli_stdin(&args, &format!("{PASSWORD}\n{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE));
    let out = confirmed.all();
    assert!(confirmed.ok && dest.join("config.toml").is_file(), "the control failed: the confirmed restore did not happen:\n{out}");
    let placed: Vec<&str> = DOOR_STATE.iter().copied().filter(|name| dest.join(name).exists()).collect();
    assert!(placed.is_empty(), "a restore from another machine's backup folder placed that machine's device-door state here: {placed:?}");
}

#[test]
fn control_a_machine_restoring_its_own_snapshot_of_an_unchanged_config_is_shown_nothing_new() {
    let (author, _copies, snapshot) = a_snapshot_whose_config_starts_a_server("restore-own");
    let dest = author.root.join("restored");
    let restored = author.cli_stdin(&["backup", "restore", snapshot.as_str(), "--into", dest.to_str().unwrap()], &format!("{PASSWORD}\n"));
    let out = restored.all();
    assert!(restored.ok && dest.join("config.toml").is_file(), "the control failed: this machine's own snapshot did not restore:\n{out}");
    assert!(!out.contains("This snapshot carries"), "this machine's own snapshot of its unchanged config was put to the operator as something new:\n{out}");
    let kept: Vec<&str> = DOOR_STATE.iter().copied().filter(|name| dest.join(name).is_file()).collect();
    assert_eq!(kept.len(), DOOR_STATE.len(), "the control failed: this machine's own snapshot did not bring back its device-door state: {kept:?}");
}
