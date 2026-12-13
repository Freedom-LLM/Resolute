mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_run_with_default_mode(tag: &str, mode: &str) -> String {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "default_mode = \"{mode}\"\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    fixture.cli(&["run", "--no-setup", "say hello"]).all()
}

#[test]
fn a_default_mode_that_is_not_installed_is_said_rather_than_dropped() {
    let said = a_run_with_default_mode("default-mode-missing", "no-such-mode");
    assert!(
        said.contains("no-such-mode") && said.contains("not an installed mode"),
        "a default_mode naming nothing installed started the session with no mode and no word:\n{said}"
    );
}

#[test]
fn control_an_installed_default_mode_is_turned_on_without_that_notice() {
    let said = a_run_with_default_mode("default-mode-present", "deep-reasoning");
    assert!(said.contains("Done."), "the control failed: the session never answered, so the missing notice says nothing: {said}");
    assert!(!said.contains("not an installed mode"), "{said}");
}
