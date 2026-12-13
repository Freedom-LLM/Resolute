mod common;

use common::Fixture;

#[test]
fn a_key_that_is_not_declared_is_removed_by_unset() {
    let fixture = Fixture::new("retired-unset");
    fixture.write_config("[operator]\nname = \"owner\"\ncalled = \"Spark\"\n");
    let removed = fixture.cli(&["config", "unset", "operator.called"]);
    let held = common::reads::must_read(&fixture.home().join("config.toml"));
    assert!(removed.ok, "a key the configuration still holds could not be removed: {}", removed.all());
    assert!(!held.contains("called"), "the retired key is still in the file: {held}");
    assert!(held.contains("name = \"owner\""), "unset removed more than the retired key: {held}");
    let absent = fixture.cli(&["config", "unset", "operator.nothing_here"]);
    assert!(!absent.ok && absent.all().contains("not a configuration key"), "the control failed: a key neither declared nor held was not refused: {}", absent.all());
}
