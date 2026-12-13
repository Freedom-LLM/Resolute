use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const NOT_OWNED_BY_A_COMMAND: &[&str] = &[
    "--help",
    "--version",
    "--json",
    "--verbose",
    "--no-color",
    "--config",
    "--project",
];

fn source() -> String {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs");
    std::fs::read_to_string(&at).unwrap_or_else(|err| panic!("{}: {err}", at.display()))
}

fn body_of(source: &str, name: &str) -> Option<String> {
    let at = source.find(&format!("\nfn {name}("))?;
    let open = source[at..].find('{')? + at;
    let mut depth = 0usize;
    for (offset, c) in source[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(source[open..open + offset].to_string());
                }
            }
            _ => {}
        }
    }
    None
}

fn flags_matched_in(body: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = body;
    while let Some(at) = rest.find("\"--") {
        let after = &rest[at + 1..];
        let Some(end) = after.find('"') else { break };
        let flag = &after[..end];
        if flag.len() > 2
            && flag[2..]
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '-')
            && !NOT_OWNED_BY_A_COMMAND.contains(&flag)
        {
            out.insert(flag.to_string());
        }
        rest = &after[end..];
    }
    out
}

fn dispatch(source: &str) -> BTreeMap<(String, Option<String>), BTreeSet<String>> {
    let mut out: BTreeMap<(String, Option<String>), BTreeSet<String>> = BTreeMap::new();
    for line in source.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("[\"") else {
            continue;
        };
        let Some(arrow) = trimmed.find("=> ") else {
            continue;
        };
        let Some(end) = rest.find('"') else { continue };
        let verb = rest[..end].to_string();
        let pattern = &trimmed[..arrow];
        let sub = pattern[end + 3..]
            .split_once('"')
            .and_then(|(_, tail)| tail.split_once('"'))
            .map(|(word, _)| word.to_string())
            .filter(|word| {
                word.chars().all(|c| c.is_ascii_lowercase() || c == '-') && !word.is_empty()
            });
        let called = trimmed[arrow..]
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .find(|word| word.starts_with("cmd_"));
        if let Some(called) = called {
            out.entry((verb, sub)).or_default().insert(called.to_string());
        }
    }
    out
}

#[test]
fn every_flag_a_command_matches_on_is_one_its_table_accepts() {
    let source = source();
    let paths = dispatch(&source);
    assert!(
        paths.len() > 25,
        "the walk found {} command paths, so it is not reading the dispatch",
        paths.len()
    );

    let mut refused = Vec::new();
    let mut checked = 0;
    for ((verb, sub), called) in &paths {
        let mut reads = BTreeSet::new();
        for name in called {
            if let Some(body) = body_of(&source, name) {
                reads.extend(flags_matched_in(&body));
            }
        }
        for flag in &reads {
            let mut args = vec![verb.as_str()];
            if let Some(sub) = sub {
                args.push(sub.as_str());
            }
            args.push(flag.as_str());
            checked += 1;
            if let Err(why) = resolute::cli::parse_globals(&args)
                && why.contains("does not take")
            {
                refused.push(format!("{}: {why}", args.join(" ")));
            }
        }
    }
    assert!(
        checked > 15,
        "only {checked} flags were put to the table, so this measures very little"
    );
    assert!(
        refused.is_empty(),
        "these commands match on a flag their own table refuses, so an operator typing \
         one the command reads is told it does not take it:\n{}",
        refused.join("\n")
    );
}

#[test]
fn control_the_walk_reads_the_flags_a_command_matches_on() {
    let source = source();
    let body = body_of(&source, "cmd_undo").expect("the undo command is not where this looks");
    let reads = flags_matched_in(&body);
    assert!(
        reads.contains("--cascade") && reads.contains("--session"),
        "the walk cannot see the flags a command plainly matches on: {reads:?}"
    );
    assert!(
        !reads.contains("--help"),
        "the walk counts a global as a command's own flag: {reads:?}"
    );
}

#[test]
fn control_a_flag_no_command_reads_is_still_refused() {
    let why = resolute::cli::parse_globals(&["undo", "1", "--nonsense-flag"])
        .expect_err("an unaccepted flag is refused");
    assert!(why.contains("does not take"), "{why}");
}
