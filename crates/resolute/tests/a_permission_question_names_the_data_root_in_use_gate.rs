mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn the_tool_manifest_a_question_shows_names_the_data_root_in_use() {
    let fixture = Fixture::new("manifest-names-the-root");
    let provider = FakeProvider::start(vec![
        Reply::tool("Snapshot", "{\"action\":\"restore\",\"name\":\"before\"}"),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "keep the ledger"], "d\nn\n");
    let screen = format!("{}{}", run.stdout, run.stderr);
    let row = screen
        .lines()
        .find(|line| line.contains("Tool manifest"))
        .unwrap_or_else(|| panic!("the control failed: no question showed a tool manifest, so nothing here was measured:\n{screen}"))
        .to_string();
    let root = fixture.home().display().to_string();
    assert_ne!(root, "~/.resolute", "the control failed: the fixture's data root is the default one");
    assert!(!row.contains("~/.resolute"), "a question names ~/.resolute while the data root is {root}: {row}");
    assert!(row.contains(&format!("{root}/sessions")), "a question does not name the sessions folder of the data root in use ({root}): {row}");
}
