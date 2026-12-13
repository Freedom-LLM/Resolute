mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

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
    assert!(body.len() > 4_096 && body.len() < 8_192, "{}", body.len());
    std::fs::write(&path, &body).unwrap();
    path
}

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
}

const BASH_RESULT_AFTER_THE_FIRST_TASK: u64 = 5;

fn release_after(tag: &str, command: &str, result_after_the_first_task: u64) -> Run {
    let fixture = Fixture::new(tag);
    medium_document(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":{}}}", json_str(command))),
        common::retrieve_after_the_first_task_with(&fixture, result_after_the_first_task, ",\"mode\":\"release\""),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli(&["run", "run it then put the result down"]);
    let events = fixture.events();
    let result_seq = common::first_task_seq_in(&events) + result_after_the_first_task;

    let target = events
        .iter()
        .find(|e| e["seq"].as_u64() == Some(result_seq))
        .unwrap_or_else(|| panic!("no event at seq {result_seq}: {events:#?}"));
    assert_eq!(
        (target["type"].as_str(), target["payload"]["tool"].as_str()),
        (Some("tool_result"), Some("Bash")),
        "seq {result_seq} is not the Bash result any more, so this gate is \
         pointed at the wrong event: {target:#?}"
    );

    Run {
        events,
        screen: run.all(),
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn retrieve_result(run: &Run) -> serde_json::Value {
    events_of(&run.events, "tool_result")
        .into_iter()
        .find(|r| r["payload"]["tool"].as_str() == Some("Retrieve"))
        .unwrap_or_else(|| panic!("no Retrieve result in the log: {:#?}", run.events))
        .clone()
}

#[test]
fn gate_an_evidence_class_bash_result_can_be_released() {
    let run = release_after("bashprunable", "cat notes.md", BASH_RESULT_AFTER_THE_FIRST_TASK);

    let call = events_of(&run.events, "tool_call")
        .into_iter()
        .find(|e| e["payload"]["tool"].as_str() == Some("Bash"))
        .expect("the Bash call is in the log");
    assert_eq!(
        call["action_class"].as_str(),
        Some("evidence"),
        "the premise of this gate is gone: `cat` is not evidence-class"
    );

    let released = retrieve_result(&run);
    assert_eq!(
        released["payload"]["success"].as_bool(),
        Some(true),
        "evidence-class results are prunable and this one was refused: {:#?}\n\
         Screen:\n{}",
        released["payload"],
        run.screen
    );
    assert_eq!(
        released["payload"]["result"]["released"].as_bool(),
        Some(true),
        "the release reported success without putting anything down: {:#?}",
        released["payload"]
    );
    assert!(
        released["payload"]["result"]["tokens_freed"]
            .as_u64()
            .is_some_and(|n| n > 0),
        "nothing left the window: {:#?}",
        released["payload"]
    );
}

#[test]
fn control_a_write_class_bash_result_is_still_refused() {
    let run = release_after("bashunprunable", "echo hello > scratch.md", BASH_RESULT_AFTER_THE_FIRST_TASK);

    let call = events_of(&run.events, "tool_call")
        .into_iter()
        .find(|e| e["payload"]["tool"].as_str() == Some("Bash"))
        .expect("the Bash call is in the log");
    assert_eq!(
        call["action_class"].as_str(),
        Some("write"),
        "the control's premise is gone: the redirect is not write-class"
    );

    let released = retrieve_result(&run);
    assert_eq!(
        released["payload"]["success"].as_bool(),
        Some(false),
        "a write-class result was released: {:#?}",
        released["payload"]
    );
    let text = serde_json::to_string(&released["payload"]).unwrap();
    assert!(
        text.contains("pruning takes evidence and verification results only"),
        "the refusal did not say why a write result is never pruned: {text}"
    );
}
