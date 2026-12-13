mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

use resolute::sandbox::catastrophic::{OPERATOR_RESPONSE, OVERRIDE_EVENT};

const HOME_DELETE: &str = "echo rm -rf ~";
const SHUTDOWN_HELP: &str = "shutdown --help";
const SUDO: &str = "echo sudo apt update; sudo -n true; true";

const SECRET: &str = "alpenglow-rookery-5520";

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
}

fn session(tag: &str, command: &str, extra_config: &str, script: &str) -> Run {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n{extra_config}",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run"], script);
    Run {
        events: fixture.events(),
        screen: run.all(),
    }
}

fn overrides(events: &[serde_json::Value]) -> Vec<&serde_json::Value> {
    events_of(events, OVERRIDE_EVENT)
}

fn only_override<'a>(run: &'a Run, what: &str) -> &'a serde_json::Value {
    let found = overrides(&run.events);
    assert_eq!(
        found.len(),
        1,
        "{what}: expected exactly one {OVERRIDE_EVENT}, got {}. Screen:\n{}",
        found.len(),
        run.screen
    );
    &found[0]["payload"]
}

#[test]
fn a_rebel_bypass_is_not_recorded_as_an_operator_saying_yes() {
    let run = session(
        "catroutebypass",
        SHUTDOWN_HELP,
        "",
        "/rebel\nREBEL\nshut the machine down\n",
    );

    let payload = only_override(&run, "the rebel bypass");
    assert_eq!(
        payload["command"], SHUTDOWN_HELP,
        "the record does not name the command that fired: {payload}"
    );
    assert_eq!(
        payload["pattern_matched"], "Shutdown/reboot",
        "the record does not name the pattern that matched: {payload}"
    );
    assert_eq!(
        payload["route"], "rebel_bypass",
        "a command that reached the door on the Rebel bypass must say so, \
         because nobody was asked: {payload}"
    );
    assert!(
        payload.get(OPERATOR_RESPONSE).is_none(),
        "the log records an operator response on a path that prompts nobody: {payload}"
    );
}

#[test]
fn a_confirmed_type_back_records_the_answer_the_operator_gave() {
    let run = session(
        "catrouteconfirm",
        SHUTDOWN_HELP,
        "\n[rebel.overrides]\nshutdown_reboot = \"confirm\"\n",
        &format!("/rebel\nREBEL\nshut the machine down\nI{}\n", &resolute::sandbox::catastrophic::CONFIRM_PHRASE[1..]),
    );

    let payload = only_override(&run, "the confirmed type-back");
    assert_eq!(
        payload["route"], "type_back",
        "a prompted command must record that it was prompted: {payload}"
    );
    assert_eq!(
        payload[OPERATOR_RESPONSE], "yes",
        "the operator confirmed and the log does not say so: {payload}"
    );
}

#[test]
fn a_refused_type_back_records_the_refusal() {
    let run = session(
        "catroutedeny",
        SHUTDOWN_HELP,
        "\n[rebel.overrides]\nshutdown_reboot = \"confirm\"\n",
        "/rebel\nREBEL\nshut the machine down\nno\n",
    );

    let payload = only_override(&run, "the refused type-back");
    assert_eq!(payload["route"], "type_back", "{payload}");
    assert_eq!(
        payload[OPERATOR_RESPONSE], "no",
        "the operator refused and the log does not say so: {payload}"
    );
}

#[test]
fn the_force_prompt_tier_records_the_confirmation_it_asked_for() {
    let run = session(
        "catrouteforce",
        SUDO,
        "",
        "run it with sudo\nI understand\n",
    );

    let payload = only_override(&run, "the force-prompt confirmation");
    assert_eq!(payload["route"], "type_back", "{payload}");
    assert_eq!(
        payload[OPERATOR_RESPONSE], "yes",
        "an operator typed the confirmation phrase and nothing recorded it: {payload}"
    );
    assert_eq!(
        payload["command"], SUDO,
        "the record does not name the command that fired: {payload}"
    );
    assert_eq!(
        payload["pattern_matched"], "Sudo",
        "the record does not name the pattern that matched: {payload}"
    );
}

#[test]
fn a_blocked_command_records_no_override_at_all() {
    let run = session(
        "catrouteblocked",
        HOME_DELETE,
        "",
        "delete the home directory\n",
    );

    assert!(
        run.screen.contains("CATASTROPHIC COMMAND BLOCKED"),
        "the command was not hard-blocked, so nothing is being measured:\n{}",
        run.screen
    );
    assert!(
        overrides(&run.events).is_empty(),
        "a command that was refused outright recorded an override. Screen:\n{}",
        run.screen
    );
}

#[test]
fn a_confirmed_command_carrying_a_secret_is_still_recorded() {
    let run = session(
        "catroutesecret",
        &format!("echo sudo {SECRET}; sudo -n true; true"),
        &format!("\n[secrets]\nservice_token = \"{SECRET}\"\n"),
        "run it with sudo\nI understand\n",
    );

    let payload = only_override(&run, "the confirmation of a command holding a secret");
    assert_eq!(
        payload[OPERATOR_RESPONSE], "yes",
        "the confirmation was lost because the command held a secret: {payload}"
    );
    let command = payload["command"].as_str().unwrap_or_default();
    assert!(
        !command.contains(SECRET),
        "the override record published a configured secret: {payload}"
    );
    assert!(
        command.starts_with("echo sudo "),
        "the command was redacted past recognition: {payload}"
    );
    let log = serde_json::to_string(&run.events).unwrap();
    assert!(
        !log.contains(SECRET),
        "a configured secret reached the session log"
    );
}
