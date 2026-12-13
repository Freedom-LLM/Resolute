mod common;

use common::Fixture;

fn a_file_from_before_retain_days_existed(fixture: &Fixture) -> String {
    let older: String = resolute::setup::silent::reference_config()
        .lines()
        .filter(|line| !line.starts_with("# retain_days ="))
        .map(|line| format!("{line}\n"))
        .collect();
    fixture.write_config(&older);
    older
}

#[test]
fn a_yes_to_a_missing_key_writes_it_and_the_next_check_is_clean() {
    let fixture = Fixture::new("config-check-yes");
    a_file_from_before_retain_days_existed(&fixture);

    let asked = fixture.cli_stdin(&["config", "check"], "y\n");
    let said = asked.all();
    assert!(asked.ok, "{said}");
    assert!(
        said.contains("Config key 'daemon_log.retain_days' is missing") && said.contains("Add with default value (5)?"),
        "config check did not ask about the key the file lacks:\n{said}"
    );

    let written = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    let doc: toml_edit::DocumentMut = written.parse().unwrap();
    assert_eq!(
        doc.get("daemon_log").and_then(|t| t.get("retain_days")).and_then(|v| v.as_integer()),
        Some(5),
        "the operator said yes and the key was not written:\n{said}\n{written}"
    );
    assert_eq!(
        written.lines().next(),
        resolute::setup::silent::reference_config().lines().next(),
        "the added key went above the file's own header"
    );

    let again = fixture.cli(&["config", "check"]).all();
    assert!(again.contains("Config is up to date"), "{again}");
}

#[test]
fn control_a_no_leaves_the_file_as_it_was() {
    let fixture = Fixture::new("config-check-no");
    let older = a_file_from_before_retain_days_existed(&fixture);

    let said = fixture.cli_stdin(&["config", "check"], "n\n").all();
    assert!(said.contains("daemon_log.retain_days"), "{said}");
    assert_eq!(
        std::fs::read_to_string(fixture.home().join("config.toml")).unwrap(),
        older,
        "a no changed the file"
    );
}
