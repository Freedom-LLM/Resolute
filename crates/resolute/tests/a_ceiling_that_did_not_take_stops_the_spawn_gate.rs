#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

const CREATE: &str = "ToolCgroup::create(";
const CONFINE: &str = "apply_confinement_with(";

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("the source tree is readable") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(path);
        }
    }
}

fn product_source(path: &Path) -> String {
    let text = std::fs::read_to_string(path).expect("a source file");
    source::strip_test_blocks(&text)
}

fn statement_from(text: &str, at: usize) -> String {
    let end = text[at..]
        .find(";\n")
        .map(|end| at + end + 1)
        .unwrap_or(text.len());
    text[at..end].to_string()
}

fn call_sites(text: &str, needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut from = 0usize;
    while let Some(hit) = text[from..].find(needle) {
        let at = from + hit;
        let line_began = text[..at].rfind('\n').map(|end| end + 1).unwrap_or(0);
        found.push(statement_from(text, line_began));
        from = at + needle.len();
    }
    found
}

#[test]
fn no_spawn_path_turns_a_refused_ceiling_back_into_an_absent_one() {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    assert!(
        files.len() > 100,
        "the walk found {} source files, so it is not reading the tree",
        files.len()
    );

    let mut sites: Vec<(PathBuf, String)> = Vec::new();
    for file in &files {
        let text = product_source(file);
        for needle in [CREATE, CONFINE] {
            for statement in call_sites(&text, needle) {
                sites.push((file.clone(), statement));
            }
        }
    }

    assert!(
        sites.len() >= 5,
        "the walk found {} call sites; it is matching nothing and cannot fail",
        sites.len()
    );
    assert!(
        sites.iter().any(|(_, s)| s.contains(CREATE)),
        "the walk never saw a cgroup being created"
    );

    let discards = [
        ".ok()",
        ".unwrap_or(",
        ".unwrap_or_default()",
        ".unwrap_or_else(",
        ".unwrap()",
        ".expect(",
    ];
    for (file, statement) in &sites {
        if statement.starts_with("fn ") || statement.contains("-> std::io::Result") {
            continue;
        }
        for discard in discards {
            assert!(
                !statement.contains(discard),
                "{} drops the refusal with {discard}, so a ceiling that did not take \
                 becomes a tool that runs unconfined:\n{statement}",
                file.display()
            );
        }
        assert!(
            statement.contains('?'),
            "{} does not propagate the refusal:\n{statement}",
            file.display()
        );
    }
}

const SPAWNS_ITS_OWN_RUNTIME: [&str; 1] = ["proxied"];

fn enclosing_fn(text: &str, at: usize) -> (String, String) {
    let mut from = 0usize;
    let mut best = (0usize, String::new());
    for (offset, line) in text.char_indices().filter(|(_, ch)| *ch == '\n').map(|(offset, _)| {
        (offset + 1, text[offset + 1..].lines().next().unwrap_or(""))
    }) {
        if offset > at {
            break;
        }
        let name = line
            .strip_prefix("pub fn ")
            .or_else(|| line.strip_prefix("pub(crate) fn "))
            .or_else(|| line.strip_prefix("fn "));
        if let Some(name) = name {
            best = (
                offset,
                name.split(['(', '<']).next().unwrap_or(name).to_string(),
            );
        }
        from = offset;
    }
    let _ = from;
    (best.1, text[best.0..at].to_string())
}

#[test]
fn every_confined_spawn_asks_for_the_cgroup_before_it_starts_the_child() {
    let run = product_source(&src_root().join("sandbox").join("run.rs"));
    let mut seen = Vec::new();
    for needle in [".spawn()", "kill::spawn_owned("] {
        let mut from = 0usize;
        while let Some(hit) = run[from..].find(needle) {
            let at = from + hit;
            seen.push(enclosing_fn(&run, at));
            from = at + needle.len();
        }
    }

    assert!(
        seen.len() >= 5,
        "only {} spawn sites found in run.rs; the walk is reading the wrong file",
        seen.len()
    );
    assert!(
        seen.iter().any(|(name, _)| name == "confined_with_project_layer"),
        "the walk did not find the confined spawn path, so it cannot fail: {:?}",
        seen.iter().map(|(name, _)| name).collect::<Vec<_>>()
    );

    for (name, before) in &seen {
        if SPAWNS_ITS_OWN_RUNTIME.contains(&name.as_str()) {
            assert!(
                !before.contains(CONFINE),
                "{name} is listed as spawning its own runtime but does confine;                  take it off the list"
            );
            continue;
        }
        assert!(
            before.contains(CONFINE),
            "{name} starts a child without asking for confinement first"
        );
    }
}
