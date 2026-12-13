mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

use resolute::sandbox::catastrophic::{CONFIRM_INSTRUCTION, type_back_accepted};

fn phrase_the_prompt_asks_for() -> String {
    let mut parts = CONFIRM_INSTRUCTION.split('\'');
    parts.next();
    parts
        .next()
        .expect("the confirmation instruction no longer quotes the phrase it asks for")
        .to_string()
}

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
}

fn session(tag: &str, command: &str, script: &str) -> Run {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run"], script);
    Run {
        events: fixture.events(),
        screen: run.all(),
    }
}

fn bash_result(run: &Run) -> &serde_json::Value {
    assert!(
        run.screen.contains("CATASTROPHIC RISK"),
        "the catastrophic prompt did not fire, so nothing is being measured:\n{}",
        run.screen
    );
    let results = events_of(&run.events, "tool_result");
    assert_eq!(
        results.len(),
        1,
        "expected one tool_result, got {}. Screen:\n{}",
        results.len(),
        run.screen
    );
    &results[0]["payload"]
}

#[test]
fn the_phrase_the_prompt_asks_for_is_the_phrase_that_is_accepted() {
    let asked = phrase_the_prompt_asks_for();
    assert!(
        type_back_accepted(&asked),
        "the prompt asks the operator to type {asked:?} and that answer is refused"
    );
}

#[test]
fn a_command_confirmed_at_the_catastrophic_question_is_not_asked_about_again() {
    let run = session(
        "catconfirmonce",
        "echo sudo apt update; sudo -n true; true",
        &format!("run it with sudo\n{}\n", phrase_the_prompt_asks_for()),
    );

    let result = bash_result(&run);
    assert_eq!(
        result["success"], true,
        "the operator confirmed the command at the catastrophic question and it was \
         put to them a second time: {result}\n{}",
        run.screen
    );
    let why = events_of(&run.events, "perm_grant")
        .into_iter()
        .find(|grant| grant["payload"]["scope"] == "catastrophic_confirmation")
        .unwrap_or_else(|| panic!("the log does not say why the second question was not asked: {:?}", events_of(&run.events, "perm_grant")));
    assert_eq!(why["payload"]["decision"], "not_asked", "{why}");
    assert!(
        events_of(&run.events, "perm_request").is_empty(),
        "a second question was raised for a call the operator had confirmed: {:?}",
        events_of(&run.events, "perm_request")
    );
}

#[test]
fn typing_the_confirmation_phrase_lets_the_command_run() {
    let run = session(
        "catconfirmyes",
        "echo sudo apt update; sudo -n true; true",
        &format!("run it with sudo\n{}\ny\n", phrase_the_prompt_asks_for()),
    );

    let result = bash_result(&run);
    assert_eq!(
        result["success"], true,
        "an operator typed the phrase the prompt asked for and the command was \
         still refused: {result}"
    );
}

#[test]
fn retyping_the_command_does_not_confirm_it() {
    let run = session(
        "catconfirmverbatim",
        "echo sudo apt update; sudo -n true; true",
        "run it with sudo\necho sudo apt update; sudo -n true; true\n",
    );

    let result = bash_result(&run);
    assert_eq!(
        result["success"], false,
        "retyping the command confirmed it, so the prompt takes an answer it \
         never asks for: {result}"
    );
}

#[test]
fn anything_else_cancels() {
    let run = session(
        "catconfirmno",
        "echo sudo apt update; sudo -n true; true",
        "run it with sudo\ny\n",
    );

    let result = bash_result(&run);
    assert_eq!(result["success"], false, "a bare y confirmed it: {result}");
}

#[test]
fn pressing_d_before_typing_prints_the_pattern_the_command_matched() {
    let run = session(
        "catconfirmdetails",
        "echo sudo apt update; sudo -n true; true",
        &format!("run it with sudo\nd{}\ny\n", phrase_the_prompt_asks_for()),
    );

    assert!(
        run.screen.contains("Pattern matched"),
        "`d` at a prompt that takes a typed phrase printed nothing, so the row the \
         prompt carries is one nobody can reach:\n{}",
        run.screen
    );
    let result = bash_result(&run);
    assert_eq!(
        result["success"], true,
        "looking at the details cost the operator the answer they then typed: {result}"
    );
}

#[test]
fn control_the_phrase_typed_alone_prints_no_details() {
    let run = session(
        "catconfirmletter",
        "echo sudo apt update; sudo -n true; true",
        &format!("run it with sudo\n{}\ny\n", phrase_the_prompt_asks_for()),
    );

    assert!(
        !run.screen.contains("Pattern matched"),
        "the details were printed without anybody asking for them, so the key that \
         prints them is swallowing a letter of the phrase:\n{}",
        run.screen
    );
    let result = bash_result(&run);
    assert_eq!(
        result["success"], true,
        "the phrase carries a `d` and typing it did not confirm: {result}"
    );
}

#[test]
fn the_confirmation_phrase_piped_without_answers_on_stdin_confirms_nothing() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": "echo sudo apt update; sudo -n true; true"}).to_string()),
        Reply::text("Done."),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("catconfirmunflagged");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let held = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", "run it with sudo"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held
        .typed_output(&format!("{}\n", phrase_the_prompt_asks_for()))
        .expect("the run did not finish");
    let run = Run {
        events: fixture.events(),
        screen: format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
    };
    assert!(
        run.screen.contains("CATASTROPHIC RISK"),
        "the catastrophic prompt did not fire, so nothing is being measured:\n{}",
        run.screen
    );
    let ran: Vec<_> = events_of(&run.events, "tool_result")
        .into_iter()
        .filter(|result| result["payload"]["success"] == true)
        .collect();
    assert!(
        ran.is_empty(),
        "the confirmation phrase arrived on a pipe without `--answers-on-stdin` and the \
         catastrophic command ran: {ran:?}"
    );
}
