#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};

const NEWER_THAN_THE_OLDEST_BROWSER_THE_BUILD_TARGETS: &[(&str, &str)] = &[
    (".at(", "Array and String at, Safari 15.4"),
    ("Object.hasOwn(", "Object.hasOwn, Safari 15.4"),
    (".findLast(", "Array findLast, Safari 15.4"),
    (".findLastIndex(", "Array findLastIndex, Safari 15.4"),
    ("structuredClone(", "structuredClone, Safari 15.4"),
    ("randomUUID(", "crypto.randomUUID, Safari 15.4"),
    (".toSorted(", "Array toSorted, Safari 16"),
    (".toReversed(", "Array toReversed, Safari 16"),
    (".toSpliced(", "Array toSpliced, Safari 16"),
    ("Object.groupBy(", "Object.groupBy, Safari 17.4"),
    ("Map.groupBy(", "Map.groupBy, Safari 17.4"),
    ("Array.fromAsync(", "Array.fromAsync, Safari 16.4"),
    ("Promise.withResolvers(", "Promise.withResolvers, Safari 17.4"),
    (".isWellFormed(", "String isWellFormed, Safari 16.4"),
    (".toWellFormed(", "String toWellFormed, Safari 16.4"),
];

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root").to_path_buf()
}

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "ts" || ext == "tsx") {
            out.push((path.display().to_string(), reads::must_read(&path)));
        }
    }
}

fn calls_in(named: &str, text: &str) -> Vec<String> {
    NEWER_THAN_THE_OLDEST_BROWSER_THE_BUILD_TARGETS
        .iter()
        .filter(|(call, _)| text.contains(call))
        .map(|(call, why)| format!("{named}: {call} ({why})"))
        .collect()
}

#[test]
fn the_page_calls_nothing_the_oldest_browser_its_build_targets_lacks() {
    let root = repository_root();
    let mut held = Vec::new();
    sources(&root.join("dashboard/src"), &mut held);
    assert!(held.len() > 20, "the walk read {} page source file(s), so a newer call would go unread", held.len());
    let bundle = root.join("crates/resolute/assets/dashboard/assets/index.js");
    held.push((bundle.display().to_string(), reads::must_read(&bundle)));
    let found: Vec<String> = held.iter().flat_map(|(named, text)| calls_in(named, text)).collect();
    assert!(
        found.is_empty(),
        "vite builds for the browsers in its default target (Safari 14 among them) and lowers syntax, but adds no missing \
         function, so on an older tablet each of these throws and the page stops drawing:\n  {}",
        found.join("\n  ")
    );
}

#[test]
fn control_a_newer_call_is_seen_and_an_ordinary_one_is_not() {
    assert_eq!(calls_in("planted", "const last = rows.at(-1)").len(), 1);
    assert_eq!(calls_in("planted", "if (Object.hasOwn(row, 'id')) {}").len(), 1);
    assert!(calls_in("planted", "const last = rows[rows.length - 1]; rows.find((row) => row.id)").is_empty());
}
