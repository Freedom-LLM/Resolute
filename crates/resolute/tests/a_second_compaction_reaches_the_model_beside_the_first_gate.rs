mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn both_summaries_reach_the_model_after_two_compactions() {
    let note = |n: usize| format!("Note {n}: ") + &"the ledger reconciliation for this period runs long and careful. ".repeat(22);
    let provider = FakeProvider::start(vec![
        Reply::text_at_tokens("Noted one.", 8_000),
        Reply::text_at_tokens("Noted two.", 16_000),
        Reply::text_at_tokens("Noted three.", 26_000),
        Reply::text("SUMMARY ONE: notes one to three were about the ledger."),
        Reply::text_at_tokens("Noted four.", 10_000),
        Reply::text_at_tokens("Noted five.", 18_000),
        Reply::text_at_tokens("Noted six.", 26_000),
        Reply::text("SUMMARY TWO: notes four to six continued the ledger."),
        Reply::text_at_tokens("Noted seven.", 10_000),
    ]);
    let fixture = Fixture::new("two-compactions");
    let dir = fixture.home().join("models").join("test-model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"openai_compat\"\nlicense_class = \"own\"\n\n\
         [connection]\nconfig_key = \"fake\"\n\n[context]\nwindow = 40000\npruning_threshold = 0.4\ncompaction_threshold = 0.6\noversized_threshold = 1500\n\n\
         [capabilities]\ninstruction_tier = \"high\"\n",
    )
    .unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.fake]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let lines: Vec<String> = (1..=7).map(note).collect();
    let run = fixture.cli_stdin(&["run", "--no-setup"], &(lines.join("\n") + "\n"));
    assert!(run.all().contains("Noted seven."), "the control failed: the seventh note was not answered:\n{}", run.all());
    let compacted: Vec<(u64, u64)> = fixture
        .events()
        .iter()
        .filter(|e| e["type"] == "context_compacted")
        .map(|e| (e["payload"]["from_seq"].as_u64().unwrap(), e["payload"]["to_seq"].as_u64().unwrap()))
        .collect();
    println!("compactions: {compacted:?}");
    assert_eq!(compacted.len(), 2, "the control failed: two compactions did not happen:\n{}", run.all());
    let last = provider.requests().last().map(serde_json::Value::to_string).unwrap_or_default();
    assert!(last.contains("SUMMARY ONE"), "the first summary is not in what the model was sent last");
    assert!(
        last.contains("SUMMARY TWO"),
        "the second compaction's summary never reached the model, so what it summarized is gone from the context: {compacted:?}"
    );
}
