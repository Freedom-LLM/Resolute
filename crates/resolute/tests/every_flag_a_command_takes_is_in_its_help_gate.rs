mod common;

use common::Fixture;
use resolute::cli::flags::{ROUTES, Route, SESSIONS_WITHOUT_A_SUBCOMMAND};
use resolute::cli::{GLOBAL_FLAGS, GROUPS, Readers};

fn every_route() -> Vec<&'static Route> {
    ROUTES
        .iter()
        .chain(std::iter::once(&SESSIONS_WITHOUT_A_SUBCOMMAND))
        .collect()
}

const ACCEPTED_OUTSIDE_THE_ROUTE_TABLE: &[(&str, &[&str])] = &[(
    "models",
    &[
        "--backend",
        "--id",
        "--name",
        "--config-key",
        "--license-class",
        "--window",
        "--instruction-tier",
        "--description",
    ],
)];

#[test]
fn a_command_whose_flags_are_not_in_the_route_table_still_names_them() {
    let fixture = Fixture::new("flaghelpoutside");
    let mut checked = 0;
    let mut missing = Vec::new();
    for (topic, flags) in ACCEPTED_OUTSIDE_THE_ROUTE_TABLE {
        let declared: Vec<&str> = ROUTES
            .iter()
            .filter(|route| route.words.first() == Some(topic))
            .flat_map(|route| route.switches.iter().chain(route.values.iter()).copied())
            .collect();
        assert!(
            declared.is_empty(),
            "`{topic}` is in the route table now, so it is covered by the walk beside \
             this and this list is a second place to keep the same thing: {declared:?}"
        );
        let help = fixture.cli(&["help", topic]);
        assert!(help.ok, "`resolute help {topic}` is not answered:\n{}", help.all());
        for flag in *flags {
            checked += 1;
            if !help.all().contains(*flag) {
                missing.push(format!("{topic} {flag}"));
            }
        }
    }
    assert!(
        checked >= 8,
        "only {checked} flags were put to the help, so this measures very little"
    );
    assert!(
        missing.is_empty(),
        "a command accepts a flag its own help never names, and it is outside the \
         route table so the walk beside this cannot see it either. The manual sends \
         operators to that page:\n{}",
        missing.join("\n")
    );
}

#[test]
fn every_flag_a_command_accepts_is_named_in_that_command_help() {
    let fixture = Fixture::new("flaghelp");
    let mut checked = 0;
    let mut missing = Vec::new();
    for route in every_route() {
        let topic = route.words[0];
        let mut args = vec!["help"];
        args.push(topic);
        let help = fixture.cli(&args);
        assert!(
            help.ok,
            "`resolute help {topic}` is not answered:\n{}",
            help.all()
        );
        for flag in route.switches.iter().chain(route.values.iter()) {
            checked += 1;
            if !help.all().contains(*flag) {
                missing.push(format!("{} {flag}", route.words.join(" ")));
            }
        }
    }
    assert!(
        checked > 60,
        "only {checked} flags were put to the help, so this measures very little"
    );
    assert!(
        missing.is_empty(),
        "these commands accept a flag their own help never names, so an operator \
         has no way to learn it:\n{}",
        missing.join("\n")
    );
}

#[test]
fn a_flag_given_no_value_names_a_help_page_that_names_that_flag() {
    let fixture = Fixture::new("flagnovalue");
    let mut checked = 0;
    let mut wrong = Vec::new();
    for route in every_route() {
        for flag in route.values {
            let mut args: Vec<&str> = route.words.to_vec();
            args.push(flag);
            let refused = fixture.cli(&args);
            let said = refused.all();
            assert!(
                !refused.ok,
                "`resolute {}` was accepted with no value:\n{said}",
                args.join(" ")
            );
            let named = said
                .split('`')
                .find(|piece| piece.starts_with("resolute ") && piece.ends_with(" --help"))
                .unwrap_or_else(|| {
                    panic!("`resolute {}` names nowhere to read what it takes:\n{said}", args.join(" "))
                })
                .to_string();
            let reading: Vec<&str> = named.split_whitespace().skip(1).collect();
            let help = fixture.cli(&reading);
            checked += 1;
            if !help.ok || !help.all().contains(*flag) {
                wrong.push(format!("{} -> {named}", args.join(" ")));
            }
        }
    }
    assert!(
        checked > 30,
        "only {checked} refusals were followed, so this measures very little"
    );
    assert!(
        wrong.is_empty(),
        "these refusals send the operator to a page that does not say what the flag \
         takes:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_flag_every_command_takes_is_in_every_command_help_and_names_that_page() {
    let fixture = Fixture::new("flagglobal");
    let wanted: Vec<&'static str> = GLOBAL_FLAGS
        .iter()
        .filter(|flag| flag.read_by == Readers::EveryCommand && flag.takes_value)
        .map(|flag| flag.flag)
        .collect();
    assert!(
        wanted.len() > 1,
        "only {} flag is read by every command, so this measures very little",
        wanted.len()
    );
    let mut checked = 0;
    let mut missing = Vec::new();
    let mut wrong = Vec::new();
    for group in GROUPS {
        for command in group.commands {
            let help = fixture.cli(&["help", command]);
            assert!(help.ok, "{}", help.all());
            for flag in &wanted {
                checked += 1;
                if !help.all().contains(*flag) {
                    missing.push(format!("{command} {flag}"));
                }
                let refused = fixture.cli(&[command, flag]);
                let said = refused.all();
                if refused.ok {
                    wrong.push(format!("`resolute {command} {flag}` took no value"));
                    continue;
                }
                let Some(named) = said
                    .split('`')
                    .find(|piece| piece.starts_with("resolute ") && piece.ends_with(" --help"))
                    .map(str::to_string)
                else {
                    wrong.push(format!("`resolute {command} {flag}` names nowhere to read it"));
                    continue;
                };
                let reading: Vec<&str> = named.split_whitespace().skip(1).collect();
                let page = fixture.cli(&reading);
                if !page.ok || !page.all().contains(*flag) {
                    wrong.push(format!("resolute {command} {flag} -> {named}"));
                }
            }
        }
    }
    assert!(
        checked > 40,
        "only {checked} commands were put to the help, so this measures very little"
    );
    assert!(
        missing.is_empty(),
        "these commands take a flag every command takes and their own help never \
         names it:\n{}",
        missing.join("\n")
    );
    assert!(
        wrong.is_empty(),
        "these refusals send the operator nowhere, or to a page that does not say \
         what the flag takes:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn no_command_line_matches_two_rows_of_the_table() {
    let mut overlapping = Vec::new();
    assert!(ROUTES.len() > 1, "the table has no two rows to compare");
    for route in ROUTES {
        for other in ROUTES {
            if std::ptr::eq(route, other) || route.words.len() >= other.words.len() {
                continue;
            }
            if other.words[..route.words.len()] == *route.words {
                overlapping.push(format!(
                    "`{}` is answered by `{}` as well",
                    other.words.join(" "),
                    route.words.join(" ")
                ));
            }
        }
    }
    assert!(
        overlapping.is_empty(),
        "two rows answer the same command line, so which flags it takes depends on \
         which row is read first:\n{}",
        overlapping.join("\n")
    );
}

#[test]
fn every_row_names_a_command_the_binary_answers() {
    let fixture = Fixture::new("flagroutes");
    for route in every_route() {
        let mut args: Vec<&str> = route.words.to_vec();
        args.push("--help");
        let run = fixture.cli(&args);
        assert!(
            run.ok,
            "the table accepts flags for `resolute {}`, which the binary does not \
             answer:\n{}",
            route.words.join(" "),
            run.all()
        );
    }
}
