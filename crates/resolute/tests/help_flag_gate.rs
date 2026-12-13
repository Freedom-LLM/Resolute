mod common;

use common::Fixture;

fn advertised_verbs() -> Vec<String> {
    let mut verbs = Vec::new();
    for line in resolute::cli::help_cmd::COMMANDS.lines() {
        for clause in line.trim_start_matches("usage: ").split(" | ") {
            let Some(rest) = clause.trim().strip_prefix("resolute ") else {
                continue;
            };
            let Some(verb) = rest.split_whitespace().next() else {
                continue;
            };
            let verb = verb.to_string();
            if !verbs.contains(&verb) {
                verbs.push(verb);
            }
        }
    }
    verbs
}

#[test]
fn the_usage_text_advertises_the_verbs_this_gate_walks() {
    let verbs = advertised_verbs();
    assert!(
        verbs.len() > 30,
        "only {} verbs parsed out of the usage text, so the parse is broken \
         rather than the product being small: {verbs:?}",
        verbs.len()
    );
    for expected in [
        "run", "log", "sessions", "models", "export", "setup", "list",
    ] {
        assert!(
            verbs.iter().any(|v| v == expected),
            "`{expected}` is not in the parsed verb list: {verbs:?}"
        );
    }
}

#[test]
fn every_advertised_verb_answers_the_help_flag() {
    let fixture = Fixture::new("help-flag");
    let mut broken = Vec::new();

    assert!(
        advertised_verbs().len() > 1,
        "the usage text advertises no verbs this walk can find, so it checks nothing"
    );
    for verb in advertised_verbs() {
        for flag in ["--help", "-h"] {
            let run = fixture.cli(&[&verb, flag]);
            if run.code != Some(0) {
                broken.push(format!(
                    "`resolute {verb} {flag}` exited {:?}: {}{}",
                    run.code,
                    run.stdout.lines().next().unwrap_or(""),
                    run.stderr.lines().next().unwrap_or("")
                ));
            }
        }
    }

    assert!(
        broken.is_empty(),
        "{} verbs do not answer the help flag:\n  {}",
        broken.len(),
        broken.join("\n  ")
    );
}

#[test]
fn the_help_flag_answers_about_the_verb_it_was_given() {
    let fixture = Fixture::new("help-flag-subject");
    let mut wrong = Vec::new();

    assert!(
        advertised_verbs().len() > 1,
        "the usage text advertises no verbs this walk can find, so it checks nothing"
    );
    for verb in advertised_verbs() {
        let run = fixture.cli(&[&verb, "--help"]);
        if !run.stdout.contains(&verb) {
            wrong.push(format!(
                "`resolute {verb} --help` never names `{verb}`: {}",
                run.stdout.lines().take(2).collect::<Vec<_>>().join(" / ")
            ));
        }
    }

    assert!(
        wrong.is_empty(),
        "{} verbs answer with help about something else:\n  {}",
        wrong.len(),
        wrong.join("\n  ")
    );
}

#[test]
fn the_help_flag_is_taken_after_the_verbs_own_arguments() {
    let fixture = Fixture::new("help-flag-late");

    let run = fixture.cli(&["models", "add", "--backend", "custom", "--help"]);
    assert_eq!(
        run.code,
        Some(0),
        "a late `--help` was not answered: {}{}",
        run.stdout,
        run.stderr
    );
    assert!(
        run.stdout.contains("models"),
        "a late `--help` answered about something else: {}",
        run.stdout
    );
}

#[test]
fn a_verb_that_does_not_exist_still_fails() {
    let fixture = Fixture::new("help-flag-control");

    let unknown = fixture.cli(&["definitely-not-a-verb", "--help"]);
    assert_ne!(
        unknown.code,
        Some(0),
        "an unknown verb succeeded because `--help` was on the line: {}{}",
        unknown.stdout,
        unknown.stderr
    );

    let bad = fixture.cli(&["sessions", "--limit", "notanumber"]);
    assert_ne!(
        bad.code,
        Some(0),
        "a malformed argument stopped being an error: {}{}",
        bad.stdout,
        bad.stderr
    );
}
