mod common;

use common::{FakeProvider, Fixture, Reply, reads};

const UNFAMILIAR: &str = "frobnicate --gently";
const CLASSIFIER: &str = "You are a command classifier";

fn fingerprint(command: &str) -> String {
    let normalized = resolute::sandbox::classifier::Cache::normalize(command);
    resolute::events::log::sha256_hex(normalized.as_bytes())
}

fn run_once(fixture: &Fixture, classifier: Reply) -> FakeProvider {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": UNFAMILIAR }).to_string()),
        classifier,
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!(
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n",
        provider.base_url()
    ));
    let output = fixture.cli_stdin(&["run", "Run the unfamiliar command."], "n\n");
    println!("$ resolute run 'Run the unfamiliar command.'\n{}\nexit {:?}", output.all(), output.code);
    assert!(output.all().contains("Finished."), "the session did not reach its last reply: {}", output.all());
    provider
}

fn classifier_asks(provider: &FakeProvider) -> usize {
    provider
        .requests()
        .iter()
        .filter(|request| request.to_string().contains(CLASSIFIER) && request.to_string().contains(UNFAMILIAR))
        .count()
}

fn kept_row(fixture: &Fixture) -> Option<serde_json::Value> {
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = resolute::sandbox::classifier::Cache::path(&layout, &fixture.project());
    let text = reads::absent_or_read(&path);
    println!("CACHE {}\n{text}", path.display());
    if text.is_empty() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(&text).expect("the cache is JSON");
    value["entries"]
        .as_array()
        .expect("the cache has entries")
        .iter()
        .find(|row| row["command_sha256"] == fingerprint(UNFAMILIAR))
        .cloned()
}

#[test]
fn a_model_that_failed_leaves_no_verdict_and_the_next_session_asks_it_again() {
    let fixture = Fixture::new("nk");

    let failed = run_once(&fixture, Reply::failure(400, "{\"error\": {\"message\": \"the classifier is down\"}}"));
    assert_eq!(classifier_asks(&failed), 1, "the first session never put the command to the model");
    assert_eq!(kept_row(&fixture), None, "a write verdict the model never gave was kept for later sessions");

    let answered = run_once(&fixture, Reply::text("read"));
    assert_eq!(
        classifier_asks(&answered),
        1,
        "the next session served the fallback back instead of asking the model"
    );
    let row = kept_row(&fixture).expect("a verdict the model gave was not kept");
    assert_eq!(row["layer"], "model", "{row}");
    assert_eq!(row["action_class"], "evidence", "{row}");
    assert_eq!(row["model"], "test/model", "{row}");

    let served = run_once(&fixture, Reply::text("Finished."));
    assert_eq!(classifier_asks(&served), 0, "a verdict the model gave was asked for again");
}

#[test]
fn a_model_that_answered_neither_word_is_asked_again_next_time() {
    let fixture = Fixture::new("ng");

    let garbled = run_once(&fixture, Reply::text("perhaps"));
    assert_eq!(classifier_asks(&garbled), 1, "the command was never put to the model");
    assert_eq!(
        kept_row(&fixture),
        None,
        "an answer that read as neither word was kept as the model's verdict"
    );

    let answered = run_once(&fixture, Reply::text("read"));
    assert_eq!(classifier_asks(&answered), 1, "the next session did not put the command to the model again");
    assert_eq!(kept_row(&fixture).map(|row| row["layer"].clone()), Some(serde_json::json!("model")));
}
