mod common;

use common::{FakeProvider, Fixture, Reply};

fn every_log(fixture: &Fixture) -> Vec<Vec<serde_json::Value>> {
    common::reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| common::reads::absent_or_read(&entry.path().join("events.jsonl")))
        .filter(|text| !text.is_empty())
        .map(|text| text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
        .collect()
}

fn a_piped_run(answers: &str, tag: &str) -> (Option<i32>, String, Fixture) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &serde_json::json!({"goal": "make the scratch folder", "wait": true}).to_string()),
        Reply::tool("Bash", &serde_json::json!({"command": "mkdir scratchdir"}).to_string()),
        Reply::text("Child done."),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "60", common::BIN, "run", "--no-setup", "--answers-on-stdin", "make it"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = held.typed_output(answers).unwrap();
    let _ = fixture.cli(&["daemon", "stop"]);
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let tail: String = said.lines().filter(|line| !line.trim().is_empty()).rev().take(25).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    (out.status.code(), tail, fixture)
}

#[test]
fn a_childs_question_asked_after_the_answers_ran_out_is_refused_and_the_run_ends() {
    let (code, said, fixture) = a_piped_run("", "piped-child-unanswered");
    assert_ne!(code, Some(124), "the run waited on the child's question after its answers ran out and was killed by the timeout:\n{said}");
    let child = every_log(&fixture).into_iter().find(|log| log.iter().any(|event| event["type"] == "tool_call" && event["payload"]["tool"] == "Bash"));
    let child = child.unwrap_or_else(|| panic!("the control failed: no child made its Bash call:\n{said}"));
    assert!(child.iter().any(|event| event["type"] == "perm_request"), "the control failed: the child's write was not asked about");
    assert!(!std::path::Path::new(&fixture.project().join("scratchdir")).exists(), "a question nobody answered ran its command");
}

#[test]
fn control_a_childs_question_answered_on_stdin_runs() {
    let (code, said, fixture) = a_piped_run("y\n", "piped-child-answered");
    assert_ne!(code, Some(124), "the run hung even with its answer given:\n{said}");
    assert!(fixture.project().join("scratchdir").exists(), "the child's question answered yes did not run:\n{said}");
}
