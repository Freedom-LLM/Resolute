#[path = "common/shipping.rs"]
mod shipping;

#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

fn crate_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn repository() -> PathBuf {
    crate_root()
        .parent()
        .and_then(Path::parent)
        .expect("the crate lives at <repository>/crates/resolute")
        .to_path_buf()
}

fn published_documents() -> Vec<PathBuf> {
    let root = shipping::repository();
    shipping::paths_ending_in(&[".md"])
        .into_iter()
        .map(|named| root.join(named))
        .collect()
}

fn offered_in(named: &str, text: &str) -> Vec<String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| line.to_lowercase().contains("telemetry"))
        .map(|(number, line)| format!("{named}:{}  {}", number + 1, line.trim()))
        .collect()
}

fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, ext, out);
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
}

fn product_source(path: &Path) -> String {
    source::strip_test_blocks(&reads::must_read(path))
}

const SURFACE: &[&str] = &[
    "resolute telemetry",
    "telemetry.enabled",
    "telemetry.upload_url",
    "telemetry_cmd",
    "crate::telemetry",
    "TELEMETRY ON",
    "dataset-card.json",
    "provenance gate",
];

#[test]
fn the_telemetry_surface_is_not_in_the_product() {
    let mut files = Vec::new();
    walk(&crate_root().join("src"), "rs", &mut files);
    assert!(
        files.len() >= 200,
        "only {} source files were walked, so this gate reads almost nothing",
        files.len()
    );

    let mut hits = Vec::new();
    for path in &files {
        for (number, line) in product_source(path).lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            if let Some(name) = SURFACE.iter().find(|n| line.contains(**n)) {
                hits.push(format!(
                    "{}:{}  {name}  {}",
                    path.strip_prefix(crate_root()).unwrap_or(path).display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "a telemetry surface is present in {} place(s). This runtime exports no \
         telemetry, and a leftover reference must not reintroduce one:\n  {}",
        hits.len(),
        hits.join("\n  ")
    );
}

#[test]
fn no_config_key_declares_a_telemetry_section() {
    let schema = std::fs::read_to_string(crate_root().join("src/config/schema.rs"))
        .expect("the config schema must be readable");
    let live: String = schema
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for name in ["\"telemetry\"", "\"upload_url\"", "TELEMETRY"] {
        assert!(
            !live.contains(name),
            "the config schema declares {name}. A declaration here is all it \
             takes for the loader to accept the key back."
        );
    }
    assert!(
        live.matches("field").count() > 50,
        "the config schema was not read, so the check above saw nothing"
    );
}

#[test]
fn the_shipped_documentation_does_not_offer_it() {
    let docs = published_documents();
    assert!(
        docs.len() >= 10,
        "only {} published documents were read, so this walk sees almost nothing",
        docs.len()
    );
    for named in [
        "ARCHITECTURE.md",
        "README.md",
        "SECURITY.md",
        "docs/manual.md",
    ] {
        assert!(
            docs.iter().any(|path| path.ends_with(named)),
            "{named} publishes and this walk does not reach it"
        );
    }

    let root = repository();
    let mut hits = Vec::new();
    for path in &docs {
        let named = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        hits.extend(offered_in(&named, &reads::must_read(path)));
    }
    assert!(
        hits.is_empty(),
        "published documentation names telemetry in {} place(s). A document that \
         names it is where it gets rebuilt from, and a denial that names it \
         teaches the reader the word belongs here. Say what the build does with \
         an operator's data instead:\n  {}",
        hits.len(),
        hits.join("\n  ")
    );
}

#[test]
fn control_the_telemetry_scans_would_catch_a_return() {
    let planted = [
        "    let out = resolute telemetry status;",
        "    cfg.get(\"telemetry.enabled\")",
        "use crate::telemetry::export;",
        "    write(\"dataset-card.json\")",
    ];
    for line in planted {
        assert!(
            SURFACE.iter().any(|n| line.contains(*n)),
            "the surface list would not catch: {line}"
        );
    }
    let innocent = "// this runtime exports no telemetry.";
    assert!(
        innocent.trim_start().starts_with("//"),
        "the explanation must be skippable as a comment"
    );

    let mut files = Vec::new();
    walk(&crate_root().join("src"), "rs", &mut files);
    assert!(files.iter().any(|p| p.ends_with("config/schema.rs")));
    assert!(files.iter().any(|p| p.ends_with("main.rs")));
}

#[test]
fn control_a_document_that_offers_it_is_reported_with_its_line() {
    let planted = "# Architecture\n\nA map of the codebase.\n\n\
                   Opt-in Telemetry uploads the event log once a day.\n";
    let found = offered_in("ARCHITECTURE.md", planted);
    assert_eq!(
        found.len(),
        1,
        "the document predicate missed a line that offers it: {found:?}"
    );
    assert!(
        found[0].starts_with("ARCHITECTURE.md:5"),
        "the line reported is not the line it was planted on: {}",
        found[0]
    );
    assert!(
        offered_in(
            "README.md",
            "A map of the codebase.\nNothing is uploaded.\n"
        )
        .is_empty(),
        "the document predicate reports a document that offers nothing"
    );
}

#[test]
fn control_the_document_walk_reaches_outside_the_crate() {
    let root = repository();
    let outside: Vec<PathBuf> = published_documents()
        .into_iter()
        .filter(|path| !path.starts_with(root.join("crates")))
        .collect();
    assert!(
        outside.len() >= 3,
        "only {} published document(s) sit outside the crate, so the walk proves \
         nothing about the repository a reader clones",
        outside.len()
    );
    for path in &outside {
        assert!(
            !reads::must_read(path).is_empty(),
            "{} reads as empty, so a line planted in it would go unseen",
            path.display()
        );
    }
}
