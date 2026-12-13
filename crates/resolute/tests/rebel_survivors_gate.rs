mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const SECRET: &str = "alpenglow-rookery-5520";
const DECOY: &str = "plain-marker-cinnabar-7391";

fn command() -> String {
    serde_json::json!({"command": "mkdir scratchdir && cat private-output"}).to_string()
}

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
    log_text: String,
}

fn session(tag: &str, script: &str) -> Run {
    let provider = FakeProvider::start(vec![Reply::tool("Bash", &command()), Reply::text("Done.")]);
    let fixture = Fixture::new(tag);
    resolute::storage::atomic::write_replace(&fixture.project().join("private-output"), format!("{SECRET} {DECOY}\n").as_bytes(), resolute::storage::perms::Policy::new(0o600), resolute::storage::perms::Class::Data).unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [secrets]\nservice_token = \"{SECRET}\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run"], script);
    let events = fixture.events();
    Run {
        log_text: serde_json::to_string(&events).unwrap(),
        events,
        screen: run.all(),
    }
}

fn bypass_flagged(events: &[serde_json::Value], kind: &str) -> Vec<bool> {
    events_of(events, kind)
        .iter()
        .map(|e| e[resolute::sandbox::rebel::BYPASS_FLAG] == serde_json::Value::Bool(true))
        .collect()
}

#[test]
fn without_rebel_the_same_command_prompts_and_carries_no_flag() {
    let run = session("rebelcontrol", "do the thing\n");

    assert!(
        run.screen.contains("PERMISSION REQUIRED"),
        "the control command must be one an ordinary session asks about, or \
         'Rebel Mode suppressed the prompt' measures nothing:\n{}",
        run.screen
    );
    assert_eq!(
        bypass_flagged(&run.events, "tool_call"),
        vec![false],
        "an ordinary session flagged a tool_call as a Rebel bypass"
    );
    assert!(
        !run.log_text.contains(resolute::sandbox::rebel::BYPASS_FLAG),
        "the flag name appears in an ordinary session's log at all"
    );
}

#[test]
fn rebel_activates_from_the_operators_own_keystrokes_and_suspends_the_prompt() {
    let run = session("rebelon", "/rebel\nREBEL\ndo the thing\n");

    assert!(
        run.screen.contains("REBEL MODE"),
        "Rebel Mode's activation warning was not drawn:\n{}",
        run.screen
    );
    assert!(
        resolute::sandbox::rebel::CONFIRMATIONS
            .iter()
            .any(|c| run.screen.contains(c)),
        "the type-back did not activate the mode:\n{}",
        run.screen
    );
    assert!(
        events_of(&run.events, "mode_change")
            .iter()
            .any(|e| e["payload"]["mode"] == "rebel" && e["payload"]["action"] == "activate"),
        "no mode_change recorded the activation"
    );

    assert!(
        !run.screen.contains("PERMISSION REQUIRED"),
        "Rebel Mode did not suspend the permission prompt:\n{}",
        run.screen
    );
}

#[test]
fn the_event_log_survives_rebel_mode_and_every_tool_event_is_flagged() {
    let run = session("rebellog", "/rebel\nREBEL\ndo the thing\n");

    assert!(
        !run.screen.contains("PERMISSION REQUIRED"),
        "the session prompted, so it was not running under Rebel Mode:\n{}",
        run.screen
    );

    assert_eq!(
        bypass_flagged(&run.events, "tool_call"),
        vec![true],
        "a tool call executed under Rebel Mode is not flagged in the log"
    );
    assert_eq!(
        bypass_flagged(&run.events, "tool_result"),
        vec![true],
        "a tool result produced under Rebel Mode is not flagged in the log"
    );

    let calls = events_of(&run.events, "tool_call");
    assert!(
        calls[0]["payload"]["args"]["command"]
            .as_str()
            .is_some_and(|c| c.contains("mkdir scratchdir")),
        "the bypassed command is not in its own event: {}",
        calls[0]
    );
}

#[test]
fn rebel_show_names_both_survivors_before_anyone_types_the_word() {
    let fixture = Fixture::new("rebelshow");
    fixture.write_config("[model]\nid = \"test/model\"\n");
    let screen = fixture.cli(&["rebel", "show"]).all();

    assert!(
        !resolute::sandbox::rebel::NEVER_SUSPENDED.is_empty()
            && !resolute::sandbox::rebel::SUSPENDED.is_empty(),
        "one of the lists `rebel show` is held to is empty, so its half is never checked"
    );
    for subsystem in resolute::sandbox::rebel::NEVER_SUSPENDED {
        assert!(
            screen.contains(subsystem),
            "`resolute rebel show` does not say that `{subsystem}` survives:\n{screen}"
        );
    }
    for layer in resolute::sandbox::rebel::SUSPENDED {
        assert!(
            screen.contains(layer),
            "`resolute rebel show` does not say `{layer}` is suspended:\n{screen}"
        );
    }
    assert!(
        screen.contains(resolute::sandbox::rebel::BYPASS_FLAG),
        "nothing tells the operator what to search the log for:\n{screen}"
    );
}

#[test]
fn secret_redaction_survives_rebel_mode() {
    let run = session("rebelredact", "/rebel\nREBEL\ndo the thing\n");

    assert!(
        !run.screen.contains("PERMISSION REQUIRED"),
        "the session prompted, so it was not running under Rebel Mode:\n{}",
        run.screen
    );
    let results = events_of(&run.events, "tool_result");
    assert_eq!(results.len(), 1, "the tool did not run under Rebel Mode");
    assert!(
        results[0]["payload"]["success"] == serde_json::Value::Bool(true),
        "the bypassed command did not execute, so its output carries nothing: {}",
        results[0]
    );

    assert!(
        !run.log_text.contains(SECRET),
        "a configured secret reached the log under Rebel Mode"
    );
    assert!(
        !run.screen.contains(SECRET),
        "a configured secret reached the screen under Rebel Mode:\n{}",
        run.screen
    );

    assert!(
        run.log_text.contains(DECOY),
        "an ordinary word was scrubbed too, so the redaction above is not \
         evidence that anything was read: {}",
        run.log_text
    );
    assert!(
        serde_json::to_string(&results[0]).unwrap().contains(DECOY),
        "the executed command's output is not in its own result event: {}",
        results[0]
    );
}
