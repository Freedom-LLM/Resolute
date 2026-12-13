use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct DraftFile {
    path: PathBuf,
    lease: Option<File>,
    editor_owns_lease: std::sync::atomic::AtomicBool,
}
impl PartialEq for DraftFile {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}
impl Eq for DraftFile {}

fn hold(file: &File, nonblocking: bool) -> io::Result<()> {
    let flags = libc::LOCK_EX | if nonblocking { libc::LOCK_NB } else { 0 };
    // SAFETY: the borrowed file owns this open descriptor throughout flock.
    let result = unsafe { libc::flock(file.as_raw_fd(), flags) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn draft_skip(path: &Path, why: &str, err: &io::Error) -> String {
    format!("warning: draft cleanup skipped {} because {why}: {err}. Remove it by hand (rm -r {}) so the next cleanup can finish.", path.display(), path.display())
}

fn sweep_locked(dir: &Path) -> io::Result<Vec<String>> {
    let mut warnings = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(err) => { warnings.push(draft_skip(dir, "an entry in it could not be read", &err)); continue; }
        };
        if path.extension().and_then(|s| s.to_str()) != Some("lease") {
            continue;
        }
        let file = match super::atomic::open_regular_for_write(OpenOptions::new()
            .read(true)
            .write(true), libc::O_NOFOLLOW, &path) {
                Ok(file) => file,
                Err(why) => { warnings.push(format!("warning: draft cleanup skipped {} because its lease could not be opened: {why}", path.display())); continue; }
            };
        match hold(&file, true) {
            Ok(()) => {
                let body = path.with_extension("txt");
                match std::fs::remove_file(&body) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => { warnings.push(draft_skip(&body, "the abandoned draft could not be removed", &err)); continue; }
                }
                if let Err(err) = std::fs::remove_file(&path) {
                    warnings.push(draft_skip(&path, "the abandoned lease could not be removed", &err));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(err) => warnings.push(draft_skip(&path, "its lease could not be checked", &err)),
        }
    }
    Ok(warnings)
}

fn print_cleanup_warnings(warnings: Vec<String>) {
    for warning in warnings {
        crate::output::tell_whoever_acted(&warning.to_string());
    }
}

pub fn sweep(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let guard = super::lock::exclusive(&dir.join("drafts"));
    if !guard.was_taken() {
        return Err(io::Error::new(
            guard.refused_kind(),
            "cannot lock the draft directory for cleanup",
        ));
    }
    print_cleanup_warnings(sweep_locked(dir)?);
    Ok(())
}

impl DraftFile {
    pub fn create(dir: &Path, text: &str) -> io::Result<Self> {
        Self::create_named(dir, text, "draft")
    }
    pub fn create_named(dir: &Path, text: &str, label: &str) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        super::tree::tighten_dir(dir)?;
        let guard = super::lock::exclusive(&dir.join("drafts"));
        if !guard.was_taken() {
            return Err(io::Error::new(
                guard.refused_kind(),
                "cannot lock the draft directory for creation",
            ));
        }
        print_cleanup_warnings(sweep_locked(dir)?);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let label = super::confine::sanitize_segment(label).replace('.', "-");
        let stem = dir.join(format!("{label}-{}-{nonce}-{serial}", std::process::id()));
        let lease = super::perms::create_with_mode(
            &stem.with_extension("lease"),
            super::perms::Class::Data,
            super::perms::Policy::configured_for_operator(),
        )?;
        hold(&lease, false)?;
        let path = stem.with_extension("txt");
        let mut body = super::perms::create_with_mode(
            &path,
            super::perms::Class::Data,
            super::perms::Policy::configured_for_operator(),
        )?;
        body.write_all(text.as_bytes())?;
        Ok(Self {
            path,
            lease: Some(lease),
            editor_owns_lease: std::sync::atomic::AtomicBool::new(false),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn preserve(&self) -> io::Result<PathBuf> {
        let kept = self.path.with_extension("unsaved.txt");
        std::fs::rename(&self.path, &kept)?;
        Ok(kept)
    }
    pub fn inherit_editor_lease(&self, command: &mut std::process::Command) {
        self.editor_owns_lease
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let fd = self.lease.as_ref().unwrap().as_raw_fd();
        // SAFETY: the child inherits this live descriptor; fcntl is async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
}
impl Drop for DraftFile {
    fn drop(&mut self) {
        if !self
            .editor_owns_lease
            .load(std::sync::atomic::Ordering::Relaxed)
            && let Some(file) = &self.lease {
                // SAFETY: the owned descriptor remains open, and no editor owns this lease.
                unsafe {
                    libc::flock(file.as_raw_fd(), libc::LOCK_UN);
                }
            }
        self.lease.take();
        if let Some(dir) = self.path.parent()
            && let Err(err) = sweep(dir) {
                crate::output::tell_whoever_acted(&format!(
                    "Could not remove abandoned prompt drafts from {}: {err}. The next draft cleanup will retry.",
                    dir.display()
                ));
            }
    }
}

#[cfg(test)]
mod write_path_tests {
    #[test]
    fn write_paths_refuse_pipes_during_draft_lease_cleanup() {
        crate::storage::atomic::regular_file_tests::check_outcome_with_output(b"", |path, fifo| {
            use std::os::unix::fs::FileTypeExt;
            let lease = path.with_file_name("orphan.lease");
            std::fs::rename(path, &lease).unwrap();
            let draft = super::DraftFile::create(path.parent().unwrap(), "fresh prompt").expect("one lease prevented a new draft");
            assert_eq!(std::fs::read_to_string(draft.path()).unwrap(), "fresh prompt");
            if fifo {
                assert!(std::fs::symlink_metadata(&lease).unwrap().file_type().is_fifo());
                std::fs::rename(lease, path).unwrap();
            } else {
                assert!(!lease.exists());
                std::fs::write(path, b"").unwrap();
            }
            drop(draft);
        }, |path, fifo, warning| {
            if fifo {
                assert!(warning.contains("warning: draft cleanup skipped") && warning.contains(&path.with_file_name("orphan.lease").display().to_string()) && warning.contains("FIFO"), "{warning}");
            }
        });
    }

    #[test]
    fn a_leftover_entry_beside_a_free_lease_is_skipped_and_named_and_a_new_draft_is_still_made() {
        let dir = crate::storage::scratch::root().join(format!("draft-leftover-{}-{}", std::process::id(), crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lease = dir.join("orphan.lease");
        std::fs::write(&lease, b"").unwrap();
        let blocker = dir.join("orphan.txt");
        std::fs::create_dir(&blocker).unwrap();
        std::fs::write(blocker.join("inside"), b"kept").unwrap();
        let freed = dir.join("freed.lease");
        std::fs::write(&freed, b"").unwrap();
        std::fs::write(dir.join("freed.txt"), b"abandoned").unwrap();
        let warnings = super::sweep_locked(&dir).expect("a leftover entry stopped the draft cleanup");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("warning: draft cleanup skipped") && warnings[0].contains(&blocker.display().to_string()) && warnings[0].contains("remove"), "{warnings:?}");
        assert!(!freed.exists() && !dir.join("freed.txt").exists(), "the free lease beside it was not cleaned up");
        assert!(blocker.join("inside").exists());
        let draft = super::DraftFile::create(&dir, "fresh prompt").expect("a leftover entry prevented a new draft");
        assert_eq!(std::fs::read_to_string(draft.path()).unwrap(), "fresh prompt");
        drop(draft);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
