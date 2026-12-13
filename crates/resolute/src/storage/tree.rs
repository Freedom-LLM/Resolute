use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::Layout;

pub const DIR_MODE: u32 = 0o700;

pub fn directories(layout: &Layout) -> Vec<PathBuf> {
    vec![
        layout.root().to_path_buf(),
        layout.sessions(),
        layout.memory(),
        layout.models(),
        layout.tools(),
        layout.canaries(),
        layout.plugins(),
        layout.skills(),
        layout.modes(),
        layout.agents(),
        layout.prompts(),
        layout.notes(),
        layout.automations(),
        layout.automation_results(),
        layout.schedule_dir(),
        layout.systemd_user(),
    ]
}

pub fn ensure(layout: &Layout) -> io::Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    for dir in directories(layout) {
        if !dir.exists() {
            created.push(dir.clone());
        }
        std::fs::create_dir_all(&dir).map_err(|err| super::obstacle::with_its_repair(&dir, err))?;
        tighten_dir(&dir).map_err(|err| super::obstacle::with_its_repair(&dir, err))?;
    }
    Ok(created)
}

pub fn tighten_dir(dir: &Path) -> io::Result<()> {
    #[cfg(test)]
    { tighten_dir_checked(dir, &|| {}) }
    #[cfg(not(test))]
    { tighten_dir_checked(dir) }
}
fn tighten_dir_checked(dir: &Path, #[cfg(test)] checked: &dyn Fn()) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(dir)?;
    let meta = directory.metadata()?;
    let current = meta.permissions().mode() & 0o777;
    if current & !DIR_MODE == 0 {
        return Ok(());
    }
    #[cfg(test)]
    checked();
    let mut perms = meta.permissions();
    perms.set_mode(current & DIR_MODE);
    directory.set_permissions(perms)
}

pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    copy_tree_keeping(from, to, None)
}

pub fn copy_tree_keeping(from: &Path, to: &Path, kept: Option<&str>) -> std::io::Result<()> {
    replace_tree_keeping(to, kept, |fresh| copy_into(from, fresh, kept.filter(|name| *name == super::PLUGIN_PRIVATE_ROOT)))
}

pub(crate) fn stage_plugin_tree(from: &Path, to: &Path) -> io::Result<()> {
    replace_tree_keeping(to, None, |fresh| {
        #[cfg(test)]
        { copy_into_checked(from, fresh, None, true, &|_| {}) }
        #[cfg(not(test))]
        { copy_into_checked(from, fresh, None, true) }
    })
}

pub(crate) fn publish_tree_keeping(from: &Path, to: &Path, kept: Option<&str>) -> io::Result<()> {
    replace_tree_keeping(to, kept, |fresh| std::fs::rename(from, fresh))
}

fn replace_tree_keeping(to: &Path, kept: Option<&str>, prepare: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let parent = to.parent().unwrap_or(Path::new("."));
    let name = to
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a tree is copied to a named directory"))?
        .to_string_lossy();
    let hold = super::lock::exclusive(&parent.join(format!(".{name}.copy")));
    if !hold.was_taken() {
        return Err(io::Error::new(hold.refused_kind(), "The tree's copy record could not be locked; retry after the other copy finishes."));
    }
    let journal = parent.join(format!(".{name}.carried-{}", std::process::id()));
    let fresh = parent.join(format!(".{name}.copying-{}", std::process::id()));
    let replaced = parent.join(format!(".{name}.replaced-{}", std::process::id()));
    reap_what_dead_copies_left(parent, &name, to, kept)?;
    remove_if_there(&fresh)?;
    if let Some(private) = kept { write_carry_record(&journal, "copying", private)?; }
    if let Err(err) = prepare(&fresh) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(err);
    }
    if !to.exists() {
        std::fs::rename(&fresh, to)?;
        let _ = std::fs::remove_file(&journal);
        return Ok(());
    }
    let carried = match kept.map(|name| (to.join(name), fresh.join(name))) {
        Some((old, new)) if old.symlink_metadata().is_ok() => {
            let moved = remove_if_there(&new)
                .and_then(|()| write_carry_record(&journal, "carrying", kept.unwrap()))
                .and_then(|()| std::fs::rename(&old, &new));
            if let Err(err) = moved {
                let _ = std::fs::remove_dir_all(&fresh);
                return Err(err);
            }
            Some((old, new))
        }
        _ => None,
    };
    let put_back = |carried: &Option<(std::path::PathBuf, std::path::PathBuf)>| -> std::io::Result<()> {
        match carried {
            Some((old, new)) => std::fs::rename(new, old),
            None => Ok(()),
        }
    };
    let kept = |what: &Path, label: &str| -> std::path::PathBuf {
        let keep = parent.join(format!(".{name}.kept-{label}-{}", std::process::id()));
        match std::fs::rename(what, &keep) {
            Ok(()) => keep,
            Err(_) => what.to_path_buf(),
        }
    };
    if let Err(err) = remove_if_there(&replaced).and_then(|()| std::fs::rename(to, &replaced)) {
        if let Err(back) = put_back(&carried) {
            let held = kept(&fresh, "data");
            return Err(io::Error::new(
                err.kind(),
                format!(
                    "{err}, and the private data that was moved aside could not be put back in {} ({back}); it is kept in {}",
                    to.display(),
                    held.display()
                ),
            ));
        }
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&fresh, to) {
        let restored = std::fs::rename(&replaced, to);
        let data_back = restored.as_ref().map_err(|_| ()).and_then(|()| put_back(&carried).map_err(|_| ()));
        if restored.is_ok() && data_back.is_ok() {
            let _ = std::fs::remove_dir_all(&fresh);
            return Err(err);
        }
        let old_tree = if restored.is_ok() { to.to_path_buf() } else { kept(&replaced, "previous") };
        let new_tree = kept(&fresh, "new");
        return Err(io::Error::new(
            err.kind(),
            format!(
                "{err}, and what {} held could not all be put back: the previous tree is in {} and the copy that was being installed, with any private data carried into it, is in {}",
                to.display(),
                old_tree.display(),
                new_tree.display()
            ),
        ));
    }
    let _ = std::fs::remove_dir_all(&replaced);
    let _ = std::fs::remove_file(&journal);
    Ok(())
}

fn write_carry_record(path: &Path, phase: &str, private: &str) -> io::Result<()> {
    let bytes = serde_json::to_vec(&serde_json::json!({"phase": phase, "private": private}))?;
    super::atomic::write_replace(path, &bytes, super::perms::Policy::new(0o600), super::perms::Class::Data)
}

fn empty_directory(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
        && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

fn empty_copy_placeholder(path: &Path, private: Option<&str>) -> bool {
    if path.symlink_metadata().is_err() { return !path.exists(); }
    if empty_directory(path) { return true; }
    if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) { return false; }
    private.is_some_and(|private| empty_directory(&path.join(private))
        && std::fs::read_dir(path).is_ok_and(|entries| {
            let members: Vec<_> = entries.collect();
            members.len() == 1 && members[0].as_ref().is_ok_and(|e| e.file_name() == private)
        }))
}

fn recover_private(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        if !empty_directory(to) {
            return Err(io::Error::other(format!(
                "Private data exists in both {} and {}; both are kept. Reconcile those folders before retrying the install.",
                from.display(), to.display()
            )));
        }
        std::fs::remove_dir(to)?;
    }
    std::fs::rename(from, to)
}

fn reap_what_dead_copies_left(parent: &Path, name: &str, target: &Path, kept: Option<&str>) -> io::Result<()> {
    let listing = match std::fs::read_dir(parent) {
        Ok(listing) => listing,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(why) => return Err(why),
    };
    let mut abandoned = std::collections::BTreeSet::new();
    for entry in listing {
        let entry = entry?;
        let held = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = [".copying-", ".replaced-", ".carried-", ".kept-data-", ".kept-new-", ".kept-previous-"]
            .iter().find_map(|kind| held.strip_prefix(&format!(".{name}{kind}"))?.parse::<u32>().ok())
            else { continue; };
        if pid == std::process::id() || !Path::new(&format!("/proc/{pid}")).exists() {
            abandoned.insert(pid);
        }
    }
    for pid in abandoned {
        let record = parent.join(format!(".{name}.carried-{pid}"));
        let carrying = match std::fs::read(&record) {
            Ok(bytes) => {
                let value: serde_json::Value = serde_json::from_slice(&bytes)?;
                if value["private"].as_str() != kept || !matches!(value["phase"].as_str(), Some("copying" | "carrying")) {
                    return Err(io::Error::other(format!("The copy record {} is not understood; it and its trees are kept for repair.", record.display())));
                }
                value["phase"] == "carrying"
            }
            Err(why) if why.kind() == io::ErrorKind::NotFound => true,
            Err(why) => return Err(why),
        };
        let choose = |kinds: &[&str]| -> io::Result<Option<PathBuf>> {
            let paths: Vec<_> = kinds.iter().map(|kind| parent.join(format!(".{name}{kind}{pid}")))
                .filter(|path| path.symlink_metadata().is_ok()).collect();
            if paths.len() > 1 {
                return Err(io::Error::other(format!("Several unfinished copies of {name} exist; they are kept for repair before retrying.")));
            }
            Ok(paths.into_iter().next())
        };
        let fresh = choose(&[".copying-", ".kept-data-", ".kept-new-"])?;
        let previous = choose(&[".replaced-", ".kept-previous-"])?;
        if let Some(old) = &previous
            && empty_copy_placeholder(target, kept) {
                if carrying && let (Some(fresh), Some(private)) = (&fresh, kept)
                    && fresh.join(private).symlink_metadata().is_ok() {
                        recover_private(&fresh.join(private), &old.join(private))?;
                    }
                if target.exists() { std::fs::remove_dir_all(target)?; }
                std::fs::rename(old, target)?;
            }
        if carrying && let (Some(fresh), Some(private)) = (&fresh, kept)
            && fresh.join(private).symlink_metadata().is_ok() {
                std::fs::create_dir_all(target)?;
                recover_private(&fresh.join(private), &target.join(private))?;
            }
        if let (Some(old), Some(private)) = (&previous, kept)
            && old.exists() && old.join(private).symlink_metadata().is_ok() {
                recover_private(&old.join(private), &target.join(private))?;
            }
        for path in [fresh, previous].into_iter().flatten() {
            if path.exists() { std::fs::remove_dir_all(path)?; }
        }
        if record.exists() { std::fs::remove_file(record)?; }
    }
    Ok(())
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

fn copy_into(from: &Path, to: &Path, skip_root: Option<&str>) -> std::io::Result<()> {
    #[cfg(test)]
    { copy_into_checked(from, to, skip_root, false, &|_| {}) }
    #[cfg(not(test))]
    { copy_into_checked(from, to, skip_root, false) }
}
fn copy_into_checked(from: &Path, to: &Path, skip_root: Option<&str>, reject_special: bool, #[cfg(test)] checked: &dyn Fn(&Path)) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(from)?;
    #[cfg(test)]
    { copy_directory(&directory, from, to, skip_root, reject_special, checked) }
    #[cfg(not(test))]
    { copy_directory(&directory, from, to, skip_root, reject_special) }
}
fn copy_directory(directory: &std::fs::File, logical: &Path, to: &Path, skip_root: Option<&str>, reject_special: bool, #[cfg(test)] checked: &dyn Fn(&Path)) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::os::fd::AsRawFd;
    std::fs::create_dir_all(to)?;
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()));
    for entry in std::fs::read_dir(&held)? {
        let entry = entry?;
        if skip_root.is_some_and(|name| entry.file_name() == name) { continue; }
        let target = to.join(entry.file_name());
        let metadata = std::fs::symlink_metadata(entry.path())?;
        if !metadata.is_dir() && !metadata.is_file() {
            if reject_special && !metadata.is_symlink() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a regular file or directory; a plugin keeps runtime files in .private-root", logical.join(entry.file_name()).display())));
            }
            continue;
        }
        let named = logical.join(entry.file_name());
        #[cfg(test)]
        checked(&named);
        let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | if metadata.is_dir() { libc::O_DIRECTORY } else { 0 };
        let mut source = std::fs::OpenOptions::new().read(true).custom_flags(flags).open(entry.path())?;
        let opened = source.metadata()?;
        if metadata.dev() != opened.dev() || metadata.ino() != opened.ino() || metadata.file_type() != opened.file_type() {
            return Err(io::Error::other("A member changed while its tree was being copied."));
        }
        if metadata.is_dir() {
            #[cfg(test)]
            copy_directory(&source, &named, &target, None, reject_special, checked)?;
            #[cfg(not(test))]
            copy_directory(&source, &named, &target, None, reject_special)?;
        } else {
            let mut output = std::fs::OpenOptions::new().write(true).create_new(true).custom_flags(libc::O_NOFOLLOW).open(&target)?;
            std::io::copy(&mut source, &mut output)?;
            output.set_permissions(opened.permissions())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_file_where_a_data_home_folder_belongs_is_named_with_what_to_do() {
        let root = crate::storage::scratch::root().join(format!("tree-in-the-way-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("agents"), "x").unwrap();
        let refused = ensure(&Layout::at(&root)).map_err(|err| err.to_string());
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("agents") && why.contains("move it aside")),
            "a first run that meets a file in place of a folder says only the operating system's words: {refused:?}"
        );
    }

    #[test]
    fn a_plugin_copy_recovers_private_data_from_an_interrupted_swap() {
        let begun = std::time::Instant::now();
        for (moved_old, reader_recreated) in [(false, false), (true, false), (false, true), (true, true)] {
            let root = temp(&format!("private-retry-{moved_old}-{reader_recreated}"));
            let _ = std::fs::remove_dir_all(&root);
            let incoming = root.join("incoming");
            let installed = root.join("plugin");
            let staged = root.join(".plugin.copying-4194303");
            let previous = root.join(".plugin.replaced-4194303");
            assert!(!Path::new("/proc/4194303").exists());
            std::fs::create_dir_all(&incoming).unwrap();
            std::fs::create_dir_all(&installed).unwrap();
            std::fs::create_dir_all(staged.join(".private-root")).unwrap();
            std::fs::write(incoming.join("manifest"), "new").unwrap();
            std::fs::write(installed.join("manifest"), "old").unwrap();
            std::fs::write(staged.join(".private-root/state"), "operator data").unwrap();
            if moved_old { std::fs::rename(&installed, &previous).unwrap(); }
            if reader_recreated { std::fs::create_dir_all(installed.join(".private-root")).unwrap(); }
            copy_tree_keeping(&incoming, &installed, Some(".private-root")).unwrap();
            assert_eq!(std::fs::read_to_string(installed.join(".private-root/state")).ok().as_deref(), Some("operator data"));
            std::fs::remove_dir_all(root).unwrap();
        }
        for before_carry in [true, false] {
            let root = temp(&format!("private-record-{before_carry}"));
            let incoming = root.join("incoming");
            let installed = root.join("plugin");
            let staged = root.join(".plugin.copying-4194303");
            for path in [&incoming, &installed.join(".private-root"), &staged.join(".private-root")] {
                std::fs::create_dir_all(path).unwrap();
            }
            std::fs::write(incoming.join("manifest"), "new").unwrap();
            std::fs::write(installed.join("manifest"), "old").unwrap();
            std::fs::write(installed.join(".private-root/state"), "operator data").unwrap();
            std::fs::write(staged.join(".private-root/state"), "other data").unwrap();
            write_carry_record(&root.join(".plugin.carried-4194303"), if before_carry { "copying" } else { "carrying" }, ".private-root").unwrap();
            let result = copy_tree_keeping(&incoming, &installed, Some(".private-root"));
            if before_carry {
                result.unwrap();
                assert_eq!(std::fs::read_to_string(installed.join(".private-root/state")).unwrap(), "operator data");
            } else {
                let why = result.unwrap_err().to_string();
                assert!(why.contains("both are kept"), "{why}");
                assert_eq!(std::fs::read_to_string(installed.join(".private-root/state")).unwrap(), "operator data");
                assert_eq!(std::fs::read_to_string(staged.join(".private-root/state")).unwrap(), "other data");
            }
            std::fs::remove_dir_all(root).unwrap();
        }
        eprintln!("Measured six interrupted/private-copy states in {:?}; no state was skipped.", begun.elapsed());
    }


    fn temp(name: &str) -> PathBuf {
        crate::storage::scratch::root().join(format!(
            "resolute-tree-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn tightening_a_checked_directory_changes_only_the_directory_that_was_chosen() {
        let base = temp("held-permissions");
        let _ = std::fs::remove_dir_all(&base);
        let chosen = base.join("chosen");
        let moved = base.join("moved");
        let outside = base.join("outside");
        for path in [&chosen, &outside] {
            std::fs::create_dir_all(path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        tighten_dir_checked(&chosen, &|| {
            std::fs::rename(&chosen, &moved).unwrap();
            std::os::unix::fs::symlink(&outside, &chosen).unwrap();
        }).unwrap();
        let outside_mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        let chosen_mode = std::fs::metadata(&moved).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(outside_mode, 0o755, "permissions were changed through a replacement link");
        assert_eq!(chosen_mode, 0o700);
    }

    #[test]
    fn copying_a_checked_member_does_not_follow_its_replacement_link() {
        for directory in [false, true] {
            let base = temp(if directory { "held-copy-directory" } else { "held-copy-file" });
            let _ = std::fs::remove_dir_all(&base);
            let incoming = base.join("incoming");
            let chosen = incoming.join("member");
            let outside = base.join("outside");
            let moved = base.join("moved");
            let destination = base.join("copied");
            std::fs::create_dir_all(&incoming).unwrap();
            if directory {
                std::fs::create_dir(&chosen).unwrap();
                std::fs::create_dir(&outside).unwrap();
                std::fs::write(chosen.join("data"), "chosen").unwrap();
                std::fs::write(outside.join("data"), "outside").unwrap();
            } else {
                std::fs::write(&chosen, "chosen").unwrap();
                std::fs::write(&outside, "outside").unwrap();
            }
            let copied = copy_into_checked(&incoming, &destination, None, false, &|path| {
                if path == chosen {
                    std::fs::rename(&chosen, &moved).unwrap();
                    std::os::unix::fs::symlink(&outside, &chosen).unwrap();
                }
            });
            let data = std::fs::read_to_string(if directory { destination.join("member/data") } else { destination.join("member") }).ok();
            std::fs::remove_dir_all(&base).unwrap();
            assert!(copied.is_err() || data.as_deref() == Some("chosen"), "an outside member was copied: {data:?}");
        }
    }

    #[test]
    fn a_copy_that_fails_part_way_leaves_the_tree_it_was_replacing() {
        use std::os::unix::fs::PermissionsExt;
        let base = temp("replace-fails");
        let _ = std::fs::remove_dir_all(&base);
        let installed = base.join("plugins").join("acme");
        let incoming = base.join("incoming");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&incoming).unwrap();
        std::fs::write(installed.join("server.py"), "old").unwrap();
        std::fs::write(installed.join("old-only.py"), "old").unwrap();
        std::fs::write(incoming.join("a-server.py"), "new").unwrap();
        let sealed = incoming.join("z-sealed.py");
        std::fs::write(&sealed, "new").unwrap();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&sealed).is_ok();

        let copied = copy_tree(&incoming, &installed);
        let kept = std::fs::read_to_string(installed.join("server.py")).ok();
        let leftovers: Vec<String> = std::fs::read_dir(base.join("plugins")).unwrap().flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        let half = installed.join("a-server.py").exists();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        if readable_anyway {
            crate::enforcement::stood_down(
                "a file this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(copied.is_err(), "a copy that could not read a file was reported done");
        assert_eq!(kept.as_deref(), Some("old"), "the working tree was destroyed before its replacement existed");
        assert!(!half, "half of the new tree was copied into the working one");
        let mut leftovers = leftovers;
        leftovers.sort();
        assert_eq!(leftovers, vec![".acme.copy.lock".to_string(), "acme".to_string()], "the failed copy left something beside the tree");
    }

    #[test]
    fn a_named_pipe_in_a_package_is_neither_copied_nor_waited_on() {
        let base = temp("fifo");
        let _ = std::fs::remove_dir_all(&base);
        let incoming = base.join("incoming");
        std::fs::create_dir_all(&incoming).unwrap();
        std::fs::write(incoming.join("server.py"), "code").unwrap();
        let fifo = std::ffi::CString::new(incoming.join("pipe").display().to_string()).unwrap();
        // SAFETY: `fifo` is a NUL-terminated path this test owns, and mkfifo only reads it.
        let made = unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) };
        let installed = base.join("acme");
        let (tx, rx) = std::sync::mpsc::channel();
        let (from, to) = (incoming.clone(), installed.clone());
        std::thread::spawn(move || {
            let _ = tx.send(copy_tree(&from, &to).map_err(|e| e.to_string()));
        });
        let copied = rx.recv_timeout(std::time::Duration::from_secs(10));
        let pipe_copied = installed.join("pipe").exists();
        let code = std::fs::read_to_string(installed.join("server.py")).ok();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(made, 0, "the fixture could not make a named pipe");
        assert!(matches!(copied, Ok(Ok(()))), "copying a package holding a named pipe did not finish: {copied:?}");
        assert!(!pipe_copied, "a named pipe was installed");
        assert_eq!(code.as_deref(), Some("code"), "the control: the ordinary file was installed");
    }

    #[test]
    fn an_update_keeps_the_named_directory_the_old_tree_held() {
        let base = temp("replace-keeps");
        let _ = std::fs::remove_dir_all(&base);
        let installed = base.join("acme");
        let incoming = base.join("incoming");
        std::fs::create_dir_all(installed.join(".private-root/cache")).unwrap();
        std::fs::create_dir_all(incoming.join(".private-root")).unwrap();
        std::fs::write(installed.join("server.py"), "old").unwrap();
        std::fs::write(installed.join(".private-root/cache/state.db"), "kept").unwrap();
        std::fs::write(incoming.join(".private-root/shipped"), "shipped").unwrap();
        std::fs::write(incoming.join("server.py"), "new").unwrap();

        copy_tree_keeping(&incoming, &installed, Some(".private-root")).unwrap();
        let code = std::fs::read_to_string(installed.join("server.py")).ok();
        let data = std::fs::read_to_string(installed.join(".private-root/cache/state.db")).ok();
        let shipped = installed.join(".private-root/shipped").exists();
        let leftovers: Vec<String> = std::fs::read_dir(&base).unwrap().flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(code.as_deref(), Some("new"));
        assert_eq!(data.as_deref(), Some("kept"), "the update deleted the data the old tree kept");
        assert!(!shipped, "the package's own copy replaced the kept data");
        let mut leftovers = leftovers;
        leftovers.sort();
        assert_eq!(leftovers, vec![".acme.copy.lock".to_string(), "acme".to_string(), "incoming".to_string()]);
    }

    #[test]
    fn a_copy_that_completes_holds_only_the_new_tree() {
        let base = temp("replace-works");
        let _ = std::fs::remove_dir_all(&base);
        let installed = base.join("acme");
        let incoming = base.join("incoming");
        std::fs::create_dir_all(installed.join("lib")).unwrap();
        std::fs::create_dir_all(incoming.join("lib")).unwrap();
        std::fs::write(installed.join("lib/old-only.py"), "old").unwrap();
        std::fs::write(incoming.join("lib/server.py"), "new").unwrap();
        copy_tree(&incoming, &installed).unwrap();
        let old_left = installed.join("lib/old-only.py").exists();
        let new_there = std::fs::read_to_string(installed.join("lib/server.py")).ok();
        let names: Vec<String> = std::fs::read_dir(&base).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let _ = std::fs::remove_dir_all(&base);
        assert!(!old_left, "a file only the old version had was kept as part of the new one");
        assert_eq!(new_there.as_deref(), Some("new"));
        let mut names = names;
        names.sort();
        assert_eq!(names, vec![".acme.copy.lock".to_string(), "acme".to_string(), "incoming".to_string()], "the copy left something beside the tree");
    }

    #[test]
    fn creates_every_documented_directory() {
        let root = temp("full");
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);

        ensure(&layout).unwrap();

        for dir in directories(&layout) {
            assert!(dir.is_dir(), "missing {}", dir.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn directories_are_owner_only() {
        let root = temp("modes");
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        ensure(&layout).unwrap();

        for dir in directories(&layout) {
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode & 0o077,
                0,
                "{} is group/world accessible ({mode:04o})",
                dir.display()
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn is_idempotent() {
        let root = temp("idempotent");
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);

        let first = ensure(&layout).unwrap();
        assert!(!first.is_empty(), "the first run must create something");
        let second = ensure(&layout).unwrap();
        assert!(
            second.is_empty(),
            "a second run must create nothing: {second:?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tightens_a_loose_existing_directory() {
        let root = temp("loose");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        let mut perms = std::fs::metadata(root.join("sessions"))
            .unwrap()
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(root.join("sessions"), perms).unwrap();

        ensure(&Layout::at(&root)).unwrap();

        let mode = std::fs::metadata(root.join("sessions"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        let _ = std::fs::remove_dir_all(&root);
    }

}
