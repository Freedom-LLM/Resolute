mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn medium_document(fixture: &Fixture, name: &str, marker: &str) -> std::path::PathBuf {
    let path = fixture.project().join(name);
    let mut body = format!("# {name}\n\n");
    let mut line = 0;
    while body.len() < 5_000 {
        body.push_str(&format!("Line {line}: the marker-word {marker} is here.\n"));
        line += 1;
    }
    assert!(body.len() > 4_096, "the fixture must spill to a blob");
    assert!(
        body.len() < 8_192,
        "over the ingestion threshold this is a stub at birth, which the \
         retrieval budget exempts - a different case: {} bytes",
        body.len()
    );
    std::fs::write(&path, &body).unwrap();
    path
}

fn oversized_document(fixture: &Fixture, name: &str, marker: &str) -> std::path::PathBuf {
    let path = fixture.project().join(name);
    let mut body = format!("# {name}\n\n");
    let mut line = 0;
    while body.len() < 12_000 {
        body.push_str(&format!("Line {line}: the marker-word {marker} is here.\n"));
        line += 1;
    }
    assert!(
        body.len() > 8_192,
        "the fixture must be stubbed at ingestion"
    );
    std::fs::write(&path, &body).unwrap();
    path
}

struct Run {
    fixture: Fixture,
    events: Vec<serde_json::Value>,
    screen: String,
}

fn retrievals(run: &Run) -> Vec<(bool, String)> {
    events_of(&run.events, "tool_result")
        .into_iter()
        .filter(|r| r["payload"]["tool"].as_str() == Some("Retrieve"))
        .map(|r| {
            let success = r["payload"]["success"].as_bool().unwrap_or(false);
            let body = match r["payload"]["blob_hash"].as_str() {
                Some(hash) => {
                    let blob = run
                        .fixture
                        .home()
                        .join("sessions")
                        .join(r["session"].as_str().expect("session id"))
                        .join("cache")
                        .join(hash);
                    common::reads::absent_or_read(&blob)
                }
                None => format!(
                    "{}{}",
                    serde_json::to_string(&r["payload"]["result"]).unwrap_or_default(),
                    r["payload"]["error"].as_str().unwrap_or_default()
                ),
            };
            (success, body)
        })
        .collect()
}

fn result_seq(events: &[serde_json::Value], nth: usize, tool: &str) -> u64 {
    let results = events_of(events, "tool_result");
    let event = results
        .get(nth)
        .unwrap_or_else(|| panic!("no {nth}th tool_result in the log: {results:#?}"));
    assert_eq!(
        event["payload"]["tool"].as_str(),
        Some(tool),
        "the {nth}th tool_result is not the {tool} this gate is aimed at"
    );
    event["seq"].as_u64().expect("seq")
}

fn run_reads_then_retrieves(tag: &str, policy: &str, plan: Plan) -> Run {
    let fixture = Fixture::new(tag);
    let alpha = medium_document(&fixture, "alpha.md", "cinnabar");
    let beta = medium_document(&fixture, "beta.md", "orpiment");
    let huge = oversized_document(&fixture, "huge.md", "realgar");

    let mut replies = vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", alpha.display())),
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", beta.display())),
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", huge.display())),
    ];
    for records in plan.retrieve {
        replies.push(common::retrieve_after_the_first_task(&fixture, records));
    }
    replies.push(Reply::text("Done."));
    let provider = FakeProvider::start(replies);
    fixture.write_config(&format!("{}{policy}", model_config(&provider)));

    let run = fixture.cli(&["run", "read the three files and pull them back"]);
    let screen = run.all();
    assert!(
        screen.contains("Done."),
        "the turn did not finish: {screen}"
    );
    let events = fixture.events();
    Run {
        fixture,
        events,
        screen,
    }
}

struct Plan {
    retrieve: Vec<u64>,
}

const ALPHA_AFTER_THE_FIRST_TASK: u64 = 5;
const BETA_AFTER_THE_FIRST_TASK: u64 = 10;
const HUGE_AFTER_THE_FIRST_TASK: u64 = 15;

fn assert_seqs(run: &Run) {
    let first = common::first_task_seq_in(&run.events);
    assert_eq!(result_seq(&run.events, 0, "Read"), first + ALPHA_AFTER_THE_FIRST_TASK);
    assert_eq!(result_seq(&run.events, 1, "Read"), first + BETA_AFTER_THE_FIRST_TASK);
    assert_eq!(result_seq(&run.events, 2, "Read"), first + HUGE_AFTER_THE_FIRST_TASK);
    let huge = run
        .events
        .iter()
        .find(|e| e["seq"].as_u64() == Some(first + HUGE_AFTER_THE_FIRST_TASK))
        .expect("the third read");
    assert!(
        huge["payload"]["stubbed_at_ingestion"].as_bool() == Some(true),
        "the oversized fixture was not stubbed at ingestion, so the exemption \
         test is not testing the exemption: {:#?}",
        huge["payload"]
    );
}

#[test]
fn control_two_retrievals_inside_one_cycle_both_succeed() {
    let run = run_reads_then_retrieves(
        "rbctl",
        "",
        Plan {
            retrieve: vec![ALPHA_AFTER_THE_FIRST_TASK, BETA_AFTER_THE_FIRST_TASK],
        },
    );
    assert_seqs(&run);

    let got = retrievals(&run);
    assert_eq!(got.len(), 2, "not two retrievals: {got:#?}");
    assert!(got[0].0 && got[0].1.contains("cinnabar"), "{:?}", got[0]);
    assert!(got[1].0 && got[1].1.contains("orpiment"), "{:?}", got[1]);
    assert!(
        !run.screen.contains("retrieval budget exhausted"),
        "the default budget of three refused the second of two retrievals"
    );
    assert_eq!(
        events_of(&run.events, "stub_retrieved").len(),
        2,
        "the staleness guard did not log both retrievals"
    );
}

#[test]
fn gate_the_second_retrieval_over_the_budget_is_refused() {
    let run = run_reads_then_retrieves(
        "rbcap",
        "[context_management]\nretrieval_budget = 1\n",
        Plan {
            retrieve: vec![ALPHA_AFTER_THE_FIRST_TASK, BETA_AFTER_THE_FIRST_TASK],
        },
    );
    assert_seqs(&run);

    let got = retrievals(&run);
    assert_eq!(got.len(), 2, "not two retrievals: {got:#?}");
    assert!(
        got[0].0 && got[0].1.contains("cinnabar"),
        "the FIRST retrieval was refused, so the budget of one is off by one: {:?}",
        got[0]
    );
    assert!(
        !got[1].0,
        "the operator's `retrieval_budget = 1` allowed a second retrieval: {:?}",
        got[1]
    );
    assert!(
        got[1].1.contains(
            "[retrieval budget exhausted: 1/1 this cycle, queued for next \
                           boundary]"
        ),
        "the wording of this message is fixed and the agent did not get it: {:?}",
        got[1]
    );
    assert!(
        !got[1].1.contains("orpiment"),
        "the refused retrieval handed the document back anyway: {:?}",
        got[1]
    );
    assert_eq!(
        events_of(&run.events, "stub_retrieved").len(),
        1,
        "a refused retrieval was logged as one: {:#?}",
        events_of(&run.events, "stub_retrieved")
    );

    println!("--- what the agent was handed ---\n{}", got[1].1);
}

#[test]
fn gate_ingestion_stubs_do_not_count_against_the_budget() {
    let run = run_reads_then_retrieves(
        "rbexempt",
        "[context_management]\nretrieval_budget = 1\n",
        Plan {
            retrieve: vec![HUGE_AFTER_THE_FIRST_TASK, HUGE_AFTER_THE_FIRST_TASK, ALPHA_AFTER_THE_FIRST_TASK],
        },
    );
    assert_seqs(&run);

    let got = retrievals(&run);
    assert_eq!(got.len(), 3, "not three retrievals: {got:#?}");
    for (n, (success, body)) in got.iter().enumerate() {
        assert!(
            *success,
            "retrieval {n} was refused under a budget of one, but the budget \
             exempts ingestion stubs: {body}"
        );
    }
    assert!(got[2].1.contains("cinnabar"), "{:?}", got[2]);
}

#[test]
fn gate_the_budget_resets_at_the_next_user_message() {
    let fixture = Fixture::new("rbreset");
    let alpha = medium_document(&fixture, "alpha.md", "cinnabar");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", alpha.display())),
        common::retrieve_after_the_first_task(&fixture, ALPHA_AFTER_THE_FIRST_TASK),
        common::retrieve_after_the_first_task(&fixture, ALPHA_AFTER_THE_FIRST_TASK),
        Reply::text("First done."),
        common::retrieve_after_the_first_task(&fixture, ALPHA_AFTER_THE_FIRST_TASK),
        Reply::text("Second done."),
    ]);
    fixture.write_config(&format!(
        "{}[context_management]\nretrieval_budget = 1\n",
        model_config(&provider)
    ));

    let run = fixture.cli_stdin(&["run", "read it and pull it back twice"], "and again\n");
    let screen = run.all();
    assert!(screen.contains("Second done."), "{screen}");

    let events = fixture.events();
    let alpha_seq = common::first_task_seq_in(&events) + ALPHA_AFTER_THE_FIRST_TASK;
    assert_eq!(result_seq(&events, 0, "Read"), alpha_seq);
    let run = Run {
        fixture,
        events,
        screen,
    };
    let got = retrievals(&run);
    assert_eq!(got.len(), 3, "not three retrievals: {got:#?}");
    assert!(got[0].0, "the first retrieval failed: {:?}", got[0]);
    assert!(
        !got[1].0,
        "the second retrieval in the SAME cycle was allowed: {:?}",
        got[1]
    );
    assert!(
        got[2].0 && got[2].1.contains("cinnabar"),
        "the budget did not reset at the new user message, so an operator who \
         sets a low budget loses retrieval for the rest of the session: {:?}",
        got[2]
    );
    let delivered: Vec<&serde_json::Value> = run
        .events
        .iter()
        .filter(|e| e["type"] == "stub_retrieved" && e["payload"]["queued"] == true
            && (e["payload"]["content"].is_string() || e["payload"]["blob_hash"].is_string()))
        .collect();
    assert_eq!(delivered.len(), 1, "the retrieval refused over the budget was said to be queued and was never delivered at the next boundary");
    assert_eq!(delivered[0]["payload"]["retrieved_seq"], alpha_seq);
    assert_eq!(events_of(&run.events, "stub_retrieved").len(), 3,
        "ordinary retrievals and the queued delivery must all remain recorded");
}
