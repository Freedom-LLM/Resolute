#[path = "common/reads.rs"]
mod reads;

use resolute::daemon::protocol::ClientMessage;
use resolute::sandbox::kill::{EndTiming, end_timing};
use resolute::session::state::State;

const MENU: &str = "dashboard/src/components/SessionMenu.tsx";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn menu() -> String {
    reads::must_read(&repository_root().join(MENU))
}

fn block(source: &str, opens: &str) -> String {
    let at = source
        .find(opens)
        .unwrap_or_else(|| panic!("`{opens}` is not in {MENU}"));
    let tail = &source[at + opens.len()..];
    let mut depth = 0i32;
    for (index, ch) in tail.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return tail[..index].to_string();
                }
            }
            _ => {}
        }
    }
    tail.to_string()
}

#[test]
fn a_session_that_is_running_is_offered_a_way_to_stop_a_tool() {
    let source = menu();
    let running = block(&source, "if (session.running) {");
    assert!(
        running.contains("'stopNow'"),
        "a running session is offered nothing that stops the tool it is in the \
         middle of, so an operator who wants it to stop now has to leave the page"
    );
    assert!(
        running.contains("'stop'"),
        "this walk is aimed at a branch that does not offer to stop the session"
    );
}

#[test]
fn stopping_a_tool_asks_first_and_sends_the_message_that_does_it() {
    let source = menu();
    let act = block(&source, "function act(key: string) {");
    assert!(
        act.contains("if (key === 'stopNow') {") && act.contains("setConfirming('stopNow')"),
        "the control that stops a running tool acts on the press rather than asking \
         first, so one mis-click ends the session and the work under it"
    );
    assert!(
        !act.contains("type: 'kill'"),
        "the control that stops a running tool sends without waiting for the answer \
         to the question it asked"
    );

    let confirmed = block(&source, "{confirming === 'stopNow' ? (");
    assert!(
        confirmed.contains("type: 'kill'") && confirmed.contains("force: false"),
        "answering the question does not send what stops the tool, so the operator \
         confirms and nothing happens"
    );
    assert!(
        confirmed.contains("session_id: session.id"),
        "the message names no session, so it stops nothing or stops another one"
    );
}

#[test]
fn the_message_the_page_sends_to_stop_a_tool_is_one_the_daemon_reads() {
    let sent = serde_json::json!({
        "type": "kill",
        "session_id": "s_abcdef01",
        "force": false,
    });
    assert_eq!(
        ClientMessage::parse(&sent.to_string()),
        Ok(ClientMessage::Kill {
            session_id: "s_abcdef01".into(),
            force: false,
            reason: None,
        }),
        "the page asks to stop a running tool with a message the daemon does not \
         read, so the press is answered with an error"
    );
}

#[test]
fn the_page_says_a_plain_stop_waits_using_the_word_the_daemon_answers_with() {
    assert_eq!(
        end_timing(State::Running).as_str(),
        "at_next_turn_boundary",
        "this walk holds the page against a word the daemon does not use"
    );
    assert_eq!(end_timing(State::WaitingUserInput), EndTiming::Immediate);

    let source = menu();
    let act = block(&source, "function act(key: string) {");
    let stop = block(&act, "if (key === 'stop') {");
    assert!(
        stop.contains("closing") && stop.contains(end_timing(State::Running).as_str()),
        "the page throws away what the daemon answered about when the session will \
         stop, so an operator who stopped a session mid-tool is told nothing and \
         watches it keep working"
    );
    assert!(
        stop.contains("Stop now"),
        "the operator is told the stop waits and not what to press to stop it now"
    );
}

#[test]
fn control_a_walk_over_a_page_without_the_branch_finds_nothing() {
    let without = "function act(key: string) {\n  return\n}\n";
    let found = block(without, "function act(key: string) {");
    assert_eq!(
        found, "\n  return\n",
        "the walk reads a different span of the page than the one it reports on"
    );
    assert!(
        !found.contains("stopNow"),
        "the walk reports a control that is not there"
    );
}
