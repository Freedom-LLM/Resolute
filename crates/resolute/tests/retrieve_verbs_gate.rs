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

fn big_document(fixture: &Fixture) -> std::path::PathBuf {
    let path = fixture.project().join("report.md");
    let mut body = String::from("# Quarterly report\n\n");
    for section in 0..40 {
        body.push_str(&format!("## Section {section}\n\n"));
        for line in 0..10 {
            body.push_str(&format!(
                "Paragraph {line} of section {section}. The needle-word \
                 vermilion appears only in section 7.\n"
            ));
        }
        if section == 7 {
            body.push_str("The needle-word vermilion is here.\n");
        }
        body.push('\n');
    }
    assert!(body.len() > 8192);
    std::fs::write(&path, &body).unwrap();
    path
}

const READ_RESULT_AFTER_THE_FIRST_TASK: u64 = 5;

fn retrieve_with(tag: &str, args_extra: &str) -> (String, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let path = big_document(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        common::retrieve_after_the_first_task_with(&fixture, READ_RESULT_AFTER_THE_FIRST_TASK, args_extra),
        Reply::text("Done."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "read and retrieve"]);
    let read_result_seq = common::first_task_seq_under(&fixture.home()) + READ_RESULT_AFTER_THE_FIRST_TASK;
    assert!(
        run.all().contains("Done."),
        "the turn did not finish: {}",
        run.all()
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

    let results = events_of(&events, "tool_result");
    let retrieve = results
        .iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Retrieve"))
        .unwrap_or_else(|| panic!("no Retrieve result in the log: {results:#?}"));
    assert_eq!(
        retrieve["payload"]["success"].as_bool(),
        Some(true),
        "the Retrieve call failed: {:#?}",
        retrieve["payload"]
    );

    (result_body(&fixture, retrieve), events.to_vec())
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
fn gate_a_filed_document_comes_back_as_the_document_not_as_a_placeholder() {
    let (seen, events) = retrieve_with("retrfull", "");

    let read = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Read"))
        .expect("the read is in the log");
    assert_eq!(read["payload"]["storage"].as_str(), Some("spilled"));
    assert_eq!(
        read["payload"]["stubbed_at_ingestion"].as_bool(),
        Some(true)
    );

    assert!(
        seen.contains("Section 7"),
        "Retrieve handed back a placeholder instead of the filed document, so \
         the only exit from the File Cabinet is a dead end:\n{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        !seen.contains("spilled_bytes"),
        "the spill placeholder is still in what the agent was given:\n{}",
        &seen[..seen.len().min(700)]
    );
}

#[test]
fn gate_outline_hands_back_the_structure_without_the_document() {
    let (seen, _) = retrieve_with("retroutline", ",\"mode\":\"outline\"");
    assert!(seen.contains("\"mode\":\"outline\""));
    assert!(
        seen.contains("Section 0"),
        "the outline is missing the document's headings:\n{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        seen.contains("prose"),
        "the outline did not recognize the shape:\n{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        !seen.contains("Paragraph 5 of section 20"),
        "the outline carried the body, which makes it a re-inline"
    );
}

#[test]
fn gate_search_finds_the_needle_and_gives_its_line_number() {
    let (seen, _) = retrieve_with("retrsearch", ",\"mode\":\"search\",\"query\":\"vermilion\"");
    assert!(
        seen.contains("match_count"),
        "search returned no match block:\n{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        seen.contains("vermilion"),
        "the needle is not in the matches:\n{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        seen.contains("\"line\""),
        "a match with no line number cannot be followed up with a span:\n{}",
        &seen[..seen.len().min(700)]
    );
}

#[test]
fn gate_a_span_carries_the_read_through_cursor() {
    let (seen, _) = retrieve_with(
        "retrspan",
        ",\"mode\":\"span\",\"from_line\":1,\"lines\":12",
    );
    assert!(
        seen.contains("next_line"),
        "a span with more document after it did not say where to carry on \
         from, so the read-through cursor does not exist:\n{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        seen.contains("Quarterly report"),
        "{}",
        &seen[..seen.len().min(700)]
    );
    assert!(
        !seen.contains("Section 30"),
        "the span returned the whole document"
    );
}

#[test]
fn control_a_small_result_retrieves_whole_and_unchanged() {
    let fixture = Fixture::new("retrsmall");
    let path = fixture.project().join("small.txt");
    std::fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", path.display())),
        common::retrieve_after_the_first_task(&fixture, READ_RESULT_AFTER_THE_FIRST_TASK),
        Reply::text("Done."),
    ]);
    fixture.write_config(&model_config(&provider));

    let run = fixture.cli(&["run", "read and retrieve"]);
    assert!(run.all().contains("Done."), "{}", run.all());

    let events = fixture.events();
    let read = events_of(&events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Read"))
        .expect("the read is in the log");
    assert_eq!(
        read["payload"]["storage"].as_str(),
        Some("inline"),
        "the control is not the small case"
    );
    assert!(read["payload"].get("stubbed_at_ingestion").is_none());

    let seen = tool_message(&provider.requests()[2]);
    assert!(
        seen.contains("beta"),
        "the small result did not come back:\n{seen}"
    );
    assert!(
        seen.contains("\"mode\":\"full\""),
        "the default mode is not reported, so the agent cannot tell which \
         shape it is holding:\n{seen}"
    );
    assert!(
        !seen.contains("next_line"),
        "a whole-event retrieval grew a cursor:\n{seen}"
    );
}
