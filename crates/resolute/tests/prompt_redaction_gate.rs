mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const SECRET: &str = "alpenglow-8812xy";
const DECOY: &str = "cinnabar-7391zw";

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
    log_text: String,
}

fn run_prompting(tag: &str) -> Run {
    run_writing(tag, &format!("{DECOY}-{SECRET}.txt"))
}

fn run_writing(tag: &str, path: &str) -> Run {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({ "path": path, "content": "ordinary file contents" }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [secrets]\nservice_token = \"{SECRET}\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli(&["run", "do the thing"]);
    let events = fixture.events();
    Run {
        log_text: serde_json::to_string(&events).unwrap(),
        events,
        screen: run.all(),
    }
}

#[test]
fn a_secret_in_the_part_of_a_long_path_the_prompt_keeps_is_still_taken_out() {
    let padding = "x".repeat(120);
    let run = run_writing(
        "promptredactlong",
        &format!("{padding}-{DECOY}-{SECRET}.txt"),
    );

    assert!(
        run.screen.contains("PERMISSION REQUIRED"),
        "no permission prompt was drawn, so there is nothing to measure:\n{}",
        run.screen
    );
    assert!(
        run.screen.contains(DECOY),
        "the control word is not on screen, so the path was cut before either \
         word could be reached and the secret's absence proves nothing:\n{}",
        run.screen
    );
    assert!(
        !run.screen.contains(SECRET),
        "a configured secret sat in the part of a long path the prompt KEEPS, \
         and truncation is not going to save it:\n{}",
        run.screen
    );
    assert!(
        !run.log_text.contains(SECRET),
        "the configured secret is in the event log"
    );
    let requests = events_of(&run.events, "perm_request");
    assert_eq!(requests.len(), 1, "no perm_request was written");
    let summary = requests[0]["payload"]["args_summary"].as_str().unwrap();
    assert!(summary.starts_with("..."), "the path summary was not shortened: {summary}");
    assert!(summary.contains(DECOY), "the kept path tail lost its control word: {summary}");
    assert!(!summary.contains(SECRET), "the kept path tail contains the secret: {summary}");

}

#[test]
fn gate_a_configured_secret_never_reaches_the_permission_prompt() {
    let run = run_prompting("promptredact");

    assert!(
        run.screen.contains("PERMISSION REQUIRED"),
        "no permission prompt was drawn, so there is nothing to measure:\n{}",
        run.screen
    );

    assert!(
        !run.screen.contains(SECRET),
        "a configured secret was printed above `Allow?`:\n{}",
        run.screen
    );
    assert!(
        !run.log_text.contains(SECRET),
        "the configured secret is in the event log"
    );

    assert!(
        run.screen.contains(DECOY),
        "an ordinary word was scrubbed from the prompt too, so the redaction \
         above is not evidence that `[secrets]` was read:\n{}",
        run.screen
    );
    assert!(
        run.log_text.contains(DECOY),
        "an ordinary word was scrubbed from the log too"
    );
}

#[test]
fn the_recorded_summary_is_the_redacted_one_the_operator_saw() {
    let run = run_prompting("promptredactlog");

    let requests = events_of(&run.events, "perm_request");
    assert_eq!(requests.len(), 1, "no perm_request was written");
    let summary = requests[0]["payload"]["args_summary"]
        .as_str()
        .expect("args_summary belongs on perm_request");
    assert!(
        !summary.contains(SECRET),
        "the recorded summary carries the secret: {summary}"
    );
    assert!(
        summary.contains(DECOY),
        "the recorded summary is not the file path at all: {summary}"
    );
}
