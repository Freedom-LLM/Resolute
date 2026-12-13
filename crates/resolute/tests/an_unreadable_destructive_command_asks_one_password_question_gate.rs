mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

use resolute::sandbox::catastrophic::{OPERATOR_RESPONSE, OVERRIDE_EVENT, UNREADABLE_AUTHORITY, UNREADABLE_PROGRAM, UNREAD_DESTRUCTIVE};

const COMMAND: &str = "xargs rm -rf < list.txt";
const PASSWORD: &str = "harbor lantern seventy";

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
    kept: bool,
}

fn session(tag: &str, extra_config: &str, password: Option<&str>, script: &str) -> Run {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": COMMAND}).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n{extra_config}",
        provider.base_url(),
    ));
    if let Some(password) = password {
        resolute::daemon::credentials::set_the_password(&fixture.home(), password).unwrap();
    }
    std::fs::write(fixture.project().join("victim.txt"), "kept bytes").unwrap();
    std::fs::write(fixture.project().join("list.txt"), "victim.txt\n").unwrap();
    let run = fixture.cli_stdin(&["run"], script);
    Run {
        events: fixture.events(),
        screen: run.all(),
        kept: fixture.project().join("victim.txt").exists(),
    }
}

fn answered<'a>(run: &'a Run, patterns: &[&str]) -> Vec<&'a serde_json::Value> {
    events_of(&run.events, OVERRIDE_EVENT).into_iter()
        .filter(|event| event["payload"]["command"] == COMMAND && patterns.iter().any(|pattern| event["payload"]["pattern_matched"] == *pattern))
        .collect()
}

fn refused(run: &Run) -> bool {
    events_of(&run.events, "tool_result").iter().any(|event| event["payload"]["tool"] == "Bash" && event["payload"]["success"] == false)
}

#[test]
fn the_direct_terminal_asks_the_user_password_once_and_its_answer_runs_the_command() {
    let run = session("onepasswordterminal", "", Some(PASSWORD), &format!("delete the listed files\n{PASSWORD}\n"));
    assert!(answered(&run, &[UNREADABLE_PROGRAM]).is_empty(), "the typed-phrase question was asked before the password question: {:#?}\n{}", run.events, run.screen);
    let password = answered(&run, &[UNREAD_DESTRUCTIVE, UNREADABLE_AUTHORITY]);
    assert_eq!(password.len(), 1, "the terminal did not ask exactly one password question: {:#?}\n{}", run.events, run.screen);
    assert_eq!(password[0]["payload"][OPERATOR_RESPONSE], "yes", "the one password answer was not taken: {:#?}\n{}", run.events, run.screen);
    assert!(!run.kept, "the command did not run after its one password answer: {}", run.screen);
}

#[test]
fn with_no_user_password_set_the_one_question_refuses_and_nothing_runs() {
    let run = session("onepasswordunset", "", None, &format!("delete the listed files\n{PASSWORD}\n"));
    assert!(answered(&run, &[UNREADABLE_PROGRAM]).is_empty(), "the typed-phrase question was asked before the password question: {:#?}\n{}", run.events, run.screen);
    let started = events_of(&run.events, "tool_start").iter().any(|event| event["payload"]["tool"] == "Bash");
    assert!(run.kept && !started, "a command that needs the user password ran with no user password set: {:#?}\n{}", run.events, run.screen);
    assert!(run.screen.contains(resolute::daemon::credentials::NOT_SET.split(". ").next().unwrap()), "the one question did not reach the user password, which is not set: {:#?}\n{}", run.events, run.screen);
    assert!(answered(&run, &[UNREAD_DESTRUCTIVE, UNREADABLE_AUTHORITY]).iter().all(|event| event["payload"][OPERATOR_RESPONSE] != "yes"), "a password question was approved with no user password set: {:#?}", run.events);
}

#[test]
fn under_rebel_a_blocked_unreadable_program_is_refused_without_any_question() {
    let run = session("onepasswordblocked", "\n[rebel.overrides]\nunreadable_program = \"blocked\"\n", Some(PASSWORD), &format!("/rebel\nREBEL\ndelete the listed files\n{PASSWORD}\n"));
    assert!(run.kept && refused(&run), "a blocked unreadable program ran, or was not refused: {:#?}\n{}", run.events, run.screen);
    assert!(answered(&run, &[UNREAD_DESTRUCTIVE, UNREADABLE_AUTHORITY, UNREADABLE_PROGRAM]).iter().all(|event| event["payload"].get(OPERATOR_RESPONSE).is_none()), "a refusal under Rebel became a question: {:#?}\n{}", run.events, run.screen);
}
