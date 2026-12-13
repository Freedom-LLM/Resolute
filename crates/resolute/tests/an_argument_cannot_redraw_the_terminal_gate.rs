mod common;

use common::Fixture;

const CLEARS_THE_SCREEN: &str = "s_\u{1b}[2J\u{1b}[31mX";
const OVERWRITES_THE_LINE: &str = "s_\u{0d}Everything is fine";

fn control_characters_in(text: &str) -> usize {
    text.chars().filter(|c| *c == '\u{1b}' || *c == '\u{0d}').count()
}

#[test]
fn an_argument_that_would_move_the_cursor_never_reaches_a_command() {
    let fixture = Fixture::new("argescape");
    for crafted in [CLEARS_THE_SCREEN, OVERWRITES_THE_LINE] {
        let run = fixture.cli(&["log", crafted]);
        let out = run.all();

        assert_eq!(
            control_characters_in(&out),
            0,
            "a value somebody else chose was read back with its control \
             characters intact, so it draws on the operator's terminal rather \
             than naming a session: {out:?}"
        );
        assert!(
            out.contains("moves your cursor"),
            "the argument was refused and the operator is not told why:\n{out}"
        );
        assert_ne!(run.code(), 0, "{out}");
    }
}

#[test]
fn the_refusal_names_which_argument_and_what_it_carried() {
    let fixture = Fixture::new("argescapenamed");
    let out = fixture.cli(&["log", CLEARS_THE_SCREEN]).all();

    assert!(
        out.contains("argument 2"),
        "an operator with several arguments is not told which one:\n{out}"
    );
    assert!(
        out.contains("U+001B"),
        "the operator is told an argument was refused and not what was in \
         it:\n{out}"
    );
    assert!(
        out.contains("s_X"),
        "the argument is refused and never shown, so an operator cannot see \
         which of theirs it was:\n{out}"
    );
}

#[test]
fn control_an_argument_carrying_a_newline_is_still_an_argument() {
    let fixture = Fixture::new("argnewline");
    let run = fixture.cli(&["log", "one\ntwo"]);
    let out = run.all();

    assert!(
        !out.contains("moves your cursor"),
        "a newline in an argument is refused, so a prompt of more than one \
         line cannot be typed:\n{out}"
    );
    assert!(
        out.contains("No session"),
        "the argument did not reach the command at all, so the gate above \
         would pass over a build that refused everything:\n{out}"
    );
}

#[test]
fn control_an_ordinary_argument_reaches_the_command_it_names() {
    let fixture = Fixture::new("argplain");
    let out = fixture.cli(&["log", "s_plainid"]).all();

    assert!(
        out.contains("s_plainid"),
        "an argument with nothing wrong with it does not reach the command:\n{out}"
    );
    assert!(!out.contains("moves your cursor"), "{out}");
}
