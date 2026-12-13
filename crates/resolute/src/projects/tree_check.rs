use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) mode: String,
    pub(crate) kind: String,
    pub(crate) oid: String,
    pub(crate) path: String,
}

const GITLINK: &str = "160000";
const SYMLINK: &str = "120000";
const ATTRIBUTES: &str = ".gitattributes";
const NEVER_TRACKED: [&str; 2] = [".lfsconfig", ".gitmodules"];
const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];

pub(crate) fn parse_listing(raw: &[u8]) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for record in raw.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
        let text = std::str::from_utf8(record).map_err(|_| "A tree entry's path is not UTF-8, so it cannot be checked. The submitter must rename it.".to_string())?;
        let Some((head, path)) = text.split_once('\t') else {
            return Err(format!("A tree entry `{text}` has no path. The submission is refused unread."));
        };
        let mut fields = head.split(' ');
        let (Some(mode), Some(kind), Some(oid), None) = (fields.next(), fields.next(), fields.next(), fields.next()) else {
            return Err(format!("A tree entry `{head}` is not mode, type and object. The submission is refused unread."));
        };
        entries.push(Entry { mode: mode.into(), kind: kind.into(), oid: oid.into(), path: path.into() });
    }
    Ok(entries)
}

fn folded(component: &str) -> String {
    let trimmed = component.trim_end_matches(['.', ' ']);
    trimmed.nfc().collect::<String>().to_lowercase().nfc().collect()
}

fn short_alias_of(component: &str, of: &str) -> bool {
    let Some((stem, number)) = component.split_once('~') else { return false; };
    !number.is_empty() && number.chars().all(|digit| digit.is_ascii_digit())
        && stem.len() <= 6 && !stem.is_empty()
        && of.trim_start_matches('.').starts_with(stem)
}

pub(crate) fn spells(component: &str, of: &str) -> bool {
    let folded = folded(component);
    folded == of || short_alias_of(&folded, of)
}

pub(crate) fn lies_under(path: &str, folder: &str) -> bool {
    path.split('/').next().is_some_and(|first| spells(first, folder))
}

pub(crate) fn carries_git_configuration(path: &str) -> bool {
    path.split('/').any(|component| spells(component, ATTRIBUTES) || NEVER_TRACKED.iter().any(|never| spells(component, never)))
}

fn refused(path: &str, why: &str) -> String {
    format!("Tree entry `{path}` is refused: {why}. The submitter must remove or rename it; nothing from this tree was checked out.")
}

fn entry_refusal(entry: &Entry, attributes_blob: &str) -> Option<String> {
    let path = entry.path.as_str();
    if entry.mode == GITLINK || entry.kind == "commit" { return Some(refused(path, "it is a gitlink to another repository")); }
    if entry.mode == SYMLINK { return Some(refused(path, "it is a symbolic link")); }
    if path.is_empty() || path.starts_with('/') || path.contains('\\') { return Some(refused(path, "its path is absolute or not a plain relative path")); }
    let components: Vec<&str> = path.split('/').collect();
    let last = components.len() - 1;
    for (at, component) in components.iter().enumerate() {
        if component.is_empty() || *component == "." || *component == ".." { return Some(refused(path, "its path steps outside or around the tree")); }
        if component.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')) { return Some(refused(path, "its name holds a character a platform reserves")); }
        if spells(component, ".git") { return Some(refused(path, "it names a .git folder")); }
        let base = folded(component);
        let stem = base.split('.').next().unwrap_or_default();
        if RESERVED.contains(&stem) || (stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.as_bytes()[3].is_ascii_digit()) {
            return Some(refused(path, "its name is reserved on some platforms"));
        }
        if NEVER_TRACKED.iter().any(|never| spells(component, never)) { return Some(refused(path, "Resolute never tracks this file")); }
        if spells(component, ATTRIBUTES) && !(at == last && at == 0 && entry.oid == attributes_blob) {
            return Some(refused(path, "only Resolute's own attributes file, at the root, is tracked"));
        }
    }
    None
}

pub(crate) fn tree_refusal(entries: &[Entry], attributes_blob: &str) -> Option<String> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for entry in entries {
        if let Some(why) = entry_refusal(entry, attributes_blob) { return Some(why); }
        let key = entry.path.split('/').map(folded).collect::<Vec<_>>().join("/");
        if let Some(earlier) = seen.insert(key, &entry.path) {
            return Some(refused(&entry.path, &format!("it collides with `{earlier}` on a platform that folds case or normalizes names")));
        }
    }
    None
}

#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn scope_refusal(old: &[Entry], new: &[Entry], may_write: impl Fn(&str) -> bool) -> Option<String> {
    let before: BTreeMap<&str, (&str, &str)> = old.iter().map(|entry| (entry.path.as_str(), (entry.mode.as_str(), entry.oid.as_str()))).collect();
    let after: BTreeMap<&str, (&str, &str)> = new.iter().map(|entry| (entry.path.as_str(), (entry.mode.as_str(), entry.oid.as_str()))).collect();
    let touched = before.keys().chain(after.keys()).filter(|path| before.get(*path) != after.get(*path));
    for path in touched {
        if !may_write(path) {
            return Some(format!("Tree entry `{path}` changed outside this member's write scope. The submitter must keep the change inside the folders the owner granted, or the owner widens that scope."));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";

    fn entry(mode: &str, path: &str) -> Entry {
        Entry { mode: mode.into(), kind: if mode == "040000" { "tree" } else if mode == GITLINK { "commit" } else { "blob" }.into(), oid: "0123456789abcdef0123456789abcdef01234567".into(), path: path.into() }
    }

    fn refused_alone(extra: Entry) -> Option<String> {
        tree_refusal(&[entry("100644", "src/main.rs"), extra], OURS)
    }

    #[test]
    fn control_an_ordinary_tree_and_resolutes_own_attributes_pass() {
        let mut attributes = entry("100644", ".gitattributes");
        attributes.oid = OURS.into();
        assert_eq!(tree_refusal(&[entry("100644", "src/main.rs"), entry("100755", "tools/run.sh"), entry("100644", "docs/notes.md"), attributes], OURS), None);
    }

    #[test]
    fn every_refused_shape_is_refused_and_named() {
        let mut nested_ours = entry("100644", "docs/.gitattributes");
        nested_ours.oid = OURS.into();
        let rows: Vec<(&str, Entry)> = vec![
            ("a changed root attributes file", entry("100644", ".gitattributes")),
            ("an attributes file below the root", nested_ours),
            ("an attributes file spelled with a trailing dot", entry("100644", ".GitAttributes.")),
            ("an lfs configuration", entry("100644", ".lfsconfig")),
            ("an lfs configuration with a trailing space", entry("100644", "a/.LFSCONFIG ")),
            ("a submodule list", entry("100644", ".gitmodules")),
            ("a submodule list by its short name", entry("100644", "GITMOD~1")),
            ("a gitlink", entry(GITLINK, "vendor/lib")),
            ("a symbolic link", entry(SYMLINK, "link")),
            ("an absolute path", entry("100644", "/etc/passwd")),
            ("a traversing path", entry("100644", "a/../../out")),
            ("an empty component", entry("100644", "a//b")),
            ("a .git component", entry("100644", "x/.git/config")),
            ("a .git component in another case", entry("100644", ".GIT/hooks/pre-commit")),
            ("a .git short name", entry("100644", "GIT~1/config")),
            ("a reserved device name", entry("100644", "docs/con.txt")),
            ("a numbered reserved device name", entry("100644", "LPT1")),
            ("a reserved character", entry("100644", "notes:stream")),
            ("a backslash path", entry("100644", "a\\b")),
        ];
        for (what, extra) in rows {
            let path = extra.path.clone();
            let why = refused_alone(extra).unwrap_or_else(|| panic!("{what} was not refused"));
            assert!(why.contains(&format!("`{path}`")) && why.contains("submitter"), "{what}: {why}");
        }
    }

    #[test]
    fn names_that_fold_together_collide() {
        for (first, second) in [("README.md", "readme.md"), ("caf\u{e9}.txt", "cafe\u{301}.txt"), ("Docs/a", "docs/a")] {
            let why = tree_refusal(&[entry("100644", first), entry("100644", second)], OURS).unwrap_or_else(|| panic!("{first} and {second} did not collide"));
            assert!(why.contains("collides"), "{why}");
        }
        assert_eq!(tree_refusal(&[entry("100644", "a.md"), entry("100644", "b.md")], OURS), None, "the control failed: different names collided");
    }

    #[test]
    fn a_listing_parses_and_a_malformed_one_is_refused() {
        let raw = b"100644 blob 0123456789abcdef0123456789abcdef01234567\tsrc/a b.rs\x00160000 commit 0123456789abcdef0123456789abcdef01234567\tvendor\0";
        let parsed = parse_listing(raw).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].path, "src/a b.rs");
        assert_eq!(parsed[1].mode, GITLINK);
        assert!(parse_listing(b"100644 blob\tpath\0").is_err());
        assert!(parse_listing(b"no tab here\0").is_err());
        assert!(parse_listing(&[b'1', b' ', b'b', b' ', b'o', b'\t', 0xff, 0]).is_err());
    }

    #[test]
    fn write_scope_is_checked_against_both_trees_renames_included() {
        let inside = |path: &str| path.starts_with("docs/");
        let old = vec![entry("100644", "docs/a.md"), entry("100644", "src/main.rs")];
        let mut changed = entry("100644", "docs/a.md");
        changed.oid = "fedcba9876543210fedcba9876543210fedcba98".into();
        assert_eq!(scope_refusal(&old, &[changed, entry("100644", "src/main.rs")], inside), None, "the control failed: an in-scope change was refused");
        let renamed_out = vec![entry("100644", "docs/a.md"), entry("100644", "lib/main.rs")];
        let why = scope_refusal(&old, &renamed_out, inside).expect("a rename out of scope was accepted");
        assert!(why.contains("write scope"), "{why}");
        let deleted = vec![entry("100644", "docs/a.md")];
        assert!(scope_refusal(&old, &deleted, inside).is_some(), "a deletion outside scope was accepted");
        let mut mode_only = entry("100755", "src/main.rs");
        mode_only.oid = old[1].oid.clone();
        assert!(scope_refusal(&old, &[entry("100644", "docs/a.md"), mode_only], inside).is_some(), "a mode change outside scope was accepted");
    }
}
