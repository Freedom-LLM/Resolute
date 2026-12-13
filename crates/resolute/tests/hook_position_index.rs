#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn str_constants() -> std::collections::BTreeMap<String, String> {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    let mut out = std::collections::BTreeMap::new();
    for file in &files {
        let text = reads::must_read(file);
        for line in text.lines() {
            let trimmed = line
                .trim()
                .trim_start_matches("pub ")
                .trim_start_matches("pub(crate) ");
            let Some(rest) = trimmed.strip_prefix("const ") else {
                continue;
            };
            let Some((name, tail)) = rest.split_once(':') else {
                continue;
            };
            let Some((_, value)) = tail.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_end_matches(';').trim();
            if let Some(inner) = value.strip_prefix('"')
                && let Some(end) = inner.find('"')
            {
                out.insert(name.trim().to_string(), inner[..end].to_string());
            }
        }
    }
    out
}

fn fired_positions() -> BTreeSet<String> {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();

    let constants = str_constants();
    let mut found = BTreeSet::new();
    for file in &files {
        let text = reads::must_read(file);
        let product = source::strip_test_blocks(&text);
        let mut in_call = false;
        for line in product.lines() {
            if line.contains("fire_hooks_at(") {
                in_call = true;
                continue;
            }
            if !in_call {
                continue;
            }
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix('"')
                && let Some(end) = rest.find('"')
            {
                found.insert(rest[..end].to_string());
                in_call = false;
                continue;
            }
            let candidate = trimmed.trim_end_matches(',');
            if let Some(ident) = candidate.rsplit("::").next()
                && ident
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())
                && !ident.is_empty()
                && let Some(value) = constants.get(ident)
            {
                found.insert(value.clone());
                in_call = false;
                continue;
            }
            if trimmed.starts_with(')') {
                in_call = false;
            }
        }
    }
    found
}

#[test]
fn the_scanner_finds_the_positions_this_build_is_known_to_fire_at() {
    let fired = fired_positions();
    assert!(
        fired.len() > 15,
        "the scanner read {} position(s) out of src/, which is too few to be \
         reading the tree correctly: {fired:?}",
        fired.len()
    );
    for known in ["pre_tool_call", "session_start", "session_end"] {
        assert!(
            fired.contains(known),
            "the scanner missed `{known}`, which is wired"
        );
    }
}

#[test]
fn every_position_the_product_fires_at_is_in_the_index() {
    let fired = fired_positions();
    assert!(
        fired.len() > 15,
        "the scan found {} positions the product fires at, so it is reading \
         nothing and would report every position as listed",
        fired.len()
    );
    let listed: BTreeSet<String> = resolute::hooks::FIRING_POSITIONS
        .iter()
        .map(|e| e.to_string())
        .collect();

    let missing: Vec<&String> = fired.difference(&listed).collect();
    assert!(
        missing.is_empty(),
        "these positions are wired and `hooks::FIRING_POSITIONS` does not list \
         them, so `resolute hooks list` tells an operator they never fire: \
         {missing:?}"
    );
}

#[test]
fn every_position_the_index_claims_is_really_wired() {
    let fired = fired_positions();
    let listed: BTreeSet<String> = resolute::hooks::FIRING_POSITIONS
        .iter()
        .map(|e| e.to_string())
        .collect();

    let claimed: Vec<&String> = listed.difference(&fired).collect();
    assert!(
        claimed.is_empty(),
        "`hooks::FIRING_POSITIONS` claims these fire and no `fire_hooks_at` call \
         in src/ passes them, so an operator is told a hook will run when it \
         will not: {claimed:?}"
    );
}

#[test]
fn every_position_named_is_one_the_hook_system_declares() {
    let declared: BTreeSet<&str> = resolute::hooks::positions().into_iter().collect();
    for event in resolute::hooks::FIRING_POSITIONS {
        assert!(
            declared.contains(event),
            "`{event}` fires and `hooks::positions` does not declare it"
        );
    }
}

#[test]
fn the_dormant_list_is_the_declared_positions_minus_the_wired_ones() {
    let declared: BTreeSet<&str> = resolute::hooks::positions().into_iter().collect();
    let dormant: BTreeSet<&str> = resolute::hooks::dormant_positions().into_iter().collect();

    for event in &declared {
        assert_eq!(
            dormant.contains(event),
            !resolute::hooks::position_fires(event),
            "`{event}` is in the dormant list and fires, or fires and is not in it"
        );
    }
    let wired = declared.len() - dormant.len();
    assert_eq!(
        wired,
        resolute::hooks::FIRING_POSITIONS.len(),
        "a declared position is neither wired nor dormant"
    );
}
