mod common;

use common::{FakeProvider, Fixture, Reply};

fn a_run_answering(tag: &str, typed: &str) -> (Fixture, common::Run) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": "rm ./first" }).to_string(),
        ),
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": "rm ./second" }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    std::fs::write(fixture.project().join("first"), b"one").expect("the first file");
    std::fs::write(fixture.project().join("second"), b"two").expect("the second file");
    let run = fixture.cli_stdin(&["run", "remove both files"], typed);
    (fixture, run)
}

fn still_there(fixture: &Fixture, name: &str) -> bool {
    fixture.project().join(name).exists()
}

#[test]
fn a_second_answer_typed_on_a_pipe_answers_the_second_question() {
    let (fixture, run) = a_run_answering("two-answers", "y\ny\n");
    assert_eq!(
        run.all().matches("PERMISSION REQUIRED").count(),
        2,
        "the run did not reach two questions, so this gate is measuring nothing:\n{}",
        run.all()
    );
    assert!(
        !still_there(&fixture, "first"),
        "the first answer did not allow the first call"
    );
    assert!(
        !still_there(&fixture, "second"),
        "the second question was answered with the line ending of the first answer \
         rather than with the second answer, so an operator piping answers has every \
         second one taken from them:\n{}",
        run.all()
    );
}

#[test]
fn control_a_bare_line_ending_still_denies() {
    let (fixture, run) = a_run_answering("bare-enter", "\ny\n");
    assert!(
        still_there(&fixture, "first"),
        "an answer of nothing at all allowed the call, so the default stopped being \
         refusal:\n{}",
        run.all()
    );
    assert!(
        !still_there(&fixture, "second"),
        "the line ending answered more than the one question it was typed for:\n{}",
        run.all()
    );
}

#[test]
fn control_denying_the_first_still_reaches_the_second() {
    let (fixture, run) = a_run_answering("deny-then-allow", "n\ny\n");
    assert!(
        still_there(&fixture, "first"),
        "a refusal did not refuse:\n{}",
        run.all()
    );
    assert!(
        !still_there(&fixture, "second"),
        "the answer after a refusal was taken from the operator:\n{}",
        run.all()
    );
}
