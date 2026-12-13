#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

const RAW: &[&str] = &["sanitize_project_path", "Partitions::key_of", "key_of("];

const ALLOWED: &[(&str, &str)] = &[
    (
        "memory/mod.rs",
        "declares it, and is the one place that turns a project path into a key, \
         where the agent prefix is escaped",
    ),
    (
        "agents/mod.rs",
        "keys an agent's own partition, which is the prefix a project is escaped \
         away from, so it must not be escaped itself",
    ),
    (
        "agents/identity.rs",
        "refuses a name that would not survive the mapping, which is what makes \
         the mapping injective over names",
    ),
];

fn names_it(body: &str, raw: &str) -> bool {
    let mut from = 0;
    while let Some(at) = body[from..].find(raw) {
        let at = from + at;
        let before = body[..at].chars().next_back();
        if !before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return true;
        }
        from = at + raw.len();
    }
    false
}

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("the source at {} is readable: {err}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| panic!("an entry under {}: {err}", dir.display()));
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn product(path: &Path) -> String {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("{} is readable: {err}", path.display()));
    source::strip_test_blocks(&text)
}

fn relative(path: &Path) -> String {
    path.strip_prefix(src_root())
        .unwrap_or(path)
        .display()
        .to_string()
}

#[test]
fn only_the_places_that_key_a_partition_map_a_path_themselves() {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    files.sort();
    assert!(
        files.len() > 100,
        "the walk came to {} source files, so it is reading nothing",
        files.len()
    );

    let mut strangers: Vec<String> = Vec::new();
    let mut allowed_seen = 0;
    for path in &files {
        let rel = relative(path);
        let body = product(path);
        if !RAW.iter().any(|raw| names_it(&body, raw)) {
            continue;
        }
        match ALLOWED.iter().any(|(name, _)| *name == rel) {
            true => allowed_seen += 1,
            false => strangers.push(rel),
        }
    }

    assert!(
        strangers.is_empty(),
        "a project path is turned into a memory key without escaping the prefix \
         an agent's own partition uses, so a project whose path maps onto \
         `agent_<name>` reads that agent's memory. Call `memory::project_partition_key`:\n  {}",
        strangers.join("\n  ")
    );
    assert_eq!(
        allowed_seen,
        ALLOWED.len(),
        "one of the places allowed to map a path itself no longer does, so this \
         gate is guarding a caller that is not there"
    );
}

#[test]
fn control_a_project_path_that_lands_on_the_agent_prefix_is_moved_off_it() {
    let onto = format!("/{}scout", resolute::memory::AGENT_PARTITION_PREFIX);
    let raw = resolute::memory::sanitize_project_path(&onto);
    assert!(
        raw.starts_with(resolute::memory::AGENT_PARTITION_PREFIX),
        "the fixture path no longer maps onto the agent prefix, so nothing below \
         is measuring the escape: {raw}"
    );

    let keyed = resolute::memory::legacy_project_path_key(&onto);
    assert_ne!(
        keyed, raw,
        "a project path that maps onto the agent prefix was keyed straight onto it"
    );
    assert!(
        !keyed.starts_with(resolute::memory::AGENT_PARTITION_PREFIX),
        "the escaped key still starts with the prefix an agent's partition uses: \
         {keyed}"
    );

    struct Held(PathBuf);
    impl Drop for Held {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let held = Held(resolute::storage::scratch::root().join(resolute::session::live::new_id()));
    let layout = resolute::storage::Layout::at(&held.0);
    assert_ne!(
        resolute::memory::project_dir(&layout, &onto),
        resolute::agents::Partitions::agent_dir(&layout, "scout"),
        "a project reaches an agent's partition"
    );
}
