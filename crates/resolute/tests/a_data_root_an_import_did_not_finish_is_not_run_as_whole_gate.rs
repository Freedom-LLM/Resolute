mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn gate_a_half_restored_data_root_is_named_and_no_session_runs_on_it() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("import-incomplete");
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let marker = fixture.home().join(resolute::storage::archive::INCOMPLETE_RESTORE);
    std::fs::write(&marker, "Import incomplete\n").unwrap();

    let run = fixture.cli_stdin(&["run", "say hello"], "/end\n");
    let listed = fixture.cli(&["sessions"]);
    println!("{}\n{}", run.all(), listed.all());

    assert!(!run.ok, "a session ran on a data root an import did not finish: {}", run.all());
    assert!(provider.requests().is_empty(), "the model was asked something on a half-restored data root");
    assert!(
        run.all().contains(&marker.display().to_string()) && run.all().contains("resolute import"),
        "the refusal does not name the marker or how to finish the import: {}",
        run.all()
    );
    assert!(listed.ok, "a read-only command was refused: {}", listed.all());
    assert!(
        listed.all().contains(&marker.display().to_string()),
        "a command reading a half-restored data root does not say so: {}",
        listed.all()
    );
}

#[test]
fn control_a_data_root_with_no_marker_runs() {
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    let fixture = Fixture::new("import-complete");
    fixture.write_config(&format!(
        "[dashboard]\nenabled = false\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "say hello"], "/end\n");
    println!("{}", run.all());
    assert!(run.all().contains("Hello."), "{}", run.all());
    assert!(!run.all().contains(resolute::storage::archive::INCOMPLETE_RESTORE), "{}", run.all());
}
