#[path = "common/reads.rs"]
mod reads;

const CARD: &str = "dashboard/src/components/ToolCall.tsx";
const CANVAS: &str = "dashboard/src/components/Canvas.tsx";
const STYLES: &str = "dashboard/src/styles.css";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

#[test]
fn a_call_a_prompt_is_open_on_is_not_called_working() {
    let card = read(CARD);
    assert!(
        card.contains("waiting: 'Waiting for you'"),
        "the card has no word for a call that is waiting on the operator, so it says \
         the same thing whether the tool is running or the page is asking a question \
         about it"
    );
    assert!(
        card.contains("working: 'Working'"),
        "the card has no word for a call that is running, so this walk is \
         aimed at a distinction it does not draw"
    );
    assert!(
        card.contains("waiting: 'dot dot--running'")
            && card.contains("working: 'dot dot--running dot--pulse'"),
        "a call waiting on the operator is shown with the same mark as one that is \
         running, so the two read alike at a glance even where the words differ"
    );
}

#[test]
fn the_card_takes_its_waiting_state_from_the_question_on_the_page() {
    let canvas = read(CANVAS);
    assert!(
        canvas.contains("toolCallOf(ask) === turn.tool.id"),
        "the card is not told which call the question on the page is about, so it \
         either says nothing is waiting or says every call is"
    );
    assert!(
        canvas.contains("state: 'waiting'"),
        "nothing puts a card into the waiting state"
    );
    assert_eq!(
        canvas.matches("state: 'waiting'").count(),
        1,
        "a card is put into the waiting state from more than one place, so one of \
         them can hold it there after the question is answered"
    );
    assert!(
        !canvas.contains("setMessages") || canvas.contains("{ ...turn.tool, state: 'waiting' }"),
        "the waiting state is stored on the turn rather than read off the question \
         that is open, so a card can stay waiting after the operator has answered"
    );
}

#[test]
fn a_call_that_is_waiting_shows_no_result_yet() {
    let card = read(CARD);
    let guard = card
        .split("? null : (")
        .next()
        .and_then(|before| before.rsplit('{').next())
        .unwrap_or("");
    for state in ["'working'", "'waiting'", "'queued'"] {
        assert!(
            guard.contains(state),
            "a call in state {state} is shown with a result heading over an empty block, \
             so the card claims it has an answer it has not been given: {guard}"
        );
    }
}

#[test]
fn the_word_the_card_shows_is_one_the_page_has_a_style_for() {
    let styles = read(STYLES);
    for modifier in [
        ".tool__state--working",
        ".tool__state--waiting",
        ".tool__state--done",
        ".tool__state--error",
    ] {
        assert!(
            styles.contains(modifier),
            "`{modifier}` is put on an element and the page has no style for it, so \
             that state is shown in whatever color the one before it happened to use"
        );
    }
}
