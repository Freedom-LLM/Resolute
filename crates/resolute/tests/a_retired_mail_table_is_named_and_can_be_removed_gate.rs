mod common;

use common::Fixture;

const PASSWORD: &str = "unused-credential-canary";

fn configured() -> Fixture {
    let fixture = Fixture::new("retired-mail-table");
    fixture.write_config(&format!("[operator]\nname = \"reader\"\n[agent_email]\npassword = \"{PASSWORD}\"\nsmtp_password = \"{PASSWORD}\"\n"));
    fixture
}

fn notice(said: &str) {
    assert!(said.contains("[agent_email]` is not supported") && said.contains("passwords are not used") && said.contains("remain stored") && said.contains("config unset agent_email"), "the retired credentials have no explicit notice or removal: {said}");
    assert!(!said.contains(PASSWORD), "a retired credential was printed: {said}");
}

#[test]
fn loading_names_the_unused_passwords_and_the_removal() {
    let fixture = configured();
    let before = std::fs::read(fixture.home().join("config.toml")).unwrap();
    let refused = resolute::config::load_for_the_daemon(&fixture.home()).unwrap_err().to_string();
    notice(&refused);
    assert!(refused.contains(&fixture.home().join("config.toml").display().to_string()), "the refusal does not name the file: {refused}");
    assert_eq!(std::fs::read(fixture.home().join("config.toml")).unwrap(), before);
}

#[test]
fn doctor_offers_removal_and_leaves_it_to_the_operator() {
    let fixture = configured();
    let path = fixture.home().join("config.toml");
    let before = std::fs::read(&path).unwrap();
    notice(&fixture.cli(&["doctor"]).all());
    notice(&fixture.cli(&["doctor", "--json"]).all());
    notice(&fixture.cli(&["doctor", "--fix"]).all());
    assert_eq!(std::fs::read(&path).unwrap(), before, "doctor removed the table without the explicit removal command");
}

#[test]
fn the_explicit_removal_changes_only_the_named_file_and_table() {
    let fixture = configured();
    let own = fixture.home().join("config.toml");
    let before = std::fs::read(&own).unwrap();
    let named = fixture.root.join("retired config.toml");
    std::fs::write(&named, &before).unwrap();
    let removed = fixture.cli(&["--config", named.to_str().unwrap(), "config", "unset", "agent_email"]);
    assert!(removed.ok, "the offered removal is refused: {}", removed.all());
    let after = std::fs::read_to_string(&named).unwrap();
    assert!(!after.contains("agent_email") && !after.contains(PASSWORD), "the table or its passwords were retained: {after}");
    assert!(after.contains("[operator]") && after.contains("reader"), "the unrelated setting was changed: {after}");
    assert_eq!(std::fs::read(&own).unwrap(), before, "the command edited a different file");
    assert!(!removed.all().contains(PASSWORD));
    let repeated = fixture.cli(&["--config", named.to_str().unwrap(), "config", "unset", "agent_email"]);
    assert!(repeated.ok, "removing an absent retired table failed: {}", repeated.all());
    let unchanged = std::fs::read(&named).unwrap();
    assert!(!fixture.cli(&["--config", named.to_str().unwrap(), "config", "unset", "unknown_table"]).ok);
    assert_eq!(std::fs::read(&named).unwrap(), unchanged);
}
