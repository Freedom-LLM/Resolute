mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use std::os::unix::fs::PermissionsExt;

fn installed(fixture: &Fixture) {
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
    let done = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(done.ok, "the fixture did not install: {}", done.all());
}

#[test]
fn gate_a_package_whose_files_could_not_all_be_deleted_is_gone_and_finished_by_the_rerun() {
    let fixture = Fixture::new("agent-uninstall-cut-short");
    fixture.write_config("[dashboard]\nenabled = false\n");
    installed(&fixture);
    let package = resolute::storage::Layout::at(fixture.home()).agents().join("scout");
    let sealed = package.join("held");
    std::fs::create_dir_all(&sealed).unwrap();
    std::fs::write(sealed.join("kept.md"), "x").unwrap();
    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::remove_file(sealed.join("kept.md")).is_ok() {
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755)).unwrap();
        enforcement::stood_down(
            "a package file this account may not delete",
            Some("this account deleted a file in a mode-555 directory, so it bypasses file permissions"),
            "a run as an ordinary account",
        );
        return;
    }

    let first = fixture.cli(&["agent", "uninstall", "scout"]);
    let half_left = package.exists();
    let intent = fixture.home().join(".agent-uninstall-scout.json");
    assert!(intent.is_file(), "the cut-short removal has no durable record: {}", first.all());
    assert_eq!(std::fs::metadata(&intent).unwrap().permissions().mode() & 0o777, 0o600);
    let layout = resolute::storage::Layout::at(fixture.home());
    assert!(resolute::agents::index::row_of(&layout, "scout").is_err(), "the cut-short removal supplies an available row");
    let leftovers: Vec<std::path::PathBuf> = std::fs::read_dir(fixture.home())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|name| name == ".agent-removing-scout"))
        .collect();
    for path in &leftovers {
        let _ = std::fs::set_permissions(path.join("held"), std::fs::Permissions::from_mode(0o755));
    }
    let _ = std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755));
    let second = fixture.cli(&["agent", "uninstall", "scout"]);
    let reaped = leftovers.iter().all(|path| !path.exists());
    println!("{}\n{}", first.all(), second.all());

    assert!(!half_left, "an uninstall that stopped part way left half a package under agents/: {}", first.all());
    assert!(
        !leftovers.is_empty() && leftovers.iter().all(|path| first.all().contains(&path.display().to_string())),
        "the operator is not told where what could not be deleted is: {}",
        first.all()
    );
    assert!(second.ok, "the uninstall run again did not finish: {}", second.all());
    assert!(reaped, "the uninstall run again left what the first could not delete: {}", second.all());
    assert!(!intent.exists(), "the finished removal left its intent: {}", second.all());
}

fn worked_in(fixture: &Fixture) -> std::path::PathBuf {
    let folder = fixture.home().join("agent-folders").join("scout");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("findings.md"), "the last holder's working notes\n").unwrap();
    folder
}

#[test]
fn gate_an_uninstall_run_again_after_a_kill_sets_the_agents_folder_aside() {
    let fixture = Fixture::new("agent-uninstall-killed-before-folder");
    fixture.write_config("[dashboard]\nenabled = false\n");
    installed(&fixture);
    let folder = worked_in(&fixture);
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::agents::index::forget(&layout, "scout", resolute::storage::perms::Policy::default()).unwrap();
    std::fs::rename(layout.agents().join("scout"), fixture.home().join(".agent-removing-scout")).unwrap();

    let again = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(again.ok, "the control failed: the uninstall run again did not finish: {}", again.all());
    assert!(!fixture.home().join(".agent-removing-scout").exists(), "the control failed: the package left by the kill is still there: {}", again.all());
    assert!(!folder.exists(), "an uninstall run again after a kill left the folder the old agent worked in for the next agent of that name: {}", again.all());
    assert!(again.all().contains("uninstalled-agent-folders"), "the uninstall run again did not say where the folder went: {}", again.all());
}

#[test]
fn gate_a_conflicting_remnant_refuses_removal_before_the_folder_or_index_changes() {
    let fixture = Fixture::new("agent-uninstall-stops-after-index");
    fixture.write_config("[dashboard]\nenabled = false\n");
    installed(&fixture);
    let folder = worked_in(&fixture);
    let blocking = fixture.home().join(".agent-removing-scout").join("held");
    std::fs::create_dir_all(&blocking).unwrap();
    std::fs::write(blocking.join("kept.md"), "x").unwrap();
    std::fs::set_permissions(&blocking, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::remove_file(blocking.join("kept.md")).is_ok() {
        std::fs::set_permissions(&blocking, std::fs::Permissions::from_mode(0o755)).unwrap();
        enforcement::stood_down(
            "a leftover this account may not delete",
            Some("this account deleted a file in a mode-555 directory, so it bypasses file permissions"),
            "a run as an ordinary account",
        );
        return;
    }

    let layout = resolute::storage::Layout::at(fixture.home());
    let before = std::fs::read(resolute::agents::index::path(&layout)).unwrap();
    let first = fixture.cli(&["agent", "uninstall", "scout"]);
    let folder_left = folder.exists();
    std::fs::set_permissions(&blocking, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!first.ok, "the control failed: the package was removed past a leftover that could not be deleted: {}", first.all());
    assert!(first.all().contains("neither was deleted") && first.all().contains("nothing was removed"), "the conflicting packages were not preserved and explained: {}", first.all());
    assert!(resolute::agents::index::load(&layout).unwrap().records.iter().any(|row| row.agent == "scout"), "the index row was forgotten before the package was removed");
    assert!(resolute::agents::index::row_of(&layout, "scout").is_ok(), "a preflight refusal held the original row out");
    assert_eq!(std::fs::read(resolute::agents::index::path(&layout)).unwrap(), before, "a preflight refusal rewrote the index");
    assert!(!fixture.home().join(".agent-uninstall-scout.json").exists(), "a preflight refusal committed an uninstall");
    assert!(folder_left, "the conflicting remnant moved the working folder before refusal");
    assert_eq!(std::fs::read_to_string(folder.join("findings.md")).unwrap(), "the last holder's working notes\n");
    assert!(layout.agents().join("scout").exists() && blocking.parent().unwrap().exists(), "one of the conflicting packages was deleted");
    std::fs::remove_dir_all(blocking.parent().unwrap()).unwrap();
    let again = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(again.ok, "the recorded removal did not finish after the conflict was repaired: {}", again.all());
    assert!(!layout.agents().join("scout").exists());
    assert!(!resolute::agents::index::load(&layout).unwrap().records.iter().any(|row| row.agent == "scout"));
    assert!(!fixture.home().join(".agent-uninstall-scout.json").exists());
    assert!(!folder.exists(), "the repaired retry left the old working folder in service: {}", again.all());
}

#[test]
fn gate_an_uninstall_of_a_name_no_agent_may_have_moves_nothing_outside_the_agents_folders() {
    let fixture = Fixture::new("agent-uninstall-name-outside");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let leftover = fixture.home().join(".agent-removing-..").join("x");
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("left.md"), "x").unwrap();
    std::fs::create_dir_all(fixture.home().join("agent-folders")).unwrap();
    let outside = fixture.home().join("x");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("kept.md"), "not an agent's folder").unwrap();

    let said = fixture.cli(&["agent", "uninstall", "../x"]);
    let still_there = common::reads::absent_or_read(&outside.join("kept.md"));
    let set_aside = common::reads::absent_or_list(&fixture.home().join("uninstalled-agent-folders"));
    assert!(said.all().contains("cannot be an agent's name") && !said.ok, "an uninstall of `../x`, a name no agent may have, was not refused for its name: {}", said.all());
    assert_eq!(still_there, "not an agent's folder", "an uninstall of `../x` moved or deleted a folder outside agent-folders/: {}", said.all());
    assert!(set_aside.is_empty(), "an uninstall of `../x` set a folder aside: {:?}\n{}", set_aside, said.all());
}

#[test]
fn gate_an_uninstall_of_a_name_that_climbs_out_of_the_agent_folders_deletes_nothing_there() {
    for (name, tag) in [("../../x", "into-the-data-root"), ("../../../x", "beside-the-data-root")] {
        let fixture = Fixture::new(&format!("agent-uninstall-name-climbs-{tag}"));
        fixture.write_config("[dashboard]\nenabled = false\n");
        std::fs::create_dir_all(fixture.home().join(".agent-removing-..")).unwrap();
        std::fs::create_dir_all(fixture.home().join("agent-folders")).unwrap();
        let reached = match name {
            "../../x" => fixture.home().join("x"),
            _ => fixture.root.join("x"),
        };
        std::fs::create_dir_all(&reached).unwrap();
        std::fs::write(reached.join("kept.md"), "not an agent's folder").unwrap();

        let said = fixture.cli(&["agent", "uninstall", name]);
        let still_there = common::reads::absent_or_read(&reached.join("kept.md"));
        assert!(fixture.home().join(".agent-removing-..").is_dir(), "the control failed: the folder the name climbs through is gone: {}", said.all());
        assert_eq!(still_there, "not an agent's folder", "an uninstall of `{name}` deleted {} outside the agent folders: {}", reached.display(), said.all());
        assert!(!said.ok, "an uninstall of `{name}`, a name no agent may have, reported success: {}", said.all());
    }
}
