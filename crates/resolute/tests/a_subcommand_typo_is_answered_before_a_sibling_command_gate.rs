mod common;

use common::Fixture;

const TYPOS: &[(&str, &str, &str)] = &[
    ("session", "appove", "approve"),
    ("rebel", "shwo", "show"),
    ("cache", "cleer", "clear"),
    ("config", "unest", "unset"),
    ("mcp", "reconect", "reconnect"),
    ("daemon", "restrt", "restart"),
    ("models", "defalt", "default"),
    ("grants", "revok", "revoke"),
    ("plugins", "instal", "install"),
    ("hooks", "shwo", "show"),
    ("prompt", "remvoe", "remove"),
    ("agent", "activte", "activate"),
    ("skills", "inspec", "inspect"),
    ("mode", "lsit", "list"),
    ("memory", "sumary", "summary"),
    ("team", "uninstal", "uninstall"),
    ("task", "asign", "assign"),
    ("project", "reopne", "reopen"),
    ("devices", "declne", "decline"),
    ("automations", "disble", "disable"),
    ("keys", "remvoe", "remove"),
    ("backup", "restor", "restore"),
];

#[test]
fn every_group_answers_a_close_typo_with_its_own_subcommand() {
    let fixture = Fixture::new("subcommand-neighbor");
    for (group, typed, meant) in TYPOS {
        let expected = format!("Did you mean `resolute {group} {meant}`?");
        let helper = resolute::cli::help_cmd::not_a_command(group, &[*typed]).unwrap();
        assert!(helper.contains(&expected), "{group} {typed}: {helper}");
        let ran = fixture.cli(&[*group, *typed]);
        let said = ran.all();
        assert!(!ran.ok, "{group} {typed} succeeded");
        assert!(said.contains(&expected), "{group} {typed}: {said}");
        assert_eq!(said.matches("Did you mean").count(), 1, "{said}");
        assert!(said.contains("usage: "), "{said}");
    }
    let ran = fixture.cli(&["rebel", "foo"]);
    let said = ran.all();
    assert!(!ran.ok, "rebel foo succeeded");
    assert!(said.contains("`rebel foo` is not a command"), "{said}");
    assert!(said.contains("usage: ") && said.contains("resolute rebel show"), "{said}");
}

#[test]
fn the_session_fallback_and_other_groups_share_the_same_refusal() {
    let fixture = Fixture::new("subcommand-shared-helper");
    for typed in ["appove", "list", "zzzzzz"] {
        let helper = resolute::cli::help_cmd::not_a_command("session", &[typed]).unwrap();
        let said = fixture.cli(&["session", typed]).all();
        assert!(said.contains(&helper), "the session path has its own refusal: {said}\nhelper: {helper}");
    }
    let listed = fixture.cli(&["session", "list"]).all();
    assert!(listed.contains("Did you mean `resolute sessions`?"), "{listed}");
}

#[test]
fn unrelated_words_get_no_subcommand_guess_and_real_words_remain_accepted() {
    for (group, _, meant) in TYPOS {
        let unrelated = resolute::cli::help_cmd::not_a_command(group, &["zzzzzz"]).unwrap();
        assert!(!unrelated.contains(&format!("Did you mean `resolute {group} ")), "{unrelated}");
        assert_eq!(resolute::cli::help_cmd::not_a_command(group, &[*meant]), None);
        assert_eq!(resolute::cli::help_cmd::not_a_command(group, &["--json"]), None);
    }
    for (group, words) in resolute::cli::SUBCOMMANDS {
        for word in *words {
            assert_eq!(resolute::cli::help_cmd::not_a_command(group, &[*word]), None, "{group} {word}");
        }
    }
    let unrelated = resolute::cli::help_cmd::not_a_command("project", &["zzzzzz"]).unwrap();
    assert!(!unrelated.contains("Did you mean"), "{unrelated}");
    for typed in ["éé", "日本語", "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"] {
        let said = resolute::cli::help_cmd::not_a_command("project", &[typed]).unwrap();
        assert!(!said.contains("Did you mean"), "{said}");
    }
}
