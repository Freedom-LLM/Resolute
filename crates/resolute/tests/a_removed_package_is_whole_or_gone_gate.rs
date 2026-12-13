mod common;

use common::Fixture;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn with_an_undeletable_corner(package: &Path) -> Vec<PathBuf> {
    let corner = package.join("kept");
    std::fs::create_dir_all(corner.join("inner")).unwrap();
    std::fs::write(corner.join("inner").join("data.txt"), "held").unwrap();
    let before = files_under(package);
    std::fs::set_permissions(&corner, std::fs::Permissions::from_mode(0o555)).unwrap();
    before
}

fn open_every_corner(root: &Path) {
    for entry in common::reads::absent_or_list(root) {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            open_every_corner(&path);
        }
    }
}

fn whole_or_gone(fixture: &Fixture, package: &Path, before: &[PathBuf], said: &str) {
    let now = files_under(package);
    let whole = package.is_dir() && now == before;
    let gone = !package.exists();
    open_every_corner(&fixture.root);
    assert!(whole || gone, "a removal cut short left part of the package in place, where it is still found:\nbefore {before:?}\nnow {now:?}\n{said}");
    if gone {
        assert!(said.contains("delete that folder by hand"), "the removal left files it could not delete and did not say where: {said}");
    }
}

fn a_local_skill(fixture: &Fixture, name: &str) -> PathBuf {
    let dir = fixture.home().join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), format!("[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A local skill\"\n")).unwrap();
    std::fs::write(dir.join("SKILL.md"), "Steps.\n").unwrap();
    dir
}

#[test]
fn a_contribution_removal_cut_short_leaves_the_whole_package_or_none() {
    let fixture = Fixture::new("removal-contribution");
    let package = a_local_skill(&fixture, "fieldnotes");
    let before = with_an_undeletable_corner(&package);
    let run = fixture.cli(&["remove", "fieldnotes"]);
    assert!(!run.ok, "the control failed: the package was deleted although part of it could not be: {}", run.all());
    whole_or_gone(&fixture, &package, &before, &run.all());
}

#[test]
fn a_skill_removal_cut_short_leaves_the_whole_package_or_none() {
    let fixture = Fixture::new("removal-skill");
    let package = a_local_skill(&fixture, "fieldnotes");
    let before = with_an_undeletable_corner(&package);
    let run = fixture.cli(&["skills", "remove", "fieldnotes"]);
    assert!(!run.ok, "the control failed: the package was deleted although part of it could not be: {}", run.all());
    whole_or_gone(&fixture, &package, &before, &run.all());
}

#[test]
fn a_team_removal_cut_short_leaves_the_whole_team_or_none() {
    let fixture = Fixture::new("removal-team");
    let package = fixture.home().join("teams").join("crew");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("team.toml"), "[team]\nname = \"crew\"\nsummary = \"A crew\"\n\n[[member]]\nagent = \"scout\"\nrole = \"researcher\"\n").unwrap();
    let before = with_an_undeletable_corner(&package);
    let run = fixture.cli(&["team", "uninstall", "crew"]);
    assert!(!run.ok, "the control failed: the team was deleted although part of it could not be: {}", run.all());
    whole_or_gone(&fixture, &package, &before, &run.all());
}

#[test]
fn a_model_removal_cut_short_leaves_the_whole_model_or_none() {
    let fixture = Fixture::new("removal-model");
    fixture.write_config("[providers.custom]\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"fixture-key\"\n");
    let added = fixture.cli(&["models", "add", "--backend", "custom", "--id", "sample/kept"]);
    assert!(added.ok, "the control failed: the model was not added: {}", added.all());
    let package = fixture.home().join("models").join("sample").join("kept");
    assert!(package.join("manifest.toml").is_file(), "the control failed: the model is not where this row looks: {}", added.all());
    let before = with_an_undeletable_corner(&package);
    let run = fixture.cli(&["models", "remove", "sample/kept"]);
    assert!(!run.ok, "the control failed: the model was deleted although part of it could not be: {}", run.all());
    whole_or_gone(&fixture, &package, &before, &run.all());
}

fn an_installed_plugin(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    let dir = fixture.project().join("echopkg");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), "[plugin]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"python3 server.py\"\n\n[permissions]\nfilesystem = \"none\"\n").unwrap();
    std::fs::write(dir.join("server.py"), "print('serving')\n").unwrap();
    let run = fixture.cli_stdin(&["plugins", "install", "--unconfined", dir.to_str().unwrap()], &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE));
    assert!(run.all().contains("Installed plugin `echoplug`"), "the control failed: the plugin was not installed: {}", run.all());
    fixture
}

#[test]
fn a_plugin_removal_cut_short_leaves_the_whole_plugin_or_none() {
    let fixture = an_installed_plugin("removal-plugin");
    let package = fixture.home().join("plugins").join("echoplug");
    let before = with_an_undeletable_corner(&package);
    let run = fixture.cli(&["plugins", "remove", "echoplug"]);
    assert!(!run.ok, "the control failed: the plugin was deleted although part of it could not be: {}", run.all());
    whole_or_gone(&fixture, &package, &before, &run.all());
}

#[test]
fn a_plugin_is_not_removed_while_its_install_ledger_is_held() {
    let fixture = an_installed_plugin("removal-plugin-held");
    let package = fixture.home().join("plugins").join("echoplug");
    let before = files_under(&package);
    let held = resolute::storage::lock::exclusive(&resolute::plugin::lock::path_under(&fixture.home()));
    assert!(held.was_taken(), "the control failed: the ledger lock was not taken");
    let run = fixture.cli(&["plugins", "remove", "echoplug"]);
    drop(held);
    assert!(!run.ok, "a removal ran while an install held the plugin ledger: {}", run.all());
    assert!(run.all().contains("being installed or removed in another process"), "the refusal does not say why: {}", run.all());
    assert_eq!(files_under(&package), before, "the plugin was changed while an install held its ledger");
    let removed = fixture.cli(&["plugins", "remove", "echoplug"]);
    assert!(removed.ok && !package.exists(), "the control failed: the plugin was not removed once the ledger was free: {}", removed.all());
    assert!(removed.stdout.contains("A session already running keeps this plugin's server until that session ends"), "the removal does not say what a running session keeps: {}", removed.all());
}

#[test]
fn a_package_is_not_removed_while_its_update_guard_is_held() {
    let fixture = Fixture::new("removal-guard-held");
    let package = a_local_skill(&fixture, "fieldnotes");
    let before = files_under(&package);
    let held = resolute::storage::lock::exclusive(&package.join(".update"));
    assert!(held.was_taken(), "the control failed: the update guard was not taken");
    let refused = fixture.cli(&["remove", "fieldnotes"]);
    let refused_skill = fixture.cli(&["skills", "remove", "fieldnotes"]);
    drop(held);
    for run in [&refused, &refused_skill] {
        assert!(!run.ok, "a removal ran while an install or update held the package: {}", run.all());
        assert!(run.all().contains("being installed or removed in another process"), "the refusal does not say why: {}", run.all());
    }
    let guard_file = resolute::storage::lock::lock_name_of(".update");
    let now: Vec<PathBuf> = files_under(&package).into_iter().filter(|path| path.file_name().is_none_or(|name| name.to_string_lossy() != guard_file)).collect();
    assert_eq!(now, before, "the package was changed while its guard was held");
    let removed = fixture.cli(&["remove", "fieldnotes"]);
    assert!(removed.ok && !package.exists(), "the control failed: the package was not removed once the guard was free: {}", removed.all());
}

fn a_process_that_has_ended() -> u32 {
    let mut ended = std::process::Command::new("true").spawn().unwrap();
    let pid = ended.id();
    ended.wait().unwrap();
    pid
}

#[test]
fn what_a_crashed_removal_set_aside_is_finished_by_the_next_removal() {
    let fixture = Fixture::new("removal-orphan");
    let orphan = fixture.home().join(format!(".skill-removing-{}-0", a_process_that_has_ended()));
    std::fs::create_dir_all(orphan.join("inner")).unwrap();
    std::fs::write(orphan.join("inner").join("data.txt"), "left by a crash").unwrap();
    let running = fixture.home().join(".skill-removing-1-0");
    std::fs::create_dir_all(&running).unwrap();
    let package = a_local_skill(&fixture, "fieldnotes");
    let run = fixture.cli(&["remove", "fieldnotes"]);
    assert!(run.ok && !package.exists(), "the control failed: the package was not removed: {}", run.all());
    assert!(!orphan.exists(), "what a crashed removal set aside is still in the data root after the next removal");
    assert!(running.exists(), "a set-aside folder whose process is still running was taken from under it");
}
