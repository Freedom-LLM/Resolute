mod common;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use common::{FakeProvider, Fixture, Reply};

const TURN: &str = "crates/resolute/src/session/turn.rs";
const AGENT: &str = "crates/resolute/src/cli/agent.rs";
const LIVE: &str = "crates/resolute/src/session/live.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    source::strip_test_blocks(&reads::must_read(&repository_root().join(rel)))
}

fn body_of(source: &str, signature: &str) -> String {
    let at = source
        .find(signature)
        .unwrap_or_else(|| panic!("`{signature}` is nowhere in this file"));
    let tail = &source[at..];
    let open = tail
        .find('{')
        .unwrap_or_else(|| panic!("`{signature}` opens no body"));
    let mut depth = 0usize;
    for (offset, byte) in tail[open..].char_indices() {
        match byte {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[open..open + offset + 1].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{signature}` never closes")
}

fn a_provider_that_only_fails(tag: &str, status: u16) -> (Fixture, common::Run) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::failure(status, "{\"error\": {\"message\": \"the provider refused\"}}"),
        Reply::failure(status, "{\"error\": {\"message\": \"the provider refused\"}}"),
        Reply::failure(status, "{\"error\": {\"message\": \"the provider refused\"}}"),
        Reply::failure(status, "{\"error\": {\"message\": \"the provider refused\"}}"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli(&["run", "say something"]);
    (fixture, run)
}

#[test]
fn a_run_whose_turn_never_reached_the_provider_exits_non_zero() {
    let (_fixture, run) = a_provider_that_only_fails("exit", 500);
    assert_ne!(
        run.code(),
        0,
        "the turn produced no answer and the command reported success, so a script \
         wrapping this cannot tell a turn that answered from one that never reached \
         the provider:\n{}",
        run.all()
    );
}

#[test]
fn what_the_provider_said_is_in_the_log_and_not_only_on_the_screen() {
    let (fixture, run) = a_provider_that_only_fails("recorded", 500);
    let events = fixture.events();
    let error = events
        .iter()
        .find(|event| event["type"] == serde_json::json!("error"))
        .unwrap_or_else(|| {
            panic!(
                "a turn that failed left no error event, so the only account of it is a \
                 screen an operator has already scrolled past:\n{}\n{events:#?}",
                run.all()
            )
        });
    let message = error["payload"]["message"].as_str().unwrap_or_default();
    assert!(
        !message.is_empty(),
        "the error event carries no message: {error:#?}"
    );
    assert_eq!(
        error["payload"]["source"],
        serde_json::json!("model"),
        "the error is not attributed to the gateway, so a reader cannot tell a model \
         failure from any other: {error:#?}"
    );
}

#[test]
fn a_session_whose_turn_failed_can_still_be_read_and_resumed() {
    let (fixture, _run) = a_provider_that_only_fails("resumable", 500);
    let events = fixture.events();
    let last = events
        .iter()
        .rev()
        .find(|event| event["type"] == serde_json::json!("session_state_change"))
        .expect("a session records how it ended");
    let state = last["payload"]["to_state"].as_str().unwrap_or_default();
    assert_ne!(
        state, "failed",
        "a turn that failed left the session in a terminal state, so an operator who \
         fixes the provider and runs `resolute resume` is told the session is over"
    );
}

#[test]
fn control_a_run_that_answered_exits_zero_and_records_no_gateway_error() {
    let fixture = Fixture::new("answered");
    let provider = FakeProvider::start(vec![Reply::text("Hello.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli(&["run", "say something"]);
    assert_eq!(
        run.code(),
        0,
        "a turn that answered reported failure:\n{}",
        run.all()
    );
    assert!(
        fixture
            .events()
            .iter()
            .all(|event| event["type"] != serde_json::json!("error")),
        "a turn that answered recorded a gateway error"
    );
}

#[test]
fn every_way_a_turn_ends_on_a_provider_failure_says_so() {
    let turn = read(TURN);
    let stepped = body_of(
        &turn,
        "crate::gateway::fallback::Step::ChainExhausted if chain.is_empty()",
    );
    assert!(
        stepped.contains("record_the_turn_failed("),
        "the arm taken when the provider fails and no chain is configured ends the \
         turn without saying so anywhere but the screen:\n{stepped}"
    );
    let refused = body_of(&turn, "crate::gateway::fallback::Step::StopOnRefusal =>");
    assert!(
        refused.contains("record_the_turn_failed("),
        "a turn abandoned after repeated refusals ends without saying so anywhere but \
         the screen:\n{refused}"
    );
    for marker in [
        "session.note_the_turn_failed(crate::session::live::TurnFailure::ModelChainExhausted)",
        "session.note_the_turn_failed(crate::session::live::TurnFailure::GatewayError)",
    ] {
        assert!(
            turn.contains(marker),
            "an arm that ends a turn on a provider failure does not carry `{marker}`, \
             so the exit code cannot follow what happened"
        );
    }
}

#[test]
fn the_exit_code_reads_the_note_the_turn_left_and_typing_again_clears_it() {
    let agent = read(AGENT);
    let answered = body_of(&agent, "pub fn the_run_did_not_answer(");
    assert!(
        answered.contains("the_turn_that_failed()"),
        "what the command reports does not read what the turn recorded:\n{answered}"
    );
    let live = read(LIVE);
    let typed = body_of(&live, "pub fn turn_prompt(");
    assert!(
        typed.contains("nothing_has_failed_since()"),
        "a note that a turn failed outlives the turn, so an operator who types again \
         after a failure is told their whole run failed:\n{typed}"
    );
}
