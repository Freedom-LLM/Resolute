use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

const WALK_CAP: usize = 4_096;

fn current_uid() -> u32 {
    // SAFETY: getuid reads the calling process's real user id and cannot fail;
    // it takes no arguments and touches no memory the caller owns.
    unsafe { libc::getuid() }
}

fn per_user_root(uid: u32) -> PathBuf {
    PathBuf::from(format!("/tmp/rlt-{uid}"))
}

struct Existing {
    is_symlink: bool,
    is_dir: bool,
    owner_uid: u32,
}

fn inspect(path: &Path) -> Option<Existing> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some(Existing {
        is_symlink: meta.file_type().is_symlink(),
        is_dir: meta.is_dir(),
        owner_uid: meta.uid(),
    })
}

fn decide(path: &Path, existing: Option<Existing>, our_uid: u32) -> Result<(), String> {
    let shown = path.display();
    match existing {
        None => Ok(()),
        Some(Existing {
            is_symlink: true, ..
        }) => Err(format!(
            "the scratch root {shown} is a symbolic link, not a directory this account created; \
             refusing to follow it. Remove it and run again."
        )),
        Some(Existing { is_dir: false, .. }) => Err(format!(
            "the scratch root {shown} exists and is not a directory; refusing to use it. Remove \
             it and run again."
        )),
        Some(Existing { owner_uid, .. }) if owner_uid != our_uid => Err(format!(
            "the scratch root {shown} is a directory owned by uid {owner_uid}, not this account \
             (uid {our_uid}); refusing to use another account's directory. Remove it or choose a \
             writable location."
        )),
        Some(_) => Ok(()),
    }
}

#[doc(hidden)]
pub fn root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let uid = current_uid();
        #[cfg(test)]
        let root = std::env::var_os("RESOLUTE_TEST_SCRATCH_BASE")
            .map(|base| PathBuf::from(base).join(per_user_root(uid).file_name().expect("the per-user scratch root has a leaf")))
            .unwrap_or_else(|| per_user_root(uid));
        #[cfg(not(test))]
        let root = per_user_root(uid);
        if let Err(refusal) = decide(&root, inspect(&root), uid) {
            panic!("{refusal}");
        }
        if let Err(err) = std::fs::create_dir_all(&root) {
            panic!(
                "the scratch root {} could not be created: {err}. Choose a writable location.",
                root.display()
            );
        }
        sweep_stale(&root);
        root
    })
    .clone()
}

fn sweep_stale(root: &std::path::Path) {
    let Ok(listing) = std::fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in listing.flatten() {
        let path = entry.path();
        if !nothing_touched_recently(&path, now) || still_held(&path) {
            continue;
        }
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
}

const PID_MAX: u32 = 4_194_304;

fn still_held(path: &std::path::Path) -> bool {
    let named_owner_lives = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.split(['-', '_', '.'])
                .filter_map(|token| token.parse::<u32>().ok())
                .filter(|pid| (2..=PID_MAX).contains(pid))
                .any(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists())
        });
    named_owner_lives || a_process_works_in(path)
}

fn a_process_works_in(path: &std::path::Path) -> bool {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return true;
    };
    processes.flatten().any(|process| {
        process.file_name().to_str().is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_link(process.path().join("cwd")).is_ok_and(|cwd| cwd.starts_with(path))
    })
}

fn nothing_touched_recently(path: &std::path::Path, now: SystemTime) -> bool {
    fn older_than(at: &std::path::Path, now: SystemTime) -> bool {
        std::fs::symlink_metadata(at)
            .and_then(|meta| meta.modified())
            .map(|modified| {
                now.duration_since(modified)
                    .map(|age| age > STALE_AFTER)
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    if !older_than(path, now) {
        return false;
    }
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        return true;
    }
    let mut pending = vec![path.to_path_buf()];
    let mut looked_at = 0usize;
    while let Some(next) = pending.pop() {
        let Ok(listing) = std::fs::read_dir(&next) else {
            return false;
        };
        for entry in listing.flatten() {
            looked_at += 1;
            if looked_at > WALK_CAP {
                return false;
            }
            let at = entry.path();
            if !older_than(&at, now) {
                return false;
            }
            if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                pending.push(at);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aged(path: &std::path::Path, now: SystemTime) {
        let then = now - STALE_AFTER - Duration::from_secs(600);
        std::fs::File::open(path)
            .and_then(|handle| handle.set_modified(then))
            .unwrap();
    }

    #[test]
    fn a_stale_looking_tree_a_live_process_holds_is_kept() {
        let now = SystemTime::now();
        let base = root().join(format!("scratch-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let worked_in = base.join("worked-in");
        let named = base.join(format!("resolute-ns-{}-1790000000000", std::process::id()));
        let orphaned = base.join("resolute-ns-4194305-1790000000000");
        for dir in [&worked_in, &named, &orphaned] {
            std::fs::create_dir_all(dir).unwrap();
            aged(dir, now);
        }
        let mut inside = std::process::Command::new("sleep")
            .arg("30")
            .current_dir(&worked_in)
            .spawn()
            .unwrap();
        let held = [still_held(&worked_in), still_held(&named), still_held(&orphaned)];
        let _ = inside.kill();
        let _ = inside.wait();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(held, [true, true, false], "worked-in, named-owner, orphaned");
    }

    #[test]
    fn a_stale_file_at_the_top_of_the_scratch_root_is_stale_and_a_fresh_one_is_not() {
        let now = SystemTime::now();
        let base = root().join(format!("scratch-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let (old, fresh) = (base.join("left-behind.txt"), base.join("in-use.txt"));
        std::fs::write(&old, "x").unwrap();
        std::fs::write(&fresh, "x").unwrap();
        aged(&old, now);
        let judged = [nothing_touched_recently(&old, now), nothing_touched_recently(&fresh, now)];
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(judged, [true, false], "a file nobody touched for days was kept for ever, or a fresh one was swept");
    }

    #[test]
    fn a_tree_too_large_to_walk_is_kept_not_called_stale() {
        let now = SystemTime::now();
        let fresh = root().join(format!("scratch-walkcap-{}", std::process::id()));
        let tree = fresh.join("tree");
        let _ = std::fs::remove_dir_all(&fresh);
        std::fs::create_dir_all(&tree).unwrap();
        for index in 0..=WALK_CAP {
            let file = tree.join(format!("{index}"));
            std::fs::write(&file, "").unwrap();
            aged(&file, now);
        }
        aged(&tree, now);

        let kept = !nothing_touched_recently(&tree, now);
        let small = fresh.join("small");
        let _ = std::fs::remove_dir_all(&tree);
        assert!(kept, "a tree the walk could not finish was declared stale and would be deleted");

        std::fs::create_dir_all(&small).unwrap();
        std::fs::write(small.join("old"), "").unwrap();
        aged(&small.join("old"), now);
        aged(&small, now);
        let reaped = nothing_touched_recently(&small, now);
        let _ = std::fs::remove_dir_all(&fresh);
        assert!(reaped, "the control: a small tree nothing touched was not called stale");
    }

    #[test]
    fn two_accounts_get_two_roots_so_neither_can_fail_the_other() {
        assert_ne!(
            per_user_root(1005),
            per_user_root(2000),
            "two accounts share a scratch root, so one account's run can delete or block the \
             other's"
        );
        assert!(
            per_user_root(current_uid()).as_os_str().len() <= 24,
            "the per-user root leaves too little of the 108-byte socket budget"
        );
    }

    #[test]
    fn a_directory_owned_by_another_account_is_refused_by_name() {
        let path = PathBuf::from("/tmp/rlt-1005");
        let theirs = Existing {
            is_symlink: false,
            is_dir: true,
            owner_uid: 2000,
        };
        let refused = decide(&path, Some(theirs), 1005).unwrap_err();
        assert!(
            refused.contains("/tmp/rlt-1005") && refused.contains("2000"),
            "refusing another account's scratch directory must name the path and the owner: \
             {refused}"
        );
    }

    #[test]
    fn a_symlink_or_a_file_at_the_root_is_refused_by_name() {
        let path = PathBuf::from("/tmp/rlt-1005");
        let link = Existing {
            is_symlink: true,
            is_dir: false,
            owner_uid: 1005,
        };
        let by_link = decide(&path, Some(link), 1005).unwrap_err();
        assert!(
            by_link.contains("/tmp/rlt-1005") && by_link.contains("symbolic link"),
            "a symlink at the root must be refused by name: {by_link}"
        );
        let file = Existing {
            is_symlink: false,
            is_dir: false,
            owner_uid: 1005,
        };
        let by_file = decide(&path, Some(file), 1005).unwrap_err();
        assert!(
            by_file.contains("/tmp/rlt-1005") && by_file.contains("not a directory"),
            "a file at the root must be refused by name: {by_file}"
        );
    }

    #[test]
    fn the_account_that_owns_the_root_or_a_fresh_one_is_accepted() {
        let path = PathBuf::from("/tmp/rlt-1005");
        assert!(
            decide(&path, None, 1005).is_ok(),
            "a fresh location is usable"
        );
        let mine = Existing {
            is_symlink: false,
            is_dir: true,
            owner_uid: 1005,
        };
        assert!(
            decide(&path, Some(mine), 1005).is_ok(),
            "this account's own directory is usable"
        );
    }

    #[test]
    fn a_tree_still_being_written_to_is_not_stale_however_old_its_top_looks() {
        let root = root().join(format!(
            "resolute-scratch-staleness-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let deep = root.join("home").join("tasks");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("index.jsonl"), b"{}\n").unwrap();

        let long_ago = SystemTime::now() - STALE_AFTER - Duration::from_secs(60);
        for dir in [root.as_path(), &root.join("home"), deep.as_path()] {
            let times = std::fs::FileTimes::new().set_modified(long_ago);
            let handle = std::fs::File::open(dir).unwrap();
            handle.set_times(times).unwrap();
        }

        assert!(
            !nothing_touched_recently(&root, SystemTime::now()),
            "a tree with a file written a moment ago was called stale because \
             the directories above it were old. Another test binary's sweep \
             would delete it while its owner was still running."
        );

        let times = std::fs::FileTimes::new().set_modified(long_ago);
        let handle = std::fs::File::options()
            .write(true)
            .open(deep.join("index.jsonl"))
            .unwrap();
        handle.set_times(times).unwrap();
        assert!(
            nothing_touched_recently(&root, SystemTime::now()),
            "a tree where NOTHING has been touched for an hour was not called \
             stale, so leftovers would never be swept at all"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_root_is_one_place_outside_the_repository_and_short_enough_to_bind_a_socket() {
        let root = root();
        assert!(root.is_dir(), "the root was not created");
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .expect("the tests run from a checkout");
        assert!(
            !root.starts_with(repo_root),
            "scratch is inside the repository: {}",
            root.display()
        );
        assert!(
            root.as_os_str().len() <= 24,
            "the root leaves too little of the 108-byte socket budget: {} is {} bytes",
            root.display(),
            root.as_os_str().len()
        );
    }

    #[test]
    fn a_fresh_directory_survives_the_sweep_and_a_stale_one_does_not() {
        let root = root().join("sweep-probe");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("fresh")).unwrap();
        std::fs::create_dir_all(root.join("stale")).unwrap();

        let stale = root.join("stale");
        let old = SystemTime::now() - STALE_AFTER - Duration::from_secs(60);
        let file = std::fs::File::open(&stale).unwrap();
        file.set_modified(old).unwrap();

        sweep_stale(&root);
        assert!(
            root.join("fresh").exists(),
            "a live run's scratch was deleted"
        );
        assert!(!stale.exists(), "a stale directory survived the sweep");
        let _ = std::fs::remove_dir_all(&root);
    }
}
