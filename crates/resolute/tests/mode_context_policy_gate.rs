mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_mode(fixture: &Fixture, name: &str, block: &str) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n\
             [layers]\nfull = \"full.md\"\n\
             [policy]\nenforce_gates = []\n{block}"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn medium_document(fixture: &Fixture, name: &str, marker: &str) -> std::path::PathBuf {
    let path = fixture.project().join(name);
    let mut body = format!("# {name}\n\n");
    let mut line = 0;
    while body.len() < 5_000 {
        body.push_str(&format!("Line {line}: the marker-word {marker} is here.\n"));
        line += 1;
    }
    assert!(body.len() > 4_096 && body.len() < 8_192, "{}", body.len());
    std::fs::write(&path, &body).unwrap();
    path
}

const READS_WITH_NO_MODE: (u64, u64) = (5, 10);
const READS_WITH_A_MODE: (u64, u64) = (6, 11);
const READS_AFTER_A_SLASH_MODE: (u64, u64) = (8, 13);

struct Outcome {
    refusals: usize,
    successes: usize,
    screen: String,
}

fn two_retrievals(
    tag: &str,
    root: &str,
    block: &str,
    first: &[&str],
    stdin: &str,
    reads_after_the_first_task: (u64, u64),
) -> Outcome {
    let (alpha_after, beta_after) = reads_after_the_first_task;
    let fixture = Fixture::new(tag);
    let alpha = medium_document(&fixture, "alpha.md", "cinnabar");
    let beta = medium_document(&fixture, "beta.md", "orpiment");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", alpha.display())),
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", beta.display())),
        common::retrieve_after_the_first_task(&fixture, alpha_after),
        common::retrieve_after_the_first_task(&fixture, beta_after),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!("{root}{}{block}", model_config(&provider)));
    install_mode(
        &fixture,
        "frugal",
        "[context_management]\nretrieval_budget = 1\n",
    );
    install_mode(
        &fixture,
        "greedy",
        "[context_management]\nretrieval_budget = 9\n",
    );

    let run = fixture.cli_stdin(first, stdin);
    let screen = run.all();
    assert!(
        screen.contains("Done."),
        "the turn did not finish: {screen}"
    );

    let events = fixture.events();
    let first = common::first_task_seq_in(&events);
    let (alpha_seq, beta_seq) = (first + alpha_after, first + beta_after);
    let results: Vec<&serde_json::Value> = events_of(&events, "tool_result")
        .into_iter()
        .filter(|r| r["payload"]["tool"].as_str() == Some("Retrieve"))
        .collect();
    assert_eq!(results.len(), 2, "not two retrievals: {results:#?}");
    let reads: Vec<&serde_json::Value> = events_of(&events, "tool_result")
        .into_iter()
        .filter(|r| r["payload"]["tool"].as_str() == Some("Read"))
        .collect();
    assert_eq!(
        (reads[0]["seq"].as_u64(), reads[1]["seq"].as_u64()),
        (Some(alpha_seq), Some(beta_seq)),
        "the reads did not land where this gate expects"
    );

    Outcome {
        refusals: results
            .iter()
            .filter(|r| r["payload"]["success"].as_bool() != Some(true))
            .count(),
        successes: results
            .iter()
            .filter(|r| r["payload"]["success"].as_bool() == Some(true))
            .count(),
        screen,
    }
}

#[test]
fn control_with_no_mode_both_retrievals_succeed() {
    let out = two_retrievals(
        "mcpctl",
        "",
        "",
        &["run", "read both and pull them back"],
        "",
        READS_WITH_NO_MODE,
    );
    assert_eq!(
        (out.successes, out.refusals),
        (2, 0),
        "the default budget of three refused one of two retrievals:\n{}",
        out.screen
    );
}

#[test]
fn gate_a_mode_tightens_the_retrieval_budget_at_session_start() {
    let out = two_retrievals(
        "mcpstart",
        "default_mode = \"frugal\"\n",
        "",
        &["run", "read both and pull them back"],
        "",
        READS_WITH_A_MODE,
    );
    assert_eq!(
        (out.successes, out.refusals),
        (1, 1),
        "the mode's `[context_management] retrieval_budget = 1` governed \
         nothing:\n{}",
        out.screen
    );
    assert!(
        out.screen.contains("retrieval budget exhausted: 1/1"),
        "the cap that fired was not the mode's number:\n{}",
        out.screen
    );
}

#[test]
fn gate_a_mode_loaded_with_slash_mode_tightens_it_too() {
    let out = two_retrievals(
        "mcpslash",
        "",
        "",
        &["run"],
        "/mode frugal\nread both and pull them back\n",
        READS_AFTER_A_SLASH_MODE,
    );
    assert_eq!(
        (out.successes, out.refusals),
        (1, 1),
        "a mode switched on with `/mode` took effect for its layer text and not \
         for its policy:\n{}",
        out.screen
    );
}

#[test]
fn gate_a_mode_cannot_loosen_the_operators_budget() {
    let out = two_retrievals(
        "mcploose",
        "default_mode = \"greedy\"\n",
        "[context_management]\nretrieval_budget = 1\n",
        &["run", "read both and pull them back"],
        "",
        READS_WITH_A_MODE,
    );
    assert_eq!(
        (out.successes, out.refusals),
        (1, 1),
        "a mode asking for a bigger budget than the operator allowed got it:\n{}",
        out.screen
    );
    assert!(
        out.screen.contains("retrieval budget exhausted: 1/1"),
        "the operator's number is not what held:\n{}",
        out.screen
    );
}
