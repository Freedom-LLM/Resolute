#[path = "common/source.rs"]
mod source;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type ReviewedWrite = (String, String, String);
type WriteInventory = BTreeMap<(String, String), usize>;

fn expressions(text: &str) -> Vec<String> {
    let pattern = regex::Regex::new(r"\bfs::(?:write|copy)\s*\(|\bFile::create(?:_new)?\s*\(|\.\s*(?:write|create|create_new|truncate)\s*\(\s*true\s*\)|\blibc::open(?:at)?\s*\(|\blibc::O_(?:WRONLY|RDWR)\b|\b(?:open_regular_for_write|write_regular|copy_regular_replacing)\s*\(").unwrap();
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for matched in pattern.find_iter(text) {
        let before = text.get(..matched.start()).unwrap();
        if before.trim_end().ends_with("fn") { continue; }
        let start = before.rfind('\n').map_or(0, |at| at + 1);
        let end = text.get(matched.end()..).unwrap().find('\n').map_or(text.len(), |at| matched.end() + at);
        if seen.insert((start, end)) {
            found.push(text.get(start..end).unwrap().split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    found
}

fn inventory(root: &Path, directory: &Path, found: &mut WriteInventory, files: &mut usize) {
    let mut paths: Vec<_> = std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    for path in paths {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.file_type().is_symlink(), "a source walk cannot follow {}", path.display());
        if metadata.is_dir() {
            inventory(root, &path, found, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            *files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            let production = source::calls_on_one_line(&source::strip_test_blocks(&text));
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            for expression in expressions(&production) {
                *found.entry((relative.to_string(), expression)).or_default() += 1;
            }
        }
    }
}

fn verify(root: &Path, reviewed: &[ReviewedWrite]) -> Result<(usize, usize), String> {
    let mut expected = WriteInventory::new();
    for (file, expression, why) in reviewed {
        if why.trim().is_empty() { return Err(format!("{file}: {expression} has no reason for its write open")); }
        *expected.entry((file.clone(), expression.clone())).or_default() += 1;
    }
    let mut found = WriteInventory::new();
    let mut files = 0;
    inventory(root, &root.join("src"), &mut found, &mut files);
    let mut errors = Vec::new();
    for (write, count) in &found {
        let allowed = expected.get(write).copied().unwrap_or_default();
        if *count != allowed { errors.push(format!("{}: {} occurs {count} times, with {allowed} reviewed", write.0, write.1)); }
    }
    for write in expected.keys().filter(|write| !found.contains_key(*write)) {
        errors.push(format!("{}: {} is listed but no longer written", write.0, write.1));
    }
    if !errors.is_empty() { return Err(errors.join("\n")); }
    Ok((files, found.values().sum()))
}

#[test]
fn the_write_census_covers_every_source_directory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let reviewed: Vec<ReviewedWrite> = serde_json::from_str(include_str!("fixtures/write_opens.json")).unwrap();
    let (files, writes) = verify(root, &reviewed).unwrap_or_else(|why| panic!("Unreviewed write opens:\n{why}\nUse the regular-file house opener or exclusive temporary creation. Every reviewed site needs its expression and reason."));
    assert!(files > 11 && writes > 0, "the source walk measured too little: {files} files, {writes} writes");
    eprintln!("walked {files} Rust source files and measured {writes} explicitly reviewed write expressions");
}

#[test]
fn a_write_added_in_a_new_directory_is_not_invisible() {
    for expression in [
        "std::fs::write(path, bytes)",
        "File::create(path)",
        "OpenOptions::new().write(\n true\n).open(path)",
        "std::fs::copy(source, target)",
        "unsafe { libc::openat(dir, path, flags) }",
        "atomic::open_regular_for_write(options, flags, path)",
        "atomic::write_regular(path, bytes)",
        "atomic::copy_regular_replacing(source, target)",
        "libc::O_WRONLY | libc::O_CREAT",
    ] {
        let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
        std::fs::create_dir_all(root.join("src/new/nested")).unwrap();
        std::fs::write(root.join("src/new/nested/writer.rs"), expression).unwrap();
        let unlisted = verify(&root, &[]).unwrap_err();
        assert!(unlisted.contains("src/new/nested/writer.rs"), "the census missed {expression}");
        let listed = expressions(expression);
        assert_eq!(listed.len(), 1);
        let reviewed = vec![("src/new/nested/writer.rs".into(), listed[0].clone(), "an explicitly reviewed owned write".into())];
        assert_eq!(verify(&root, &reviewed).unwrap(), (1, 1));
        let unexplained = vec![(reviewed[0].0.clone(), reviewed[0].1.clone(), String::new())];
        assert!(verify(&root, &unexplained).unwrap_err().contains("no reason"));
        std::fs::write(root.join("src/new/nested/writer.rs"), "std::fs::write(other, bytes)").unwrap();
        assert!(verify(&root, &reviewed).is_err(), "a changed write was hidden behind an unchanged count");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_house_writer_declaration_does_not_hide_its_body() {
    assert!(expressions("pub fn write_regular(path: &Path) {\n}\n").is_empty());
    assert_eq!(expressions("pub fn write_regular(path: &Path) { std::fs::write(path, bytes) }").len(), 1);
}

#[test]
fn a_test_only_parameter_does_not_hide_a_production_writer() {
    let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
    std::fs::create_dir_all(root.join("src")).unwrap();
    let text = "fn publish(\n    #[cfg(test)] checked: impl FnOnce(),\n) {\n    std::fs::write(path, bytes);\n}\n";
    std::fs::write(root.join("src/writer.rs"), text).unwrap();
    assert!(verify(&root, &[]).unwrap_err().contains("std::fs::write(path, bytes)"));
    let reviewed = vec![("src/writer.rs".into(), "std::fs::write(path, bytes);".into(), "production write below a conditional parameter".into())];
    assert_eq!(verify(&root, &reviewed).unwrap(), (1, 1));
    std::fs::write(root.join("src/writer.rs"), format!("{text}{text}")).unwrap();
    assert!(verify(&root, &reviewed).is_err(), "a duplicate writer was hidden behind its reviewed expression");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_write_spelled_with_space_around_its_path_is_measured() {
    for expression in ["std::fs :: write(path, bytes)", "File ::create(path)", "unsafe { libc:: openat(dir, path, flags) }", "atomic :: write_regular(path, bytes)"] {
        let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
        std::fs::create_dir_all(root.join("src/new")).unwrap();
        std::fs::write(root.join("src/new/writer.rs"), expression).unwrap();
        let refused = verify(&root, &[]);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused.as_ref().is_err_and(|why| why.contains("src/new/writer.rs")), "a write open spelled `{expression}` was not measured: {refused:?}");
    }
}
