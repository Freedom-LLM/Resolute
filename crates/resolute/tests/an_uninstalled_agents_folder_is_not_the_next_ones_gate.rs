mod common;

use common::Fixture;

const AGENT: &str = "scout";

fn install(fixture: &Fixture) -> common::Run {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"Scout validates every source.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    fixture.cli(&["agent", "install", dir.to_str().unwrap()])
}

#[test]
fn gate_a_reinstalled_agent_does_not_inherit_the_folder_the_uninstalled_one_worked_in() {
    let fixture = Fixture::new("uninstall-folder");
    assert!(install(&fixture).ok, "the control failed: the install");
    let folder = fixture.home().join("agent-folders").join(AGENT);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("findings.md"), "the last holder's working notes\n").unwrap();
    let memory = resolute::agents::Partitions::agent_dir(&resolute::storage::Layout::at(fixture.home()), AGENT);
    std::fs::create_dir_all(&memory).unwrap();
    std::fs::write(memory.join("MEMORY.md"), "- kept\n").unwrap();

    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "{}", removed.all());
    assert!(install(&fixture).ok, "the control failed: the reinstall");

    assert!(!folder.join("findings.md").exists(), "the reinstalled agent reads the folder the old one worked in");
    assert!(memory.join("MEMORY.md").exists(), "the control failed: the uninstall no longer keeps the memory the manual says a reinstall finds again");
    let kept = common::reads::absent_or_list(&fixture.home().join("uninstalled-agent-folders"));
    assert!(!kept.is_empty(), "the old folder was deleted rather than set aside, and the uninstall said nothing of where it went: {}", removed.all());
    assert!(removed.all().contains("uninstalled-agent-folders"), "the uninstall did not say where the folder went: {}", removed.all());
}

fn work_in_folder(fixture: &Fixture, note: &str) -> std::path::PathBuf {
    let folder = fixture.home().join("agent-folders").join(AGENT);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("findings.md"), note).unwrap();
    folder
}

fn set_aside(fixture: &Fixture) -> Vec<String> {
    let mut kept: Vec<String> = common::reads::absent_or_list(&fixture.home().join("uninstalled-agent-folders"))
        .iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    kept.sort();
    kept
}

#[test]
fn gate_remove_folder_deletes_the_agents_folder_and_sets_nothing_aside() {
    let fixture = Fixture::new("uninstall-remove-folder");
    assert!(install(&fixture).ok, "the control failed: the install");
    let folder = work_in_folder(&fixture, "notes\n");
    let removed = fixture.cli(&["agent", "uninstall", AGENT, "--remove-folder"]);
    assert!(removed.ok, "{}", removed.all());
    assert!(!folder.exists(), "the folder survived --remove-folder");
    assert!(set_aside(&fixture).is_empty(), "--remove-folder still set a folder aside: {:?}", set_aside(&fixture));
    assert!(removed.all().contains("deleted"), "the uninstall did not say the folder was deleted: {}", removed.all());
}

#[test]
fn gate_a_new_set_aside_keeps_the_older_ones_of_the_same_name_and_names_them() {
    let fixture = Fixture::new("uninstall-prune");
    assert!(install(&fixture).ok, "the control failed: the install");
    let aside = fixture.home().join("uninstalled-agent-folders");
    for older in ["scout-1000", "scout-2000", "scout-3-1000", "other-1000", "scout-notes"] {
        std::fs::create_dir_all(aside.join(older)).unwrap();
        std::fs::write(aside.join(older).join("old.md"), "older\n").unwrap();
    }
    work_in_folder(&fixture, "the newest notes\n");
    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "{}", removed.all());
    let kept = set_aside(&fixture);
    assert_eq!(kept.len(), 6, "expected the new folder plus every folder that was there: an uninstall deleted work without asking: {kept:?}");
    for earlier in ["scout-1000", "scout-2000", "scout-3-1000", "other-1000", "scout-notes"] {
        assert!(kept.iter().any(|entry| entry == earlier), "{earlier} was removed by an uninstall that was asked to set a folder aside, not to delete: {kept:?}");
    }
    let newest = kept.iter().find(|entry| entry.starts_with("scout-") && !["scout-1000", "scout-2000", "scout-3-1000", "scout-notes"].contains(&entry.as_str())).expect("the new set-aside folder");
    assert_eq!(std::fs::read_to_string(aside.join(newest).join("findings.md")).unwrap(), "the newest notes\n");
    let said = removed.all();
    assert!(said.contains("scout-1000") && said.contains("scout-2000") && said.contains("kept too"), "the uninstall did not name the older folders it kept: {said}");
}

#[test]
fn gate_an_uninstall_flag_that_is_not_known_uninstalls_nothing() {
    let fixture = Fixture::new("uninstall-unknown-flag");
    assert!(install(&fixture).ok, "the control failed: the install");
    let refused = fixture.cli(&["agent", "uninstall", AGENT, "--remove-folders"]);
    assert!(!refused.ok, "an unknown flag was accepted: {}", refused.all());
    assert!(fixture.cli(&["agent", "list"]).all().contains(AGENT), "the refused uninstall removed the agent");
}
