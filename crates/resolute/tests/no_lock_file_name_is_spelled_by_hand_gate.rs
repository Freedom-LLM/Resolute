use std::path::{Path, PathBuf};

const ALLOWED: &[(&str, usize, &str)] = &[
    ("src/projects/mod.rs", 2, "the project log lock and the project creation lock"),
    ("src/events/log.rs", 2, "two fixtures pinning the on-disk session log lock name"),
    ("src/agents/bus.rs", 1, "a fixture pinning the on-disk queue lock name"),
    ("src/agents/tasks.rs", 3, "fixtures pinning the on-disk task index lock name"),
    ("src/config/edit.rs", 1, "a c-string for openat relative to a directory descriptor, which lock_name_of cannot give"),
    ("src/daemon/device_record.rs", 1, "the device record lock"),
    ("src/daemon/pidfile.rs", 1, "the pid file's lock beside it, named by extension"),
    ("src/daemon/store_watch.rs", 2, "the watcher's own list of names to ignore and its fixture"),
    ("src/backup/mod.rs", 2, "the backup set's own flock file, named `.lock` in the set's folder; it is not the lock of another file, so lock_name_of has no name to take"),
    ("src/cli/backup_cmd.rs", 2, "a member filter and its fixture naming lock files by suffix"),
    ("src/cli/doctor.rs", 1, "a fixture pinning the on-disk task index lock name"),
    ("src/storage/tree.rs", 3, "fixtures expecting the exact name of the tree-copy lock left beside a failed copy; they pin the on-disk name"),
    ("src/plugin/lock.rs", 2, "`plugins.lock` is the ledger of installed plugins, a data file, not a flock beside another file"),
    ("src/skills/install.rs", 14, "fixtures pinning the exact on-disk names of the lock files a reinstall carries, so a change to the suffix breaks them on purpose"),
    ("tests/a_plugin_is_what_was_installed_gate.rs", 4, "`plugins.lock` is the ledger of installed plugins, a data file"),
    ("tests/plugin_source_walk_gate.rs", 2, "`plugins.lock` is the ledger of installed plugins, a data file"),
    ("tests/docs_gate.rs", 1, "a list of the file names the backup manual says are skipped"),
    ("tests/error_copy_gate.rs", 1, "a list of text file extensions the copy gate reads"),
    ("tests/a_setting_the_operator_can_type_decides_something_gate.rs", 1, "a file filter by extension for a source walk"),
    ("tests/metrics_history_rebuild_gate.rs", 1, "a fixture pinning the on-disk metrics history lock name"),
];

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap_or_else(|err| panic!("{}: {err}", dir.display())).map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

fn spelled_in(line: &str) -> usize {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return 0;
    }
    let mut count = line.matches("with_extension(\"lock\")").count();
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(found) = line[from..].find(".lock") {
        let at = from + found;
        let after = at + ".lock".len();
        let previous = line[..at].to_ascii_lowercase();
        let ends_a_name = bytes.get(after).is_some_and(|next| b"\"\\}'`;,)".contains(next));
        if ends_a_name && !previous.ends_with("cargo") {
            count += 1;
        }
        from = after;
    }
    count
}

#[test]
fn gate_no_lock_file_name_is_spelled_by_hand_outside_the_one_that_owns_the_suffix() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    let mut seen = 0;
    for path in files {
        let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        if relative == "src/storage/lock.rs" || relative == "tests/no_lock_file_name_is_spelled_by_hand_gate.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{relative}: {err}"));
        let spelled: Vec<usize> = text.lines().enumerate().flat_map(|(at, line)| std::iter::repeat_n(at + 1, spelled_in(line))).collect();
        seen += spelled.len();
        let allowed = ALLOWED.iter().find(|(file, _, _)| *file == relative);
        match allowed {
            None => assert!(spelled.is_empty(), "{relative}:{} spells a `.lock` name by hand; take crate::storage::lock::lock_name_of or lock_file_of, so a change to the suffix is one change", spelled[0]),
            Some((_, most, reason)) => {
                assert!(!reason.is_empty());
                assert!(spelled.len() <= *most, "{relative}:{} is hand-spelled lock name number {} in a file allowed {most} ({reason}); take lock_name_of / lock_file_of", spelled[*most], spelled.len());
            }
        }
    }
    assert!(seen > 0, "the walk found no allowed spelling at all, so it measured nothing");
    for (file, most, _) in ALLOWED {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let held: usize = text.lines().map(spelled_in).sum();
        assert_eq!(held, *most, "{file} is allowed {most} hand-spelled lock names and has {held}; lower the allowance to what is left");
    }
}
