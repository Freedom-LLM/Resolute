#[path = "common/source.rs"]
mod source;

use std::collections::BTreeMap;
use std::path::Path;

type ReviewedRead = (String, String, String);
type ReadInventory = BTreeMap<(String, String), usize>;

fn raw_read(line: &str) -> bool {
    if line.starts_with("pub(crate) fn read_record_") && line.split_once('{').is_some_and(|(_, body)| body.trim().is_empty()) { return false; }
    if ["pub fn read_regular(", "pub fn read_regular_text(", "pub(crate) fn read_regular("].iter().any(|definition| line.starts_with(definition)) && line.split_once('{').is_some_and(|(_, body)| body.trim().is_empty()) { return false; }
    ["fs::read_to_string(", "fs::read(", "read_to_end(", "read_to_string(", "read_record_file(", "read_record_text(", "read_record_bytes(", "from_reader(", "read_regular(", "read_regular_text("].iter().any(|needle| line.contains(needle))
}

fn buffered_names(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| line.contains("BufReader::new(") || line.contains("BufReader::with_capacity("))
        .filter_map(|line| line.strip_prefix("let ").map(|rest| rest.trim_start_matches("mut ")))
        .map(|rest| rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>())
        .filter(|name| !name.is_empty())
        .collect()
}

fn a_whole_stream_of_lines(line: &str, buffered: &[String]) -> bool {
    line.contains(".lines()") && (line.contains("BufReader") || buffered.iter().any(|name| line.contains(&format!("{name}.lines()"))))
}

fn inventory(root: &Path, directory: &Path, found: &mut ReadInventory, files: &mut usize) {
    let mut entries: Vec<_> = std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(!metadata.file_type().is_symlink(), "a source walk cannot follow {}", path.display());
        if metadata.is_dir() {
            inventory(root, &path, found, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            *files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            let production = source::calls_on_one_line(&source::strip_test_blocks(&text));
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            let buffered = buffered_names(&production);
            for line in production.lines().map(str::trim).filter(|line| raw_read(line) || a_whole_stream_of_lines(line, &buffered)) {
                *found.entry((relative.to_string(), line.to_string())).or_default() += 1;
            }
        }
    }
}

fn verify(root: &Path, reviewed: &[ReviewedRead]) -> Result<(usize, usize), String> {
    let mut expected = ReadInventory::new();
    for (file, expression, why) in reviewed {
        if why.trim().is_empty() { return Err(format!("{file}: {expression} has no reason for reading whole")); }
        *expected.entry((file.clone(), expression.clone())).or_default() += 1;
    }
    let mut found = ReadInventory::new();
    let mut files = 0;
    inventory(root, &root.join("src"), &mut found, &mut files);
    let mut errors = Vec::new();
    for (read, count) in &found {
        let allowed = expected.get(read).copied().unwrap_or_default();
        if *count != allowed { errors.push(format!("{}: {} occurs {count} times, with {allowed} reviewed", read.0, read.1)); }
    }
    for read in expected.keys().filter(|read| !found.contains_key(*read)) {
        errors.push(format!("{}: {} is listed but no longer read", read.0, read.1));
    }
    if !errors.is_empty() { return Err(errors.join("\n")); }
    Ok((files, found.values().sum()))
}

#[test]
fn the_read_census_covers_every_source_directory() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let reviewed: Vec<ReviewedRead> = serde_json::from_str(include_str!("fixtures/whole_file_reads.json")).unwrap();
    let (files, reads) = verify(root, &reviewed).unwrap_or_else(|why| panic!("Unreviewed whole-file reads:\n{why}\nUse the bounded house reader for controlled input. Every intentional owned read is listed with its expression and reason."));
    assert!(files > 11 && reads > 0, "the source walk measured too little: {files} files, {reads} reads");
    eprintln!("walked {files} Rust source files and measured {reads} explicitly reviewed whole-file read expressions");
}

#[test]
fn a_read_added_in_a_new_source_directory_is_not_invisible() {
    let root = resolute::storage::scratch::root().join(format!("source-read-census-{}", resolute::session::live::new_id()));
    std::fs::create_dir_all(root.join("src/new/nested")).unwrap();
    let expression = "std::fs::read(path)";
    std::fs::write(root.join("src/new/nested/reader.rs"), expression).unwrap();
    let unlisted = verify(&root, &[]).unwrap_err();
    assert!(unlisted.contains("src/new/nested/reader.rs") && unlisted.contains(expression));
    let reviewed = vec![("src/new/nested/reader.rs".into(), expression.into(), "a daemon-owned record read deliberately in full".into())];
    assert_eq!(verify(&root, &reviewed).unwrap(), (1, 1));
    std::fs::write(root.join("src/new/nested/reader.rs"), "std::fs::read(other)").unwrap();
    assert!(verify(&root, &reviewed).is_err(), "a different read was hidden behind an unchanged total count");
    let unexplained = vec![("src/new/nested/reader.rs".into(), "std::fs::read(other)".into(), String::new())];
    assert!(verify(&root, &unexplained).unwrap_err().contains("no reason"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_house_record_reader_added_in_a_new_directory_is_measured() {
    for expression in ["atomic::read_record_file(path)", "atomic::read_record_text(path)", "atomic::read_record_bytes(reader, path)", "serde_json::from_reader(file)"] {
        let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
        std::fs::create_dir_all(root.join("src/new")).unwrap();
        std::fs::write(root.join("src/new/reader.rs"), expression).unwrap();
        let refused = verify(&root, &[]);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused.is_err(), "the census missed {expression}");
    }
}

#[test]
fn a_whole_file_read_line_by_line_through_a_buffered_reader_is_measured() {
    for planted in [
        "let lines: Vec<String> = std::io::BufReader::new(std::fs::File::open(path)?).lines().collect::<Result<_, _>>()?;",
        "let reader = std::io::BufReader::new(file);\nlet lines: Vec<String> = reader.lines().map_while(Result::ok).collect();",
    ] {
        let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
        std::fs::create_dir_all(root.join("src/new")).unwrap();
        std::fs::write(root.join("src/new/reader.rs"), planted).unwrap();
        let refused = verify(&root, &[]);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused.as_ref().is_err_and(|why| why.contains(".lines()")), "a whole controlled file collected line by line through a BufReader was not measured: {planted} -> {refused:?}");
    }
    let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
    std::fs::create_dir_all(root.join("src/new")).unwrap();
    std::fs::write(root.join("src/new/reader.rs"), "for line in text.lines() { count += 1; }").unwrap();
    let plain = verify(&root, &[]);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(plain, Ok((1, 0)), "the control failed: the lines of a string already in memory were taken as a read");
}

#[test]
fn a_record_reader_declaration_does_not_hide_a_read_in_its_body() {
    let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
    std::fs::create_dir_all(root.join("src/new")).unwrap();
    std::fs::write(root.join("src/new/reader.rs"), "pub(crate) fn read_record_example() { let _ = std::fs::read(\"input\"); if true {\n}\n}\n").unwrap();
    let refused = verify(&root, &[]);
    std::fs::remove_dir_all(root).unwrap();
    assert!(refused.is_err(), "a declaration hid the whole-file read in its body");
}

#[test]
fn a_read_spelled_with_space_before_its_parenthesis_is_measured() {
    for planted in ["std::fs::read\n(path)", "atomic::read_regular (path)", "std::fs :: read_to_string(path)", "file\n    .read_to_end (&mut bytes)"] {
        let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
        std::fs::create_dir_all(root.join("src/new")).unwrap();
        std::fs::write(root.join("src/new/reader.rs"), planted).unwrap();
        let refused = verify(&root, &[]);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused.as_ref().is_err_and(|why| why.contains("src/new/reader.rs")), "a whole-file read spelled `{planted}` was not measured: {refused:?}");
    }
}

#[test]
fn a_test_only_parameter_does_not_hide_the_production_body_after_it() {
    for parameter in ["#[cfg(test)] checked: impl FnOnce(),", "#[cfg(test)] mut checked: impl FnMut(),", "#[cfg(any(test, debug_assertions))] checked: &dyn Fn(),"] {
        let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
        std::fs::create_dir_all(root.join("src/new")).unwrap();
        std::fs::write(root.join("src/new/reader.rs"), format!("pub fn load(\n    path: &Path,\n    {parameter}\n) -> Vec<u8> {{\n    std::fs::read(path).unwrap()\n}}\n")).unwrap();
        let refused = verify(&root, &[]);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refused.as_ref().is_err_and(|why| why.contains("std::fs::read(path)")), "the production body after `{parameter}` was dropped as test code: {refused:?}");
    }
    let root = resolute::storage::scratch::root().join(resolute::session::live::new_id());
    std::fs::create_dir_all(root.join("src/new")).unwrap();
    std::fs::write(root.join("src/new/reader.rs"), "#[cfg(test)]\nfn only_in_tests(path: &Path) -> Vec<u8> {\n    std::fs::read(path).unwrap()\n}\n").unwrap();
    let control = verify(&root, &[]);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(control, Ok((1, 0)), "the control failed: a test-only function was read as production");
}
