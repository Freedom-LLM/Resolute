use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn read(at: &Path) -> String {
    std::fs::read_to_string(at).unwrap_or_else(|err| panic!("{}: {err}", at.display()))
}

fn keys_the_parser_reads() -> Vec<String> {
    let source = read(&root().join("src/skills/manifest.rs"));
    let from = source
        .find("pub fn load(dir: &str, text: &str)")
        .expect("the skill manifest parser is not where this gate looks for it");
    let to = source
        .find("pub fn trigger_path_fault")
        .expect("the end of the parser is not where this gate looks for it");
    let body = &source[from..to];

    let mut keys: Vec<String> = Vec::new();
    for opener in [".get(\"", "required(\"", "_at(&doc, \""] {
        let mut rest = body;
        while let Some(at) = rest.find(opener) {
            let after = &rest[at + opener.len()..];
            let end = after.find('"').expect("an unterminated key literal");
            keys.push(after[..end].to_string());
            rest = &after[end..];
        }
    }
    let mut pairs = body;
    while let Some(at) = pairs.find("_at(&doc, \"") {
        let after = &pairs[at + "_at(&doc, \"".len()..];
        let table_end = after.find('"').expect("an unterminated table literal");
        let tail = &after[table_end..];
        if let Some(key_at) = tail.find(", \"") {
            let key = &tail[key_at + 3..];
            let key_end = key.find('"').expect("an unterminated key literal");
            keys.push(key[..key_end].to_string());
        }
        pairs = tail;
    }
    keys.sort();
    keys.dedup();
    keys.retain(|key| key.len() > 2 && key.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
    keys
}

const NOT_KEYS_AN_AUTHOR_WRITES: &[(&str, &str)] = &[
    ("skill", "the table header itself, shown in the manual as `[skill]`"),
    (
        "permissions",
        "the table header itself, shown in the manual as its three sub-tables",
    ),
    ("filesystem", "shown in the manual as `[permissions.filesystem]`"),
    ("network", "shown in the manual as `[permissions.network]`"),
    ("exec", "shown in the manual as `[permissions.exec]`"),
    ("execution", "shown in the manual as `[execution]`"),
    ("triggers", "shown in the manual as `[triggers]`"),
    ("bundle", "shown in the manual as `[bundle]`"),
    ("hooks", "shown in the manual as `[[hooks]]`"),
];

fn the_section_that_describes_a_contribution() -> String {
    let manual = read(&root().join("docs/manual.md"));
    let from = manual
        .find("\n## Contributions\n")
        .expect("the manual has no section describing a contribution");
    let rest = &manual[from + 1..];
    let to = rest[1..]
        .find("\n## ")
        .map(|at| at + 1)
        .unwrap_or(rest.len());
    rest[..to].to_string()
}

fn assigned_in(section: &str, key: &str) -> bool {
    section
        .lines()
        .any(|line| line.trim_start().starts_with(&format!("{key} = ")))
}

#[test]
fn every_key_the_skill_manifest_parser_reads_is_in_the_manual() {
    let manual = the_section_that_describes_a_contribution();
    let keys = keys_the_parser_reads();
    assert!(
        keys.len() >= 20,
        "the walk found {} keys, so it is not reading the parser: {keys:?}",
        keys.len()
    );

    let mut missing: Vec<String> = Vec::new();
    for key in &keys {
        if NOT_KEYS_AN_AUTHOR_WRITES
            .iter()
            .any(|(name, _)| name == key)
        {
            continue;
        }
        if !assigned_in(&manual, key) {
            missing.push(key.clone());
        }
    }
    assert!(
        missing.is_empty(),
        "the skill manifest parser reads these and the manual's own worked manifest \
         assigns none of them, so a stranger can only find them by reading the \
         source: {missing:?}"
    );
}

#[test]
fn control_a_key_the_parser_does_not_read_would_be_caught() {
    let keys = keys_the_parser_reads();
    assert!(
        !keys.iter().any(|key| key == "no_such_manifest_key"),
        "the walk invents keys, so the assertion above would pass on anything"
    );
    for expected in ["can_exec", "index_line", "auto_install", "timeout_sec"] {
        assert!(
            keys.iter().any(|key| key == expected),
            "the walk missed `{expected}`, which the parser plainly reads: {keys:?}"
        );
    }
}

#[test]
fn every_table_header_this_gate_excuses_is_one_the_parser_still_reads() {
    let keys = keys_the_parser_reads();
    for (name, why) in NOT_KEYS_AN_AUTHOR_WRITES {
        assert!(
            keys.iter().any(|key| key == name),
            "`{name}` is excused because it is {why}, and the parser no longer reads it, \
             so the excuse outlives what it excused"
        );
    }
}

#[test]
fn control_the_manual_walk_reads_an_assignment_and_not_a_passing_mention() {
    let manual = the_section_that_describes_a_contribution();
    assert!(
        assigned_in(&manual, "can_exec"),
        "the walk cannot see an assignment it is pointed straight at"
    );
    assert!(
        manual.contains("permissions"),
        "the section does not mention permissions at all, so the check below is empty"
    );
    assert!(
        !assigned_in(&manual, "permission"),
        "a word the manual merely mentions counts as documented, so most of these keys \
         would pass on prose that says nothing about them"
    );
}
