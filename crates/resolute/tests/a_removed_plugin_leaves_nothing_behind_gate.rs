mod common;

#[path = "common/reads.rs"]
mod reads;

use common::Fixture;

fn a_package(fixture: &Fixture) -> std::path::PathBuf {
    let dir = fixture.project().join("echopkg");
    std::fs::create_dir_all(&dir).expect("a package directory");
    std::fs::write(
        dir.join("resolute.toml"),
        b"[plugin]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\n\
          [command]\nexec = \"python3 server.py\"\n\n\
          [permissions]\nfilesystem = \"none\"\n",
    )
    .expect("a manifest");
    std::fs::write(dir.join("server.py"), b"print('original')\n").expect("the entry point");
    dir
}

fn config_of(fixture: &Fixture) -> String {
    reads::must_read(&fixture.home().join("config.toml"))
}

fn installed_and_granted(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    let package = a_package(&fixture);
    let run = fixture.cli_stdin(
        &[
            "plugins",
            "install",
            "--unconfined",
            package.to_str().expect("a package path"),
        ],
        &format!("{}\n", resolute::sandbox::catastrophic::CONFIRM_PHRASE),
    );
    assert!(
        run.all().contains("Installed plugin `echoplug`"),
        "the plugin was not installed:\n{}",
        run.all()
    );
    let mut config = config_of(&fixture);
    config.push_str(
        "\n[[grants]]\ntool = \"mcp__echoplug__echo\"\nscope = \"*\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"*\"\n",
    );
    std::fs::write(fixture.home().join("config.toml"), config).expect("a configuration");
    fixture
}

#[test]
fn what_a_plugin_was_allowed_does_not_outlive_it() {
    let fixture = installed_and_granted("removed");
    assert!(
        config_of(&fixture).contains("echoplug = \"unconfined\""),
        "the install recorded no confinement, so the removal below proves nothing:\n{}",
        config_of(&fixture)
    );

    let run = fixture.cli(&["plugins", "remove", "echoplug"]);
    assert!(
        run.all().contains("Removed plugin `echoplug`"),
        "the plugin was not removed:\n{}",
        run.all()
    );

    let left = config_of(&fixture);
    assert!(
        !left.contains("echoplug"),
        "something a plugin was allowed outlives it, so installing anything under \
         that name again holds it:\n{left}"
    );
    assert!(
        left.contains("tool = \"Bash\""),
        "a standing permission belonging to nothing the plugin owned was taken away \
         with it:\n{left}"
    );
    assert!(
        !left.contains("[plugins.confinement]"),
        "the table that held the plugin's confinement stays behind empty:\n{left}"
    );
}

#[test]
fn a_removal_that_could_not_clear_what_the_plugin_left_is_not_said_to_be_done() {
    let control = installed_and_granted("removal-whole");
    let whole = control.cli(&["plugins", "remove", "echoplug"]);
    assert_eq!(whole.code(), 0, "the control failed: a clean removal did not succeed:\n{}", whole.all());
    assert!(whole.stdout.contains("Removed plugin `echoplug`."), "the control failed: a clean removal is not said:\n{}", whole.all());

    let fixture = installed_and_granted("removal-short");
    let record = fixture.home().join("mcp").join("tool-shapes.json");
    std::fs::create_dir_all(record.parent().expect("a record folder")).expect("the record folder");
    std::fs::write(&record, b"this is not a record of approved tools").expect("a record that cannot be read");
    let run = fixture.cli(&["plugins", "remove", "echoplug"]);
    assert!(
        !fixture.home().join("plugins").join("echoplug").exists(),
        "the control failed: the plugin's folder was not removed, so nothing was left half done:\n{}",
        run.all()
    );
    assert_ne!(run.code(), 0, "a removal that left the plugin's approved tool definitions recorded exited as a success:\n{}", run.all());
    assert!(!run.stdout.contains("Removed plugin `echoplug`."), "a removal that left the plugin's approved tool definitions recorded was said to be done:\n{}", run.all());
    assert!(run.stderr.contains("approved") && run.stderr.contains("still"), "a removal cut short does not say what is left:\n{}", run.all());
}
