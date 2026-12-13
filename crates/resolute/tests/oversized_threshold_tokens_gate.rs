mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn medium_file(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.project().join("medium.txt");
    let mut body = String::new();
    for line in 0..230 {
        body.push_str(&format!("line {line}: the marker-word cinnabar is here\n"));
    }
    assert!(
        (8_400..12_000).contains(&body.len()),
        "the fixture has to sit between the token threshold and the byte floor, \
         and it is {} bytes",
        body.len()
    );
    std::fs::write(&path, &body).unwrap();
    path
}

fn install_model(fixture: &Fixture, window: u32) {
    let dir = fixture.home().join("models").join("test_model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\n\
             license_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"testprov\"\n\n\
             [context]\nwindow = {window}\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();
}

struct Run {
    result: serde_json::Value,
    sent: Vec<serde_json::Value>,
}

fn read_with_window(tag: &str, window: u32) -> Run {
    let fixture = Fixture::new(tag);
    let path = medium_file(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Read",
            &serde_json::json!({ "path": path.display().to_string() }).to_string(),
        ),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"test-key\"\n\n\
         [providers.testprov]\nbase_url = \"{url}\"\napi_key = \"test-key\"\n",
        url = provider.base_url()
    ));
    install_model(&fixture, window);

    let run = fixture.cli(&["run", "read the file"]);
    assert!(run.all().contains("Read it."), "{}", run.all());

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Read")
        .unwrap_or_else(|| panic!("no Read result in the log: {events:#?}"))
        .clone();
    Run {
        result,
        sent: provider.requests().to_vec(),
    }
}

fn tool_messages(sent: &[serde_json::Value]) -> String {
    sent.last()
        .and_then(|r| r["messages"].as_array())
        .map(|messages| {
            messages
                .iter()
                .filter(|m| m["role"].as_str() == Some("tool"))
                .map(|m| m["content"].as_str().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[test]
fn a_small_window_stubs_a_result_the_byte_floor_would_wave_through() {
    let run = read_with_window("oversized-tokens-small", 32_768);
    println!("{}", serde_json::to_string_pretty(&run.result).unwrap());

    assert_eq!(
        run.result["payload"]["stubbed_at_ingestion"],
        serde_json::json!(true),
        "the token threshold did not stub a result its own model cannot hold"
    );
    assert_eq!(
        run.result["payload"]["ingestion_threshold_tokens"],
        serde_json::json!(2048),
        "the token threshold the decision was made against is not on the record"
    );
    assert_eq!(
        run.result["payload"]["ingestion_threshold_bytes"],
        serde_json::json!(12000)
    );

    let seen = tool_messages(&run.sent);
    assert!(
        seen.contains("stubbed at ingestion"),
        "the model was not handed a stub at all: {seen}"
    );

    assert!(
        !seen.contains("line 20: the marker-word cinnabar is here"),
        "the whole file went into a 32k window despite being stubbed on the \
         record — a stub bigger than the model's own ceiling is not a stub: {seen}"
    );
    assert!(
        seen.contains("bytes omitted"),
        "the excerpt was not bounded at all: {seen}"
    );
}

#[test]
fn a_large_window_lets_the_same_result_through_whole() {
    let run = read_with_window("oversized-tokens-large", 131_072);
    println!("{}", serde_json::to_string_pretty(&run.result).unwrap());

    assert!(
        run.result["payload"].get("stubbed_at_ingestion").is_none(),
        "a result well inside a 128k window was stubbed anyway, which would make \
         the small-window half of this gate prove nothing: {}",
        run.result
    );
    assert!(
        run.result["payload"]
            .get("ingestion_threshold_tokens")
            .is_none(),
        "a field with no meaning here is absent, never false"
    );

    let seen = tool_messages(&run.sent);
    assert!(
        seen.contains("line 39: the marker-word cinnabar is here"),
        "the model did not get the whole file: {seen}"
    );
}
