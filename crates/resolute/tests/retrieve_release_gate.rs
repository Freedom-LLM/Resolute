mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn tool_message(sent: &serde_json::Value) -> String {
    sent["messages"]
        .as_array()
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

fn medium_document(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.project().join("notes.md");
    let mut body = String::from("# Working notes\n\n");
    let mut line = 0;
    while body.len() < 5_000 {
        body.push_str(&format!(
            "Line {line}: the marker-word cinnabar is on every line of this file.\n"
        ));
        line += 1;
    }
    assert!(body.len() > 4_096, "the fixture must spill to a blob");
    assert!(
        body.len() < 8_192,
        "over the ingestion threshold it is already a stub, which is a \
         different case: {} bytes",
        body.len()
    );
    std::fs::write(&path, &body).unwrap();
    path
}

const READ_RESULT_AFTER_THE_FIRST_TASK: u64 = 5;

struct Run {
    fixture: Fixture,
    events: Vec<serde_json::Value>,
    requests: Vec<serde_json::Value>,
    screen: String,
}

fn run_with(tag: &str, args_extra: &str) -> Run {
    let fixture = Fixture::new(tag);
    let path = medium_document(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        common::retrieve_after_the_first_task_with(&fixture, READ_RESULT_AFTER_THE_FIRST_TASK, args_extra),
        Reply::text("Done."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "read the notes and put them down"]);
    let read_result_seq = common::first_task_seq_under(&fixture.home()) + READ_RESULT_AFTER_THE_FIRST_TASK;
    let screen = run.all();
    assert!(
        screen.contains("Done."),
        "the turn did not finish: {screen}"
    );

    let events = fixture.events();
    let target = events
        .iter()
        .find(|e| e["seq"].as_u64() == Some(read_result_seq))
        .unwrap_or_else(|| panic!("no event at seq {read_result_seq}"));
    assert_eq!(
        (target["type"].as_str(), target["payload"]["tool"].as_str()),
        (Some("tool_result"), Some("Read")),
        "seq {read_result_seq} is not the Read's result any more, so this gate \
         is testing the wrong event: {target:#?}"
    );
    assert!(
        target["payload"].get("stubbed_at_ingestion").is_none(),
        "the fixture crossed the ingestion threshold, which is the case \
         release refuses rather than the case it serves"
    );

    Run {
        fixture,
        requests: provider.requests().to_vec(),
        events,
        screen,
    }
}

fn retrieve_result(run: &Run) -> serde_json::Value {
    events_of(&run.events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Retrieve"))
        .unwrap_or_else(|| panic!("no Retrieve result in the log"))
        .clone()
}

fn result_body(fixture: &Fixture, event: &serde_json::Value) -> String {
    match event["payload"]["blob_hash"].as_str() {
        Some(hash) => {
            let blob = fixture
                .home()
                .join("sessions")
                .join(event["session"].as_str().expect("session id"))
                .join("cache")
                .join(hash);
            std::fs::read_to_string(&blob)
                .unwrap_or_else(|err| panic!("the spilled result is not on disk ({err}): {blob:?}"))
        }
        None => serde_json::to_string(&event["payload"]["result"]).unwrap(),
    }
}

#[test]
fn gate_a_released_result_leaves_the_window_for_a_stub() {
    let run = run_with("relput", ",\"mode\":\"release\"");
    let read_result_seq = common::first_task_seq_in(&run.events) + READ_RESULT_AFTER_THE_FIRST_TASK;

    let released = retrieve_result(&run);
    assert_eq!(
        released["payload"]["success"].as_bool(),
        Some(true),
        "the release failed: {:#?}",
        released["payload"]
    );
    let body = result_body(&run.fixture, &released);
    assert!(body.contains("\"released\":true"), "{body}");
    assert!(body.contains("\"mode\":\"release\""), "{body}");
    assert!(
        body.contains("\"tokens_freed\""),
        "the agent was not told what it got back: {body}"
    );
    assert!(
        !body.contains("cinnabar"),
        "the release handed the document back, which is the opposite of what \
         was asked for: {body}"
    );

    let pruned = events_of(&run.events, "context_pruned");
    let one = pruned
        .first()
        .unwrap_or_else(|| panic!("nothing recorded the release: {:#?}", run.events));
    assert_eq!(
        one["payload"]["released"].as_bool(),
        Some(true),
        "the log cannot tell a release from a boundary prune: {:#?}",
        one["payload"]
    );
    assert!(
        one["payload"].get("forced").is_none(),
        "a release is not a forced prune: {:#?}",
        one["payload"]
    );
    assert_eq!(
        one["payload"]["pruned_spans"][0]["seq"].as_u64(),
        Some(read_result_seq)
    );

    assert!(
        events_of(&run.events, "stub_retrieved").is_empty(),
        "a release was logged as a retrieval: {:#?}",
        events_of(&run.events, "stub_retrieved")
    );

    let after = tool_message(&run.requests[2]);
    assert!(
        !after.contains("cinnabar"),
        "the document is still in the window after the agent put it down:\n{}",
        &after[..after.len().min(700)]
    );
    assert!(
        after.contains(&format!("seq {read_result_seq}")) && after.contains("retrievable"),
        "the stub did not replace it, so the agent has lost the pointer:\n{}",
        &after[..after.len().min(700)]
    );

    println!("--- the operator's line ---");
    for line in run.screen.lines().filter(|l| l.contains("Put down")) {
        println!("{line}");
    }
    assert!(
        run.screen
            .contains(&format!("Put down seq {read_result_seq}")),
        "the operator was not told the agent put something down:\n{}",
        run.screen
    );
    assert!(
        run.screen.contains("still in the log"),
        "the line reads as a deletion, and nothing here deletes:\n{}",
        run.screen
    );

    let read = run
        .events
        .iter()
        .find(|e| e["seq"].as_u64() == Some(read_result_seq))
        .unwrap();
    assert!(
        result_body(&run.fixture, read).contains("cinnabar"),
        "the release deleted content, and nothing in this design ever deletes"
    );
}

#[test]
fn control_an_ordinary_retrieval_leaves_the_window_alone() {
    let run = run_with("relctl", "");

    assert!(
        events_of(&run.events, "context_pruned").is_empty(),
        "an ordinary retrieval pruned something: {:#?}",
        events_of(&run.events, "context_pruned")
    );
    assert_eq!(
        events_of(&run.events, "stub_retrieved").len(),
        1,
        "the staleness guard stopped recording ordinary retrievals"
    );
    let after = tool_message(&run.requests[2]);
    assert!(
        after.contains("cinnabar"),
        "the retrieved document is not in the window:\n{}",
        &after[..after.len().min(700)]
    );
}

const WRITE_RESULT_AFTER_THE_FIRST_TASK: u64 = 5;

#[test]
fn gate_a_write_result_cannot_be_put_down_and_the_refusal_says_why() {
    let fixture = Fixture::new("relwrite");
    let path = fixture.project().join("out.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &format!(
                "{{\"path\":\"{}\",\"content\":\"written\"}}",
                path.display()
            ),
        ),
        common::retrieve_after_the_first_task_with(&fixture, WRITE_RESULT_AFTER_THE_FIRST_TASK, ",\"mode\":\"release\""),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "write a file then try to put it down"]);
    let write_result_seq = common::first_task_seq_under(&fixture.home()) + WRITE_RESULT_AFTER_THE_FIRST_TASK;
    let screen = run.all();
    assert!(screen.contains("Done."), "{screen}");

    let events = fixture.events();
    let target = events
        .iter()
        .find(|e| e["seq"].as_u64() == Some(write_result_seq))
        .unwrap_or_else(|| panic!("no event at seq {write_result_seq}: {events:#?}"));
    assert_eq!(
        (target["type"].as_str(), target["payload"]["tool"].as_str()),
        (Some("tool_result"), Some("Write")),
        "this gate is pointed at the wrong event: {target:#?}"
    );

    let refused = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Retrieve"))
        .expect("the Retrieve call is in the log");
    assert_eq!(
        refused["payload"]["success"].as_bool(),
        Some(false),
        "a write result was put down: {:#?}",
        refused["payload"]
    );
    let error = refused["payload"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("write"), "the rule is not named: {error}");
    assert!(
        error.contains("evidence and verification results only"),
        "the refusal does not say which results can be put down, so it reads as \
         an arbitrary no: {error}"
    );
    assert!(
        error.contains("nothing was released"),
        "the agent cannot tell whether anything changed: {error}"
    );
    assert!(
        events_of(&events, "context_pruned").is_empty(),
        "a refused release pruned something anyway"
    );
}
