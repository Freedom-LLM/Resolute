use resolute::cli::run::{self, FLAGS};

const THE_RULE: &str = "the flags a command accepts are declared once, the help is rendered from \
     that declaration, and the parser is held to it, so a flag an operator reads about is one \
     the command really takes";

fn help_for_run() -> String {
    let answered = resolute::cli::help_cmd::run(&["run"]);
    assert!(answered.ok, "`resolute help run` refused: {:?}", answered.lines);
    answered.lines.join("\n")
}

#[test]
fn every_flag_the_command_takes_is_one_the_parser_accepts() {
    assert!(
        FLAGS.len() > 8,
        "{THE_RULE}; only {} flags are declared, so this gate compares almost nothing",
        FLAGS.len()
    );

    let mut refused = Vec::new();
    for flag in FLAGS {
        let mut args = vec![flag.spelling];
        if let Some(shape) = flag.takes {
            args.push(match shape {
                "<n>" | "<seconds>" => "7",
                _ => "a-value",
            });
        }
        if let Err(why) = run::parse(&args) {
            refused.push(format!("{}: {why}", flag.spelling));
        }
    }
    assert!(
        refused.is_empty(),
        "{THE_RULE}; a flag the help offers is one the parser turns down:\n  {}",
        refused.join("\n  ")
    );
}

#[test]
fn every_flag_that_is_declared_is_one_the_help_names() {
    let help = help_for_run();
    let missing: Vec<&str> = FLAGS
        .iter()
        .map(|flag| flag.spelling)
        .filter(|spelling| !help.contains(spelling))
        .collect();

    assert!(
        missing.is_empty(),
        "{THE_RULE}; the command takes a flag nobody reading the help would find: {missing:?}\n\
         {help}"
    );
    assert!(
        help.contains("Flags:"),
        "{THE_RULE}; the help for a command with flags does not list any:\n{help}"
    );
}

#[test]
fn control_a_flag_nothing_declares_is_refused_by_name() {
    let unknown = "--a-flag-no-build-of-this-takes";
    let why = run::parse(&[unknown]).expect_err("an undeclared flag is refused");

    assert!(
        why.contains(unknown),
        "{THE_RULE}; an undeclared flag was refused without naming it, so an operator who \
         mistypes one cannot see which: {why}"
    );
    assert!(
        !help_for_run().contains(unknown),
        "the help names a flag this gate invented, so the comparison above is meaningless"
    );
}

#[test]
fn control_a_flag_that_needs_a_value_says_so_when_it_is_given_none() {
    let needs: Vec<&str> = FLAGS
        .iter()
        .filter(|flag| flag.takes.is_some())
        .map(|flag| flag.spelling)
        .collect();
    assert!(
        !needs.is_empty(),
        "no declared flag takes a value, so this control compares nothing"
    );

    for spelling in needs {
        let why = run::parse(&[spelling]).expect_err("a flag with no value is refused");
        assert!(
            why.contains(spelling),
            "{THE_RULE}; `{spelling}` needs a value and the refusal does not name it: {why}"
        );
    }
}
