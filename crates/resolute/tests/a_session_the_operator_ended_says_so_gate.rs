#[path = "common/reads.rs"]
mod reads;

use resolute::sandbox::kill::Trigger;
use resolute::session::state::{Reason, State};

const FINISH: &str = "crates/resolute/src/cli/agent.rs";
const WAKE: &str = "crates/resolute/src/agents/wake.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

#[test]
fn ending_a_session_is_written_down_as_the_operator_ending_it() {
    assert_eq!(
        Trigger::OperatorEnd.transition_reason().as_str(),
        Reason::OperatorEnd.as_str(),
        "the reason an ended session carries is not one the declared vocabulary \
         holds, so nothing reading a session log can resolve it"
    );
    assert_ne!(
        Trigger::OperatorEnd.transition_reason().as_str(),
        Reason::TaskComplete.as_str(),
        "a session the operator stopped is written down as one that finished the \
         work it was given, so the record cannot tell a task that completed from a \
         task somebody interrupted"
    );
    assert_eq!(
        Trigger::OperatorEnd.final_state(),
        State::Completed,
        "a session the operator ended is written down as one something killed"
    );
}

#[test]
fn ending_a_session_and_killing_one_are_two_reasons() {
    let reasons = [
        Trigger::OperatorEnd.transition_reason().as_str(),
        Trigger::OperatorKill.transition_reason().as_str(),
    ];
    assert_eq!(
        reasons[0], "operator_end",
        "the reason an operator's end carries changed and this walk still names the \
         old one"
    );
    assert_ne!(
        reasons[0], reasons[1],
        "an operator ending a session and an operator killing one are the same word \
         in the log"
    );
    for reason in reasons {
        assert!(
            Reason::parse(reason).is_some(),
            "`{reason}` is written into a session log and the declared vocabulary \
             does not carry it"
        );
    }
}

#[test]
fn the_terminal_and_the_daemon_write_down_the_same_reason() {
    let finish = reads::must_read(&repository_root().join(FINISH));
    assert!(
        finish.contains("Trigger::OperatorEnd.transition_reason()"),
        "`{FINISH}` writes its own word for a session the operator ended instead of \
         asking the one rule, so the same act is recorded differently depending on \
         whether it came from the terminal or from the daemon"
    );
}

#[test]
fn a_task_that_finished_still_says_so() {
    let wake = reads::must_read(&repository_root().join(WAKE));
    assert!(
        wake.contains("Reason::TaskComplete"),
        "nothing records a task that finished any more, so the distinction this \
         gate holds has nothing on the other side of it"
    );
    assert_eq!(
        Reason::TaskComplete.as_str(),
        "task_complete",
        "the word for a task that finished changed and the walk above still names \
         the old one"
    );
}
