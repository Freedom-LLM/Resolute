mod common;

use common::Fixture;

#[test]
fn gate_each_control_a_plugin_or_hook_command_changes_is_written_to_the_daemon_log() {
    let fixture = Fixture::new("control-at-terminal-logged");
    fixture.write_config(
        "[dashboard]\nenabled = false\n\n[[grants]]\ntool = \"mcp__ledgerplug__run\"\nscope = \"write:./**\"\n",
    );
    let package = fixture.project().join("ledgerpkg");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[plugin]\nname = \"ledgerplug\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"true\"\n\n[permissions]\nfilesystem = \"none\"\n",
    )
    .unwrap();
    let log = fixture.home().join("daemon.log");

    let installed = fixture.cli(&["plugins", "install", "--unconfined", package.to_str().unwrap()]);
    let after_install = common::reads::absent_or_read(&log);
    let disabled = fixture.cli(&["plugins", "disable", "ledgerplug"]);
    let after_disable = common::reads::absent_or_read(&log);
    let switched = fixture.cli(&["hooks", "off", "skill_loaded"]);
    let after_switch = common::reads::absent_or_read(&log);
    let removed = fixture.cli(&["plugins", "remove", "ledgerplug"]);
    let after_remove = common::reads::absent_or_read(&log);
    let said = format!("{}\n{}\n{}\n{}", installed.all(), disabled.all(), switched.all(), removed.all());
    println!("{said}\n{after_remove}");

    assert!(installed.ok && disabled.ok && switched.ok && removed.ok, "{said}");
    assert!(
        after_install.contains("`plugins.confinement.ledgerplug`") && after_install.contains("unconfined"),
        "installing a plugin to run unconfined left no line in the daemon log: {said}\n{after_install}"
    );
    assert!(
        after_disable.contains("`plugins.enabled.ledgerplug`"),
        "disabling a plugin left no line in the daemon log: {said}\n{after_disable}"
    );
    assert!(
        after_switch.contains("`hooks.builtin.skill_loaded`"),
        "switching a hook left no line in the daemon log: {said}\n{after_switch}"
    );
    let by_remove = &after_remove[after_switch.len()..];
    assert!(
        by_remove.contains("`plugins.confinement.ledgerplug`")
            && by_remove.contains("`grants`")
            && by_remove.contains("`plugins.enabled.ledgerplug`"),
        "removing a plugin cleared its confinement, its standing permission and its switch without a line in the daemon log: {said}\n{by_remove}"
    );
}

#[test]
fn control_a_hook_already_in_the_state_asked_for_writes_nothing() {
    let fixture = Fixture::new("control-at-terminal-unchanged");
    fixture.write_config("[dashboard]\nenabled = false\n\n[hooks.builtin]\nskill_loaded = false\n");
    let switched = fixture.cli(&["hooks", "off", "skill_loaded"]);
    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    println!("{}\n{log}", switched.all());
    assert!(switched.ok, "{}", switched.all());
    assert!(!log.contains("hooks.builtin.skill_loaded"), "a switch that changed nothing was logged as a change: {log}");
}
