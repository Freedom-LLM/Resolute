mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_session_over(tag: &str, limit: usize, index_chars: usize) -> String {
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[memory]\nindex_char_limit = {limit}\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let layout = resolute::storage::Layout::at(fixture.home());
    let index = resolute::memory::index_path(&layout, &fixture.project().display().to_string());
    std::fs::create_dir_all(index.parent().expect("a partition directory")).expect("the partition");
    std::fs::write(&index, format!("# Memory\n\n{}\n", "x".repeat(index_chars))).expect("an index written by hand");
    fixture.cli(&["run", "hello"]).all()
}

#[test]
fn gate_an_index_edited_past_its_limit_is_named_when_the_session_loads_it() {
    let said = a_session_over("memory-over", 200, 1000);
    assert!(said.contains("memory index"), "a session loaded an index over its limit without a word: {said}");
}

#[test]
fn control_an_index_well_inside_its_limit_says_nothing() {
    let said = a_session_over("memory-under", 8000, 100);
    assert!(!said.contains("memory index"), "{said}");
}
