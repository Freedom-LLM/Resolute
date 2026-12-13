mod common;

use common::{ANSWERS_ON_STDIN, BIN, FakeProvider, Fixture, Reply, processes};
use std::process::{Command, Stdio};

fn a_write_answered_by_the_pipe(tag: &str, with_the_flag: bool) -> (bool, String) {
    let fixture = Fixture::new(tag);
    let target = fixture.project().join("asked-for.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({ "path": target.display().to_string(), "content": "written" }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let mut args = vec!["run"];
    if with_the_flag {
        args.push(ANSWERS_ON_STDIN);
    }
    args.push("write the file");
    let held = processes::Owned::adopt(
        Command::new(BIN)
            .args(&args)
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held.typed_output("y\n").expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (target.exists(), screen)
}

#[test]
fn a_y_on_a_pipe_answers_nothing_unless_the_caller_said_answers_come_that_way() {
    let (written, screen) = a_write_answered_by_the_pipe("pipeanswer-unflagged", false);
    assert!(
        screen.contains("PERMISSION REQUIRED"),
        "the question was never put, so this row measured nothing:\n{screen}"
    );
    assert!(
        !written,
        "a `y` that happened to be on the pipe allowed a write nobody at a keyboard approved:\n{screen}"
    );
    assert!(
        screen.contains(ANSWERS_ON_STDIN),
        "the question went unanswered and nothing said how to answer it from a pipe:\n{screen}"
    );
}

#[test]
fn control_the_same_y_answers_when_the_caller_says_answers_come_on_stdin() {
    let (written, screen) = a_write_answered_by_the_pipe("pipeanswer-flagged", true);
    assert!(written, "a piped answer the caller said was meant did not answer:\n{screen}");
}
