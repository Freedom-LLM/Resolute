mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;

fn skill_quickstart() -> &'static str {
    include_str!("../docs/manual.md")
        .split_once("## Skill quickstart: build a skill\n").unwrap().1
        .split_once("\n## What Resolute does").unwrap().0
}

fn blocks<'a>(text: &'a str, language: &str) -> Vec<&'a str> {
    let opening = format!("```{language}\n");
    text.split(&opening).skip(1).map(|rest| rest.split_once("\n```").unwrap().0).collect()
}

fn room() -> bool {
    if let Some(why) = enforcement::scratch_short_of(128 * 1024) {
        enforcement::stood_down("manual skill installation", Some(&why), "this test after the operator frees scratch space");
        return false;
    }
    true
}

#[test]
fn the_manuals_exact_skill_files_install_by_its_exact_operator_lines() {
    if !room() { return; }
    let fixture = Fixture::new("manualskillinstall");
    let section = skill_quickstart();
    let manifests = blocks(section, "toml");
    assert_eq!(manifests.len(), 2);
    let instructions = blocks(section, "markdown");
    assert_eq!(instructions.len(), 1);
    let package = fixture.project().join("answer-check");
    std::fs::create_dir_all(package.join("evals")).unwrap();
    for (path, body) in [("resolute.toml", manifests[0]), ("instructions.md", instructions[0]), ("evals/first-case.toml", manifests[1])] {
        std::fs::write(package.join(path), format!("{body}\n")).unwrap();
    }
    let uncovered = fixture.cli(&["skills", "install", "./answer-check", "--allow-unverified"]);
    assert!(!uncovered.ok && uncovered.all().contains("declares no [[files]]"), "the control did not observe missing package coverage: {}", uncovered.all());
    let commands = blocks(section, "sh");
    let install = commands.iter().find(|block| block.contains("resolute skills install ")).expect("the manual gives installation lines");
    for line in install.lines().filter(|line| !line.trim().is_empty()) {
        let words: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(words.first(), Some(&"resolute"));
        let ran = if words[1..].starts_with(&["skills", "install"]) {
            fixture.cli_stdin(&words[1..], "answer-check\n")
        } else {
            fixture.cli(&words[1..])
        };
        assert!(ran.ok, "the manual's exact line failed: {line}\n{}", ran.all());
    }
    let installed = fixture.home().join("skills/answer-check/instructions.md");
    assert_eq!(std::fs::read_to_string(installed).unwrap(), format!("{}\n", instructions[0]));
    let listing = fixture.cli(&["skills", "list"]);
    assert!(listing.ok && listing.all().contains("answer-check") && listing.all().contains("unverified"), "{}", listing.all());
    let expanded = fixture.cli(&["skills", "expand", "answer-check"]);
    assert!(expanded.ok && expanded.all().contains("Check complete."), "{}", expanded.all());
}

#[test]
fn the_scaffolds_printed_package_and_install_commands_install_its_skill() {
    if !room() { return; }
    let fixture = Fixture::new("skillscaffoldnext");
    let made = fixture.cli(&["skills", "new", "answer-check"]);
    assert!(made.ok, "{}", made.all());
    let said = made.all();
    for expected in ["resolute package answer-check", "resolute skills install answer-check --allow-unverified", "not offered to the model"] {
        assert!(said.contains(expected), "the scaffold omits {expected}: {said}");
    }
    let commands: Vec<&str> = said.split('`').filter(|part| part.starts_with("resolute package ") || part.starts_with("resolute skills install ")).collect();
    assert_eq!(commands.len(), 2, "the scaffold must print both operator commands: {said}");
    for command in commands {
        let words: Vec<&str> = command.split_whitespace().collect();
        let ran = if words[1..].starts_with(&["skills", "install"]) {
            fixture.cli_stdin(&words[1..], "answer-check\n")
        } else {
            fixture.cli(&words[1..])
        };
        assert!(ran.ok, "the scaffold's exact command failed: {command}\n{}", ran.all());
    }
    let installed = fixture.home().join("skills/answer-check/instructions.md");
    assert_eq!(std::fs::read_to_string(installed).unwrap(), std::fs::read_to_string(fixture.project().join("answer-check/instructions.md")).unwrap());
    let listing = fixture.cli(&["skills", "list"]);
    assert!(listing.ok && listing.all().contains("answer-check") && listing.all().contains("unverified"), "{}", listing.all());
    assert!(!said.contains("loads once it is in"), "the scaffold still promises unconditional project loading: {said}");
}
