mod common;

use common::Fixture;

fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        current.push(c);
        if matches!(c, '.' | ';' | '\n') {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

fn names_a_project(sentence: &str) -> bool {
    let lower = sentence.to_ascii_lowercase();
    ["a project", "the project", "your project", "this project"]
        .iter()
        .any(|phrase| lower.contains(phrase))
}

fn claims_a_setting(sentence: &str) -> bool {
    const VERBS: &[&str] = &[
        "set",
        "sets",
        "turn",
        "turns",
        "decide",
        "decides",
        "override",
        "overrides",
        "change",
        "changes",
    ];
    const DENIALS: &[&str] = &[
        "not",
        "never",
        "cannot",
        "refuse",
        "refused",
        "refuses",
        "rather than",
        "alone",
        "instead",
        "nothing",
    ];
    let lower = sentence.to_ascii_lowercase();
    let word = |needle: &str| {
        lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|token| token == needle)
    };
    let denied = |deny: &str| {
        if deny.contains(' ') {
            lower.contains(deny)
        } else {
            word(deny)
        }
    };
    VERBS.iter().any(|verb| word(verb)) && !DENIALS.iter().any(|deny| denied(deny))
}

fn offers_a_project_something(text: &str) -> Vec<String> {
    sentences(text)
        .into_iter()
        .filter(|sentence| names_a_project(sentence) && claims_a_setting(sentence))
        .map(|sentence| sentence.trim().to_string())
        .collect()
}

#[test]
fn the_check_screen_offers_a_project_nothing_the_operator_holds() {
    let fixture = Fixture::new("check-screen-project");
    let run = fixture.cli(&["doctor"]);
    let screen = run.all();

    for row in ["Namespace support", "Seccomp support", "No-new-privileges"] {
        assert!(
            screen.contains(row),
            "the check screen carries no `{row}` row, so there is nothing here \
             to read:\n{screen}"
        );
    }

    let offered = offers_a_project_something(&screen);
    assert!(
        offered.is_empty(),
        "the check screen tells an operator that a project sets something. The \
         keys that decide which programs run on this machine, what they may \
         reach and whether they are confined are read from the operator's own \
         layers, so every answer this screen gives is the same in every \
         directory:\n{}",
        offered.join("\n")
    );
}

#[test]
fn control_the_screen_walk_catches_the_sentence_it_is_aimed_at() {
    for planted in [
        "A project decides which providers this machine reaches.",
        "The project sets this for everyone working in it.",
        "Your project can override it.",
    ] {
        assert!(
            !offers_a_project_something(planted).is_empty(),
            "the walk reads past a screen sentence that offers a project a \
             setting: {planted}"
        );
    }

    for ordinary in [
        "A project's layer is not the operator's, so it cannot turn this off.",
        "set before exec on every tool process.",
        "The switch that turns the sandbox off is read from your own \
         configuration only, so a repository you cloned cannot turn it off for you.",
    ] {
        assert!(
            offers_a_project_something(ordinary).is_empty(),
            "the walk reports a sentence that offers nothing: {ordinary}"
        );
    }
}
