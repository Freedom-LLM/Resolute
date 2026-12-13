mod common;

use common::Fixture;

fn backup_page_case(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let child = common::processes::Owned::adopt(std::process::Command::new("timeout").args(["--kill-after=2", "120", "node", "dashboard/tests/backup-history.cjs", name]).current_dir(root).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap());
    let output = child.output().unwrap();
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("PASS"), "the page case measured nothing: {said}");
    println!("{said}");
}

#[test]
fn the_backup_page_shows_the_copy_time_the_daemon_recorded() { backup_page_case("recorded"); }

#[test]
fn a_failed_backup_attempt_does_not_replace_the_pages_last_copy() { backup_page_case("older"); }

#[test]
fn a_failed_attempt_is_not_shown_as_a_successful_copy_time() { backup_page_case("none"); }

#[test]
fn a_missing_plugin_manifest_names_the_source_instead_of_a_deleted_snapshot() {
    let fixture = Fixture::new("plugin-source-name");
    let source = fixture.project().join("chosen-package");
    std::fs::create_dir_all(&source).unwrap();
    let said = fixture.cli(&["plugins", "install", source.to_str().unwrap(), "--confined"]);
    assert!(!said.ok, "a source without a manifest installed");
    assert!(said.all().contains(&source.display().to_string()), "the manifest refusal names a discarded snapshot instead of the source: {}", said.all());
    assert!(!said.all().contains(".plugin-staging-"), "the refusal sends the operator to a deleted private copy: {}", said.all());
}

#[test]
fn an_invalid_plugin_manifest_names_the_package_the_operator_chose() {
    let fixture = Fixture::new("plugin-manifest-name");
    let source = fixture.project().join("chosen-package");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join(resolute::contribution::FILE), "[plugin\n").unwrap();
    let said = fixture.cli(&["plugins", "install", source.to_str().unwrap(), "--confined"]);
    assert!(!said.ok, "an invalid manifest installed");
    assert!(said.all().contains("Plugin `chosen-package` manifest"), "the manifest refusal calls the source by its snapshot directory: {}", said.all());
}

#[test]
fn a_stale_unread_hook_switch_names_a_repair_that_actually_removes_it() {
    let fixture = Fixture::new("hook-switch-repair");
    let hook = resolute::hooks::HOOKS.iter().find(|hook| !resolute::hooks::switch_is_read(hook)).unwrap();
    fixture.write_config(&format!("[hooks.builtin]\n{} = {}\n", hook.key, !hook.ships_enabled()));
    let key = format!("hooks.builtin.{}", hook.key);
    let repair = format!("resolute config unset {key}");
    let shown = fixture.cli(&["hooks", "show", hook.key]);
    assert!(shown.all().contains(&repair), "the stale switch has no usable repair: {}", shown.all());
    let before = std::fs::read(fixture.home().join("config.toml")).unwrap();
    for direction in ["on", "off"] {
        let refused = fixture.cli(&["hooks", direction, hook.key]);
        assert!(!refused.ok && refused.all().contains(&repair), "the refusal has no repair: {}", refused.all());
        assert_eq!(std::fs::read(fixture.home().join("config.toml")).unwrap(), before);
    }
    let removed = fixture.cli(&["config", "unset", &key]);
    assert!(removed.ok, "the named repair refused: {}", removed.all());
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    assert!(resolute::hooks::unread_switch(Some(&config), hook).is_none(), "the named repair left the stale switch set");
}
