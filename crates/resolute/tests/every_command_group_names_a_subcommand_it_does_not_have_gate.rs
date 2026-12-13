mod common;

use common::Fixture;

const NOT_A_SUBCOMMAND: &str = "nope-not-here";

const GROUPS: &[&str] = &[
    "cache", "config", "mcp", "daemon", "models", "grants", "plugins", "hooks", "prompt", "agent", "skills", "mode", "memory",
    "team", "task", "project", "devices", "automations", "keys", "backup",
];

const REAL_BUT_SHORT: &[(&str, &str)] = &[
    ("memory", "show"),
    ("project", "close"),
    ("keys", "add"),
    ("agent", "info"),
    ("task", "show"),
    ("team", "show"),
    ("hooks", "show"),
    ("models", "edit"),
    ("devices", "approve"),
    ("automations", "show"),
    ("grants", "revoke"),
    ("prompt", "show"),
];

#[test]
fn every_command_group_says_a_word_it_does_not_take_is_not_a_command_and_still_shows_its_usage() {
    let fixture = Fixture::new("group-not-a-command");
    let mut wrong = Vec::new();
    for group in GROUPS {
        let ran = fixture.cli(&[*group, NOT_A_SUBCOMMAND]);
        let said = ran.all();
        let named = format!("Error: `resolute`: `{group} {NOT_A_SUBCOMMAND}` is not a command.");
        if ran.ok || !said.contains(&named) || !said.contains(&format!("resolute help {group}")) {
            wrong.push(format!("`resolute {group} {NOT_A_SUBCOMMAND}` does not say the word is not a command:\n{said}"));
            continue;
        }
        if !said.contains("usage: ") || !said.contains(&format!("resolute {group}")) {
            wrong.push(format!("`resolute {group} {NOT_A_SUBCOMMAND}` lost the group's usage:\n{said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn control_a_real_subcommand_with_its_arguments_missing_is_answered_with_usage_alone() {
    let fixture = Fixture::new("group-short-arguments");
    let mut wrong = Vec::new();
    for (group, sub) in REAL_BUT_SHORT {
        let ran = fixture.cli(&[*group, *sub]);
        let said = ran.all();
        if said.contains("is not a command") {
            wrong.push(format!("`resolute {group} {sub}` is a real subcommand and was called not a command:\n{said}"));
        }
        if ran.ok {
            wrong.push(format!("the control is aimed at nothing: `resolute {group} {sub}` with no arguments succeeded:\n{said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn every_word_a_group_lists_is_one_it_takes() {
    for group in GROUPS {
        for sub in resolute::cli::subcommands(group) {
            assert_eq!(
                resolute::cli::help_cmd::not_a_command(group, &[*sub]),
                None,
                "`{group} {sub}` is a subcommand the binary lists and the helper calls it not a command"
            );
        }
        assert!(
            resolute::cli::help_cmd::not_a_command(group, &[NOT_A_SUBCOMMAND]).is_some(),
            "the control failed: the helper takes `{group} {NOT_A_SUBCOMMAND}`"
        );
        assert_eq!(resolute::cli::help_cmd::not_a_command(group, &["--json"]), None, "a flag in the subcommand's place was called a subcommand");
    }
}
