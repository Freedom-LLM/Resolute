mod common;

use common::Fixture;

const UNKNOWN: &str = "is not a command";

#[test]
fn every_way_of_asking_what_is_scheduled_is_a_command_this_binary_answers() {
    let fixture = Fixture::new("automations-surface");

    for argv in [
        vec!["automations"],
        vec!["automations", "list"],
        vec!["automations", "show", "1"],
        vec!["automations", "enable", "1"],
        vec!["automations", "disable", "1"],
        vec!["automations", "remove", "1"],
        vec!["automations", "runs"],
        vec!["automations", "runs", "1", "--limit", "5"],
    ] {
        let run = fixture.cli(&argv);
        let said = run.all();
        assert!(
            !said.contains(UNKNOWN),
            "`resolute {}` is refused as something this binary does not answer, \
             and the help text offers it:\n{said}",
            argv.join(" ")
        );
        assert!(
            said.contains("daemon"),
            "`resolute {}` with no daemon running says nothing about the daemon \
             that holds what is scheduled, so an operator is not told what to \
             start:\n{said}",
            argv.join(" ")
        );
    }
}

#[test]
fn a_number_that_is_not_an_automation_is_refused_before_the_daemon_is_asked() {
    let fixture = Fixture::new("automations-bad-id");
    for raw in ["zero", "-1", "0", "12x"] {
        let run = fixture.cli(&["automations", "show", raw]);
        let said = run.all();
        assert!(
            !run.ok,
            "`resolute automations show {raw}` succeeded on something that is not \
             an automation number:\n{said}"
        );
        assert!(
            said.contains("automation number"),
            "the refusal does not say what the argument should have been:\n{said}"
        );
        assert!(
            !said.contains("daemon"),
            "a number this build can see is wrong is carried to the daemon before \
             it is refused, so an operator with no daemon running is told to \
             start one to find out they typed a word:\n{said}"
        );
    }
}

#[test]
fn asking_for_no_runs_at_all_is_refused_with_what_to_ask_for_instead() {
    let fixture = Fixture::new("automations-limit");
    let run = fixture.cli(&["automations", "runs", "--limit", "0"]);
    let said = run.all();
    assert!(!run.ok, "a limit of zero runs was accepted:\n{said}");
    assert!(
        said.contains("one or more"),
        "the refusal does not say what a usable limit is:\n{said}"
    );

    let bare = fixture.cli(&["automations", "runs", "--limit"]);
    let refusal = bare.all();
    assert!(
        !bare.ok,
        "`--limit` with nothing after it was accepted:\n{refusal}"
    );
    assert!(
        refusal.contains("`--limit` needs a value"),
        "the refusal does not name the flag that is missing its value:\n{refusal}"
    );
    assert!(
        refusal.contains("`resolute automations runs --help`"),
        "the refusal does not say where to read what the flag takes:\n{refusal}"
    );

    let offered = fixture.cli(&["automations", "runs", "--help"]);
    assert!(
        offered.ok,
        "the refusal names a command the binary does not answer:\n{}",
        offered.all()
    );
    assert!(
        offered.all().contains("--limit"),
        "the command the refusal names does not say what `--limit` takes:\n{}",
        offered.all()
    );
}

#[test]
fn an_unknown_automations_subcommand_prints_what_the_command_does_answer() {
    let fixture = Fixture::new("automations-unknown");
    let run = fixture.cli(&["automations", "frobnicate"]);
    let said = run.all();
    assert!(!run.ok, "an invented subcommand succeeded:\n{said}");
    for offered in ["show", "enable", "disable", "remove", "runs"] {
        assert!(
            said.contains(offered),
            "the usage does not offer `{offered}`, so an operator is refused \
             without being told what works:\n{said}"
        );
    }
}
