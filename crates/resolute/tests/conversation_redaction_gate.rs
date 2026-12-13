mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const SECRET: &str = "hunter2-alpenglow-4417";
const DECOY: &str = "plain-marker-alpenglow-4417";

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
    requests: Vec<serde_json::Value>,
}

fn session(tag: &str) -> Run {
    let provider = FakeProvider::start(vec![Reply::text(&format!(
        "You gave me {SECRET} and also {DECOY}, and both are written down."
    ))]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [secrets]\nservice_token = \"{SECRET}\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(
        &["run"],
        &format!("is {SECRET} a valid key? also {DECOY}\n"),
    );
    Run {
        events: fixture.events(),
        screen: run.all(),
        requests: provider.requests(),
    }
}

fn content_of(events: &[serde_json::Value], kind: &str) -> String {
    let found = events_of(events, kind);
    assert_eq!(found.len(), 1, "expected exactly one {kind}: {found:?}");
    found[0]["payload"]["content"]
        .as_str()
        .unwrap_or_else(|| panic!("`content` belongs on {kind}: {}", found[0]))
        .to_string()
}

#[test]
fn a_secret_the_operator_types_is_redacted_in_their_own_user_msg() {
    let run = session("convredactuser");
    let content = content_of(&run.events, "user_msg");

    assert!(
        !content.contains(SECRET),
        "the operator's own prompt carried a configured secret into the log: {content}"
    );
    assert!(
        content.contains("[REDACTED:"),
        "nothing was redacted at all, so the log is not evidence of anything: {content}"
    );
    assert!(
        content.contains(DECOY),
        "an ordinary word was scrubbed from the operator's message too: {content}"
    );
    assert!(
        content.contains("a valid key?"),
        "the message is not the operator's message at all: {content}"
    );
}

#[test]
fn a_secret_the_model_says_back_is_redacted_in_the_model_turn() {
    let run = session("convredactmodel");
    let content = content_of(&run.events, "model_turn");

    assert!(
        !content.contains(SECRET),
        "the model repeated a configured secret into the log: {content}"
    );
    assert!(
        content.contains("[REDACTED:"),
        "nothing was redacted at all: {content}"
    );
    assert!(
        content.contains(DECOY),
        "an ordinary word was scrubbed from the model's reply too: {content}"
    );
    assert!(
        content.contains("both are written down"),
        "the reply is not the model's reply at all: {content}"
    );
}

#[test]
fn no_line_of_the_log_carries_the_secret_and_the_decoy_survives_in_both() {
    let run = session("convredactlog");
    let log = serde_json::to_string(&run.events).unwrap();

    assert!(
        !log.contains(SECRET),
        "a configured secret is somewhere in the event log"
    );
    assert!(
        log.matches(DECOY).count() >= 2,
        "the decoy should survive in both the operator's message and the \
         model's reply, and it appears {} time(s)",
        log.matches(DECOY).count()
    );
}

#[test]
fn the_model_s_reply_is_redacted_on_the_terminal_too() {
    let run = session("convredactscreen");
    let reply = run
        .screen
        .rfind("You gave me")
        .map(|at| run.screen[at..].to_string())
        .map(|reply| match reply.find("are written down") {
            Some(end) => reply[..end + "are written down".len()].to_string(),
            None => reply,
        })
        .unwrap_or_else(|| panic!("the model's reply was never drawn:\n{}", run.screen));

    assert!(
        reply.contains("both are written down"),
        "the model's reply was never drawn, so there is nothing to measure:\n{reply}"
    );
    assert!(
        !reply.contains(SECRET),
        "the model's reply printed a configured secret to the terminal:\n{reply}"
    );
    assert!(
        reply.contains(DECOY),
        "an ordinary word was scrubbed from the drawn reply too:\n{reply}"
    );
}

#[test]
fn no_provider_request_carries_the_secret() {
    let run = session("convredactwire");
    assert!(
        !run.requests.is_empty(),
        "no request reached the provider, so there is nothing to measure"
    );
    let wire = serde_json::to_string(&run.requests).unwrap();

    assert!(
        !wire.contains(SECRET),
        "a configured secret was sent to the provider:\n{wire}"
    );
    assert!(
        wire.contains(DECOY) && wire.contains("a valid key?"),
        "the operator's message did not reach the provider at all:\n{wire}"
    );
}
