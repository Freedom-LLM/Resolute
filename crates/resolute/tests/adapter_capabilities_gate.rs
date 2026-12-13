mod common;

use common::{FakeProvider, Fixture, Reply};

fn write_manifest(fixture: &Fixture, capabilities: &str) {
    let dir = fixture.home().join("models").join("test_model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\n\
             license_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"testprov\"\n\n\
             [context]\nwindow = 65536\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n{capabilities}"
        ),
    )
    .unwrap();
}

fn run_turn(tag: &str, capabilities: &str) -> (String, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"test-key\"\n\n\
         [providers.testprov]\nbase_url = \"{url}\"\napi_key = \"operator-key\"\n",
        url = provider.base_url()
    ));
    write_manifest(&fixture, capabilities);

    let run = fixture.cli(&["run", "say done"]);
    assert!(
        run.all().contains("Done."),
        "the turn did not finish: {}",
        run.all()
    );
    (run.all(), provider.requests())
}

#[test]
fn gate_a_model_declared_without_tool_calling_is_not_sent_tools() {
    let (screen, sent) = run_turn("caps-notools", "tool_calls = false\n");
    println!("{screen}");

    let tools = sent[0].get("tools");
    assert!(
        tools.is_none()
            || tools
                .and_then(|t| t.as_array())
                .is_some_and(|a| a.is_empty()),
        "`capabilities.tool_calls = false` was ignored and the model was \
         offered {} tools it was declared unable to call",
        tools
            .and_then(|t| t.as_array())
            .map(|a| a.len())
            .unwrap_or(0)
    );

    assert!(
        screen.contains("capabilities.tool_calls = false"),
        "the operator was not told why the session has no tools:\n{screen}"
    );
    assert!(
        screen.contains("manifest"),
        "the notice does not say where the declaration came from:\n{screen}"
    );
}

#[test]
fn control_a_model_that_declares_nothing_keeps_the_whole_tool_surface() {
    let (screen, sent) = run_turn("caps-tools", "");
    println!("{screen}");

    let tools = sent[0]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tools reached the provider: {}", sent[0]));
    assert!(
        tools.len() > 10,
        "the native tool surface did not reach the model: {} tool(s)",
        tools.len()
    );
    assert!(
        !screen.contains("capabilities.tool_calls"),
        "a model that declared nothing was reported as declaring no tool calls:\n{screen}"
    );
}

#[test]
fn gate_the_streaming_capability_is_what_reaches_the_wire() {
    let (_, sent) = run_turn("caps-stream", "");
    assert_eq!(
        sent[0]["stream"], true,
        "openai_compat declares `streaming: true` and the request did not say so: {}",
        sent[0]
    );
}
