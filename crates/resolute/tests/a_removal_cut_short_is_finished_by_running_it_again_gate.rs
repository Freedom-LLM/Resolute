mod common;

use common::Fixture;

#[test]
fn gate_a_plugin_whose_directory_is_gone_has_what_it_left_cleared_by_remove() {
    let fixture = Fixture::new("plugin-remove-cut-short");
    fixture.write_config(
        "[dashboard]\nenabled = false\n\n[plugins.confinement]\nacme = \"unconfined\"\n\n\
         [[grants]]\ntool = \"mcp__acme__run\"\nscope = \"write:./**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
    );
    std::fs::create_dir_all(fixture.home().join("plugins")).unwrap();

    let removed = fixture.cli(&["plugins", "remove", "acme"]);
    let said = removed.all();
    println!("{said}");
    let config = common::reads::must_read(&fixture.home().join("config.toml"));

    assert!(
        !config.contains("mcp__acme__run"),
        "a standing permission for the removed plugin's tools is still set, and the next plugin \
         of that name inherits it: {said}\n{config}"
    );
    assert!(
        !config.contains("acme = \"unconfined\""),
        "the removed plugin's confinement choice is still set: {said}\n{config}"
    );
    assert!(config.contains("tool = \"Bash\""), "a grant for something else was dropped: {config}");
    assert!(removed.ok, "{said}");
}

#[test]
fn control_a_plugin_that_was_never_installed_is_still_not_found() {
    let fixture = Fixture::new("plugin-remove-never");
    fixture.write_config("[dashboard]\nenabled = false\n");
    std::fs::create_dir_all(fixture.home().join("plugins")).unwrap();

    let removed = fixture.cli(&["plugins", "remove", "acme"]);
    println!("{}", removed.all());
    assert!(!removed.ok, "{}", removed.all());
    assert!(removed.all().contains("No plugin named `acme`"), "{}", removed.all());
}
