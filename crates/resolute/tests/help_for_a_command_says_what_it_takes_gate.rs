mod common;

use common::Fixture;

fn every_grouped_command() -> Vec<&'static str> {
    let mut named: Vec<&'static str> = Vec::new();
    for group in resolute::cli::GROUPS {
        for command in group.commands {
            if !named.contains(command) {
                named.push(command);
            }
        }
    }
    assert!(!named.is_empty(), "the grouped command inventory is empty, so help coverage would measure nothing");
    for required in ["run", "sessions", "models", "config"] {
        assert!(named.contains(&required), "the grouped command inventory lost {required}");
    }
    named
}

#[test]
fn every_grouped_command_says_what_it_takes_when_asked_for_help() {
    let fixture = Fixture::new("help-says");
    let mut silent: Vec<String> = Vec::new();
    for command in every_grouped_command() {
        let said = fixture.cli(&[command, "--help"]).all();
        let spells_itself = said
            .lines()
            .skip(1)
            .any(|line| line.trim().starts_with(&format!("resolute {command}")));
        if !said.contains("Usage:") && !spells_itself {
            silent.push(command.to_string());
        }
    }
    assert!(
        silent.is_empty(),
        "{} of {} commands answer `--help` with their name, their group and nothing \
         about what they take, so an operator cannot learn from the product what to \
         type: {silent:?}",
        silent.len(),
        every_grouped_command().len()
    );
}

#[test]
fn a_command_drawn_by_the_shared_page_shows_the_usage_it_declares() {
    let fixture = Fixture::new("help-matches");
    for command in every_grouped_command() {
        let declared = resolute::cli::help_cmd::usage_clauses(command);
        if declared.is_empty() {
            continue;
        }
        let said = fixture.cli(&[command, "--help"]).all();
        if !said.contains("Group:") {
            continue;
        }
        for clause in declared {
            assert!(
                said.contains(clause.trim()),
                "`resolute {command} --help` does not show the usage the product \
                 declares for it, so the two can drift: {clause}"
            );
        }
    }
}

#[test]
fn control_a_command_that_is_not_one_is_still_refused_and_points_somewhere() {
    let fixture = Fixture::new("help-unknown");
    let said = fixture.cli(&["definitelynotacommand", "--help"]).all();
    assert!(
        said.contains("not a command") || said.contains("resolute help"),
        "an unknown command answers something other than a refusal that points \
         somewhere: {said}"
    );
}

#[test]
fn a_command_named_like_its_group_gets_its_own_help_not_the_group_list() {
    let fixture = Fixture::new("help-named-like-group");
    let plain = fixture.cli(&["log", "--help"]).all();
    assert!(plain.contains("--json"), "the control failed: a command's own help does not carry its JSON line: {plain}");
    let mut listed: Vec<String> = Vec::new();
    let mut checked: Vec<String> = Vec::new();
    for group in resolute::cli::GROUPS {
        let named = group.name.to_ascii_lowercase();
        if !group.commands.contains(&named.as_str()) {
            continue;
        }
        checked.push(named.clone());
        let said = fixture.cli(&[named.as_str(), "--help"]).all();
        if !said.contains(&format!("Group: {}", group.name)) || !said.contains("--json") {
            listed.push(format!("{named}:\n{said}"));
        }
    }
    let missed: Vec<&str> = ["config", "skills", "memory", "mode", "agent", "team", "task", "project", "scoreboard"].into_iter().filter(|known| !checked.iter().any(|named| named == known)).collect();
    assert!(missed.is_empty(), "these commands share their group's name and were not checked, so this row measured less than it says: {missed:?} (checked {checked:?})");
    assert!(listed.is_empty(), "a command that shares its group's name answers `--help` with the group's list, not its own usage and JSON line:\n{}", listed.join("\n"));
}

#[test]
fn a_global_flag_a_command_reads_is_in_that_commands_help() {
    let fixture = Fixture::new("help-global-flags");
    let mut missing: Vec<String> = Vec::new();
    let mut asked = 0;
    for flag in resolute::cli::GLOBAL_FLAGS.iter().filter(|flag| flag.flag != "--json") {
        let resolute::cli::Readers::These(commands) = flag.read_by else { continue };
        for command in commands {
            asked += 1;
            let said = fixture.cli(&[command, "--help"]).all();
            if !said.lines().any(|line| line.trim_start().starts_with(flag.flag)) {
                missing.push(format!("`{command} --help` leaves out {}", flag.flag));
            }
        }
    }
    assert!(asked > 0, "the control failed: no global flag is read by a named set of commands, so nothing was asked");
    assert!(missing.is_empty(), "a global flag a command reads is missing from that command's help:\n{}", missing.join("\n"));
}
