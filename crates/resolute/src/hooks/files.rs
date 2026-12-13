use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const FILE_CHANGED_EVENT: &str = "on_file_changed";

pub const LOOKED_AT_MOST: usize = 100_000;

pub const NAMED_AT_MOST: usize = 200;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    files: BTreeMap<PathBuf, (u64, u128)>,
    incomplete: bool,
}

pub fn look_over(project: &Path) -> Seen {
    let mut seen = Seen::default();
    let mut pending = vec![project.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok((folder, names)) = crate::storage::listing::HeldFolder::opened_at(&dir).and_then(|folder| folder.names_inside().map(|names| (folder, names))) else {
            seen.incomplete = true;
            continue;
        };
        for entry in names {
            let Ok(entry) = entry else {
                seen.incomplete = true;
                continue;
            };
            if seen.files.len() >= LOOKED_AT_MOST {
                seen.incomplete = true;
                return seen;
            }
            let Ok(meta) = folder.described(&entry) else {
                seen.incomplete = true;
                continue;
            };
            if meta.is_dir {
                if entry != ".git" {
                    pending.push(dir.join(&entry));
                }
                continue;
            }
            let path = dir.join(&entry);
            let relative = path.strip_prefix(project).unwrap_or(&path).to_path_buf();
            seen.files.insert(relative, (meta.size, meta.modified_since_the_epoch));
        }
    }
    seen
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub created: Vec<String>,
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    pub incomplete: bool,
}

pub fn changed_between(before: &Seen, after: &Seen) -> Changes {
    let incomplete = before.incomplete || after.incomplete;
    let name = |path: &PathBuf| path.display().to_string();
    let changed = after
        .files
        .iter()
        .filter(|(path, now)| before.files.get(*path).is_some_and(|then| then != *now))
        .map(|(path, _)| name(path))
        .collect();
    let (created, deleted) = match incomplete {
        true => (Vec::new(), Vec::new()),
        false => (
            after
                .files
                .keys()
                .filter(|path| !before.files.contains_key(*path))
                .map(name)
                .collect(),
            before
                .files
                .keys()
                .filter(|path| !after.files.contains_key(*path))
                .map(name)
                .collect(),
        ),
    };
    Changes {
        created,
        changed,
        deleted,
        incomplete,
    }
}

impl Changes {
    pub fn nothing_changed(&self) -> bool {
        self.created.is_empty() && self.changed.is_empty() && self.deleted.is_empty()
    }

    pub fn as_hook_payload(&self) -> Value {
        let named = |paths: &[String]| paths.iter().take(NAMED_AT_MOST).cloned().collect::<Vec<_>>();
        json!({
            "created": named(&self.created),
            "changed": named(&self.changed),
            "deleted": named(&self.deleted),
            "counts": {
                "created": self.created.len(),
                "changed": self.changed.len(),
                "deleted": self.deleted.len(),
            },
            "incomplete": self.incomplete,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_named_past_path_max_is_looked_over() {
        let (root, deep, name) = crate::storage::listing::a_folder_past_path_max("hooks");
        let seen = super::look_over(&deep);
        let _ = std::fs::remove_dir_all(&root);
        assert!(!seen.incomplete, "looking over a folder past PATH_MAX was cut short");
        assert_eq!(seen.files.get(std::path::Path::new(&name)).map(|(size, _)| *size), Some(10), "a file whose whole path is past PATH_MAX was not recorded with its size: {:?}", seen.files.keys().collect::<Vec<_>>());
    }
}
