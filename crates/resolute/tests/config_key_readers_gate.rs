#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

use resolute::config::schema::{Field, Ty};

const KNOWN_INERT: &[(&str, &str)] = &[];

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

fn declared(fields: &'static [Field], prefix: &str, out: &mut Vec<(String, &'static str)>) {
    for field in fields {
        let dotted = if prefix.is_empty() {
            field.key.to_string()
        } else {
            format!("{prefix}.{}", field.key)
        };
        match &field.ty {
            Ty::Table(inner) => declared(inner, &dotted, out),
            _ => out.push((dotted, field.key)),
        }
    }
}

fn sources() -> Vec<(String, String)> {
    let root = src_root();
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|path| {
            let rel = path.strip_prefix(&root).ok()?.display().to_string();
            let text = reads::must_read(path);
            Some((rel, source::strip_test_blocks(&text)))
        })
        .collect()
}

const DECLARATION: &str = "config/schema.rs";

fn has_reader(dotted: &str, leaf: &str, sources: &[(String, String)]) -> bool {
    let section = dotted.split_once('.').map(|(section, _)| section);
    let whole_key = format!("\"{dotted}\"");
    let bare_leaf = format!("\"{leaf}\"");
    sources.iter().any(|(rel, src)| {
        if rel == DECLARATION {
            return false;
        }
        if src.contains(&whole_key) || src.contains(&format!("\"{dotted}.")) {
            return true;
        }
        src.contains(&bare_leaf)
            && section.is_none_or(|section| src.contains(&format!("\"{section}.")))
    }) || the_page_reads(dotted)
}

fn the_page_reads(dotted: &str) -> bool {
    let asked = format!("'{dotted}'");
    front_end().iter().any(|source| source.contains(&asked))
}

fn front_end() -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .join("dashboard/src");
    let mut files = Vec::new();
    gather_front_end(&root, &mut files);
    assert!(
        files.len() > 20,
        "the walk found {} front-end source file(s), so a key the page reads would \
         read as one nothing reads",
        files.len()
    );
    files
}

fn gather_front_end(dir: &Path, out: &mut Vec<String>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            gather_front_end(&path, out);
            continue;
        }
        let named = path.to_string_lossy().to_string();
        if named.ends_with(".ts") || named.ends_with(".tsx") {
            out.push(reads::must_read(&path));
        }
    }
}

#[test]
fn every_declared_config_key_has_a_reader() {
    let sources = sources();
    assert!(
        sources.len() > 100,
        "the scan read {} source files, so it is reading nothing",
        sources.len()
    );

    let mut keys = Vec::new();
    declared(resolute::config::schema::ROOT, "", &mut keys);
    assert!(
        keys.len() > 100,
        "only {} keys walked out of the schema, so the walk is not descending",
        keys.len()
    );

    let inert: Vec<&str> = KNOWN_INERT.iter().map(|(key, _)| *key).collect();
    let mut unread: Vec<String> = Vec::new();
    for (dotted, leaf) in &keys {
        if has_reader(dotted, leaf, &sources) {
            continue;
        }
        if !inert.contains(&dotted.as_str()) {
            unread.push(dotted.clone());
        }
    }

    assert!(
        unread.is_empty(),
        "these config keys are declared, validated and offered to the operator \
         in the generated reference config, and nothing reads them - so writing \
         one changes nothing and the product says otherwise:\n  {}\n\n\
         A key counts as read when the whole key appears, when it is the prefix of \
         leaves a caller builds, or when its own leaf and its own quoted section both \
         appear. This walk asks only whether something READS the key; a key it passes \
         may still be stored, returned and acted on by nobody, and that is a separate \
         question it does not ask.",
        unread.join("\n  ")
    );

    let stale: Vec<&str> = KNOWN_INERT
        .iter()
        .filter(|(key, _)| {
            keys.iter()
                .find(|(dotted, _)| dotted == key)
                .is_some_and(|(dotted, leaf)| has_reader(dotted, leaf, &sources))
        })
        .map(|(key, _)| *key)
        .collect();
    assert!(
        stale.is_empty(),
        "these are listed as having no reader and now have one; take them off \
         the list: {stale:?}"
    );
    for (key, _) in KNOWN_INERT {
        assert!(
            keys.iter().any(|(dotted, _)| dotted == key),
            "`{key}` is listed as unread and the schema no longer declares it"
        );
    }
}

#[test]
fn control_the_resolver_finds_a_real_reader_and_misses_an_invented_key() {
    let sources = sources();

    assert!(
        has_reader("mcp_server.sse_port", "sse_port", &sources),
        "the resolver cannot see `settings.sse_port`, so its number is wrong"
    );
    assert!(
        has_reader(
            "limits.container_action_timeout_secs",
            "container_action_timeout_secs",
            &sources
        ),
        "the resolver cannot see `limits::container_action_timeout_secs(..)`"
    );
    assert!(
        !has_reader(
            "invented.key_no_source_mentions",
            "key_no_source_mentions",
            &sources
        ),
        "the resolver credits a key that appears nowhere, so every key would \
         look read and this gate would check nothing"
    );
    assert!(
        !has_reader("nowhere.enabled", "enabled", &sources),
        "a bare word that is a leaf somewhere else credits a key whose own section \
         appears nowhere, so the section is doing no work in the decision"
    );
}
