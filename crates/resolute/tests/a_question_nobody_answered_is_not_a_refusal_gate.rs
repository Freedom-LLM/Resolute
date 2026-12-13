#[path = "common/reads.rs"]
mod reads;

use resolute::cli::run::PromptAnswer;
use resolute::sandbox::grants::{
    DENIED_TO_THE_AGENT, PERMISSION_DENIED_ERROR, PERMISSION_UNANSWERED_ERROR,
    UNANSWERED_TO_THE_AGENT,
};

const TURN: &str = "crates/resolute/src/session/turn.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

#[test]
fn a_question_nobody_answered_is_recorded_as_unanswered() {
    assert_eq!(
        resolute::session::turn::refusal_for(None),
        (PERMISSION_UNANSWERED_ERROR, UNANSWERED_TO_THE_AGENT),
        "a call the operator never decided is written down as one they refused, so \
         the record of the session claims a person made a decision nobody made"
    );
    for answered in [
        PromptAnswer::Deny,
        PromptAnswer::Once,
        PromptAnswer::Session,
        PromptAnswer::Details,
    ] {
        assert_eq!(
            resolute::session::turn::refusal_for(Some(answered)),
            (PERMISSION_DENIED_ERROR, DENIED_TO_THE_AGENT),
            "an answer the operator gave is written down as nobody having answered, \
             so a refusal a person chose reads as the session giving up"
        );
    }
}

#[test]
fn the_two_outcomes_are_told_apart_by_what_the_log_carries() {
    assert_ne!(
        PERMISSION_UNANSWERED_ERROR, PERMISSION_DENIED_ERROR,
        "both outcomes are written under one token, so nothing reading the log can \
         tell a decision from a question that lapsed"
    );
    assert!(
        !UNANSWERED_TO_THE_AGENT.contains("person"),
        "the words given to the model for a question nobody answered credit a \
         person with the outcome: {UNANSWERED_TO_THE_AGENT}"
    );
    assert!(
        UNANSWERED_TO_THE_AGENT.contains("nobody answered"),
        "the words given to the model for a question nobody answered do not say so: \
         {UNANSWERED_TO_THE_AGENT}"
    );
    assert!(
        DENIED_TO_THE_AGENT.contains("person's decision"),
        "the words given to the model for a refusal do not say a person chose it, \
         so this walk is aimed at a distinction the copy does not draw"
    );
}

#[test]
fn the_state_a_withdrawn_question_leaves_behind_is_not_answered() {
    let turn = reads::must_read(&repository_root().join(TURN));
    assert!(
        turn.contains("Reason::PermissionWithdrawn"),
        "`{TURN}` records one reason for both outcomes, so the session's own state \
         log says a question was answered when it was withdrawn"
    );
    let places: Vec<usize> = turn
        .match_indices("Reason::PermissionGranted")
        .chain(turn.match_indices("Reason::UserResponded"))
        .map(|(at, _)| at)
        .collect();
    assert!(
        !places.is_empty(),
        "the session records no answered question"
    );
    for at in places {
        let window = &turn[at.saturating_sub(400)..at];
        assert!(
            window.contains("Outcome::Decided") || window.contains("Some(") || window.contains("Ok((Ok("),
            "`{TURN}` records an answered question without asking whether the question \
             was decided:\n{window}"
        );
    }
}

#[test]
fn no_refusal_names_the_denial_token_without_asking_who_answered() {
    let turn = reads::must_read(&repository_root().join(TURN));
    assert_eq!(
        turn.matches("PERMISSION_DENIED_ERROR").count(),
        1,
        "a refusal path names the denial token directly instead of asking which \
         outcome it is reporting, so that path cannot tell the two apart"
    );
    assert_eq!(
        turn.matches("DENIED_TO_THE_AGENT").count(),
        1,
        "a refusal path names the denial words directly instead of asking which \
         outcome it is reporting, so that path cannot tell the two apart"
    );
}
