#[path = "common/reads.rs"]
mod reads;

fn text_of_a_file_that_holds_text(path: &std::path::Path) -> Option<String> {
    String::from_utf8(reads::must_read_bytes(path)).ok()
}

#[path = "common/source.rs"]
mod source;

use std::collections::BTreeSet;
use std::path::PathBuf;

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn table() -> BTreeSet<String> {
    resolute::cli::providers::PROVIDERS
        .iter()
        .map(|p| p.key.to_string())
        .collect()
}

fn names_in_the_manual_sentence(text: &str) -> Option<BTreeSet<String>> {
    let marker = "takes the same provider names as `model.backend` in configuration:";
    let at = text.find(marker)?;
    let rest = &text[at + marker.len()..];
    let sentence = rest.split('.').next()?;
    Some(
        sentence
            .split(',')
            .map(|part| part.trim().trim_start_matches("and ").trim().to_string())
            .filter(|part| !part.is_empty())
            .collect(),
    )
}

fn ids_in_block(source: &str, block: &str) -> BTreeSet<String> {
    let at = source.find(block).unwrap_or_else(|| panic!("`{block}` is nowhere in the file"));
    let body = &source[at..];
    let end = body.find("];").expect("the block closes");
    body[..end]
        .split("Choice::")
        .skip(1)
        .filter_map(|call| call.split('"').nth(1).map(str::to_string))
        .collect()
}

#[test]
fn the_manual_names_exactly_the_providers_the_build_offers() {
    let manual = reads::must_read(&crate_root().join("docs/manual.md"));
    let named = names_in_the_manual_sentence(&manual)
        .expect("the manual still has the sentence that lists provider names");
    assert!(named.len() >= 10, "the sentence parsed to {named:?}, which is not a roster");
    let offered = table();
    let missing: Vec<_> = offered.difference(&named).collect();
    let invented: Vec<_> = named.difference(&offered).collect();
    assert!(
        missing.is_empty() && invented.is_empty(),
        "docs/manual.md lists providers by hand and it disagrees with the table \
         `models add --backend` accepts: not in the manual {missing:?}; in the manual \
         but not offered {invented:?}"
    );
}

#[test]
fn control_the_manual_parse_sees_a_name_the_build_does_not_offer() {
    let planted = "x takes the same provider names as `model.backend` in configuration: openrouter, openai, and nonesuch. The rest.";
    let named = names_in_the_manual_sentence(planted).expect("parses");
    assert!(named.contains("nonesuch") && named.contains("openai") && named.len() == 3, "{named:?}");
}

#[test]
fn the_wizard_offers_only_providers_the_build_serves_and_its_menu_matches_its_table() {
    let offered = table();
    let wizard: BTreeSet<String> = resolute::setup::model::PROVIDERS
        .iter()
        .map(|p| p.id.to_string())
        .collect();
    let unserved: Vec<_> = wizard.difference(&offered).collect();
    assert!(unserved.is_empty(), "the first-run wizard offers providers the build cannot serve: {unserved:?}");
    let source = reads::must_read(&crate_root().join("src/setup/model.rs"));
    let mut menu = ids_in_block(&source, "const PROVIDER_MENU: &[Choice] = &[");
    menu.remove("skip");
    assert_eq!(
        menu, wizard,
        "the wizard's menu and its provider table are two hand-kept copies in the same file and they disagree"
    );
}

#[test]
fn every_copy_of_the_roster_is_named_here() {
    let copies = [
        "src/cli/providers.rs",
        "src/setup/model.rs",
        "docs/manual.md",
    ];
    for rel in copies {
        let text = reads::must_read(&crate_root().join(rel));
        assert!(text.contains("deepseek") || text.contains("DeepSeek"), "{rel} no longer carries the roster this gate walks; update the walk");
    }
    let mut elsewhere = Vec::new();
    for dir in ["src", "docs", "../../dashboard/src"] {
        let root = crate_root().join(dir);
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            for entry in reads::absent_or_list(&dir) {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n == "node_modules") { continue; }
                    stack.push(path);
                    continue;
                }
                let rel = path.strip_prefix(crate_root()).unwrap_or(&path).to_string_lossy().into_owned();
                if copies.iter().any(|c| rel.ends_with(c)) { continue; }
                let Some(source_text) = text_of_a_file_that_holds_text(&path) else {
                    continue;
                };
                let text = source::strip_test_blocks(&source_text);
                if text.contains("api.deepseek.com") || text.contains("\"deepseek\"") || text.contains("DeepSeek") {
                    elsewhere.push(rel);
                }
            }
        }
    }
    assert!(
        elsewhere.is_empty(),
        "the provider roster has grown another copy; removing a provider would now be a hunt again: {elsewhere:?}"
    );
}
