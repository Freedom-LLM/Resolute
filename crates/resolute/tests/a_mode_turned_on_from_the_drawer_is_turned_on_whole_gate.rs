mod common;

use common::{FakeProvider, Fixture, Reply};

fn install_mode(fixture: &Fixture) {
    let dir = fixture.home().join("modes").join("careful");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[mode]\nname = \"careful\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
         license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n",
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn first_request(tag: &str, typed: &str) -> (String, Vec<serde_json::Value>) {
    let provider = FakeProvider::start(vec![Reply::text("First.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    install_mode(&fixture);
    let run = fixture.cli_stdin(&["run"], typed);
    let screen = run.all();
    assert!(screen.contains("First."), "the turn did not run, so nothing is measured: {screen}");
    let events = fixture.events();
    (provider.requests().first().map(|r| r.to_string()).unwrap_or_default(), events)
}

#[test]
fn the_control_slash_mode_turns_on_the_layer() {
    let (request, _) = first_request("drawer-control", "/mode careful\nfirst\n");
    assert!(request.contains("Work carefully"), "the control failed: `/mode` did not put the layer in front of the model: {request}");
}

#[test]
fn a_mode_chosen_in_the_drawer_reaches_the_model_and_the_log() {
    let (request, events) = first_request("drawer-mode", "\x1bm\r\x1bmfirst\n");
    assert!(
        request.contains("Work carefully"),
        "a mode turned on from the drawer changed the stack without its layer reaching the model: {request}"
    );
    assert!(
        events.iter().any(|e| e["type"] == "mode_change"),
        "a mode turned on from the drawer left no mode_change in the log, so a resume takes up a different stack"
    );
}
