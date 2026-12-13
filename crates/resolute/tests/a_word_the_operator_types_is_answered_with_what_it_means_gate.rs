mod common;

use common::Fixture;

fn refusal(fixture: &Fixture, verb: &str) -> String {
    fixture.cli(&[verb]).all()
}

#[test]
fn a_word_the_product_has_under_another_name_is_answered_with_that_command() {
    let fixture = Fixture::new("meant-that");
    {
        let (typed, meant, instead) = ("restore", "backup restore", "export");
        let said = refusal(&fixture, typed);
        assert!(
            said.contains(&format!("resolute {meant}")),
            "`{typed}` is not answered with `{meant}`, which is the command that does \
             that thing:\n{said}"
        );
        assert!(
            !said.contains(&format!("resolute {instead}")),
            "`{typed}` is answered with `{instead}` as well, so the operator is given \
             two commands and told nothing about which:\n{said}"
        );
        assert!(
            !said.contains("resolute resume"),
            "`{typed}` is answered with `resume`, a command that continues a session \
             and has nothing to do with an archive:\n{said}"
        );
    }
}

#[test]
fn control_a_plain_misspelling_is_still_answered_by_its_neighbor() {
    let fixture = Fixture::new("meant-neighbor");
    let said = refusal(&fixture, "sessionz");
    assert!(
        said.contains("resolute sessions"),
        "a plain misspelling stopped being answered at all, so the table displaced \
         the neighbor search instead of preceding it:\n{said}"
    );
}

#[test]
fn a_subcommand_the_group_does_not_have_is_named_and_answered_with_the_command_that_lists() {
    let fixture = Fixture::new("meant-sub");
    let ran = fixture.cli(&["session", "list"]);
    let said = ran.all();
    assert!(
        said.contains("`session list` is not a command"),
        "`resolute session list` is not told the subcommand does not exist:\n{said}"
    );
    assert!(
        said.contains("resolute sessions"),
        "`resolute session list` is not pointed at `resolute sessions`, which lists them:\n{said}"
    );
    assert!(
        said.contains("resolute session approve"),
        "the usage of what `session` does take is gone from the answer:\n{said}"
    );
    let approve = fixture.cli(&["session", "approve"]).all();
    assert!(
        !approve.contains("is not a command") && approve.contains("resolute session approve"),
        "the control failed: `session approve` with its arguments missing is no longer answered with its usage alone:\n{approve}"
    );
}

#[test]
fn control_a_word_the_product_has_no_answer_for_is_not_given_one() {
    let fixture = Fixture::new("meant-nothing");
    let said = refusal(&fixture, "zzzzzz");
    assert!(
        !said.contains("Did you mean"),
        "a word nothing resembles is answered with a guess:\n{said}"
    );
    assert!(
        said.contains("resolute help"),
        "a word nothing resembles is left with no way forward at all:\n{said}"
    );
}

#[test]
fn a_verb_that_is_not_ascii_is_refused_rather_than_crashing_the_command() {
    let fixture = Fixture::new("meant-unicode");
    let plain = fixture.cli(&["zzzzzz"]);
    assert!(
        plain.all().contains("is not a command"),
        "the reference refusal is not a refusal, so comparing against it says \
         nothing:\n{}",
        plain.all()
    );

    for typed in ["\u{e9}\u{e9}", "r\u{e9}store", "\u{65e5}\u{672c}\u{8a9e}"] {
        let run = fixture.cli(&[typed]);
        let said = run.all();
        assert!(
            !said.contains("panicked"),
            "`{typed}` crashed the command instead of being refused. The verb is \
             sliced at byte 3, which is inside a character here:\n{said}"
        );
        assert!(
            said.contains("is not a command"),
            "`{typed}` was not refused by name:\n{said}"
        );
        assert_eq!(
            run.code(),
            plain.code(),
            "`{typed}` does not exit the way an unknown command exits:\n{said}"
        );
    }
}
