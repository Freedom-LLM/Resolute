use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub struct Guard {
    file: Option<std::fs::File>,
    refused: Option<std::io::ErrorKind>,
}

impl Guard {
    pub fn was_taken(&self) -> bool {
        self.file.is_some()
    }

    pub fn refused_kind(&self) -> std::io::ErrorKind {
        self.refused.unwrap_or(std::io::ErrorKind::Other)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            use std::os::fd::AsRawFd;
            // SAFETY: the descriptor is owned by this struct and open until the
            // end of this scope.
            unsafe {
                libc::flock(file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

pub const LOCK_SUFFIX: &str = ".lock";

pub fn delivery_claim_path(layout: &crate::storage::Layout, agent: &str) -> std::path::PathBuf {
    layout.agents().join(format!(".{agent}-message_delivery.claim"))
}

pub fn lock_name_of(name: &str) -> String {
    format!("{name}{LOCK_SUFFIX}")
}

pub fn lock_file_of(path: &Path) -> Option<std::path::PathBuf> {
    let name = path.file_name()?;
    Some(path.with_file_name(lock_name_of(&name.to_string_lossy())))
}

#[cfg(test)]
std::thread_local! { pub static LOCK_WAIT_IN_THIS_TEST: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) }; }

pub fn exclusive(path: &Path) -> Guard {
    #[cfg(test)]
    if let Some(wait) = LOCK_WAIT_IN_THIS_TEST.with(std::cell::Cell::get) { return exclusive_within(path, wait); }
    exclusive_within(path, LOCK_WAIT)
}

#[cfg(test)]
static WAITERS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub fn waiters_seen_on(path: &Path) -> usize {
    let lock_path = lock_file_of(path);
    WAITERS.lock().unwrap().iter().filter(|seen| Some(*seen) == lock_path.as_ref()).count()
}

pub fn exclusive_within(path: &Path, wait: std::time::Duration) -> Guard {
    let lock_path = match lock_file_of(path) {
        Some(lock_path) => lock_path,
        None => {
            return Guard {
                file: None,
                refused: Some(std::io::ErrorKind::InvalidInput),
            };
        }
    };
    if let Some(parent) = lock_path.parent()
        && std::fs::create_dir_all(parent).is_ok() {
            let _ = super::tree::tighten_dir(parent);
        }
    let file = match super::atomic::open_regular_for_append(
        std::fs::OpenOptions::new().create(true).append(true).mode(super::perms::DATA_DEFAULT),
        0,
        &lock_path,
    )
    {
        Ok(file) => file,
        Err(err) => {
            return Guard {
                file: None,
                refused: Some(err.kind()),
            };
        }
    };
    hold_opened(file, lock_path, wait)
}

pub fn exclusive_opened(file: std::fs::File, path: &Path) -> Guard {
    hold_opened(file, path.to_path_buf(), LOCK_WAIT)
}

fn hold_opened(file: std::fs::File, _lock_path: std::path::PathBuf, wait: std::time::Duration) -> Guard {
    use std::os::fd::AsRawFd;
    let deadline = std::time::Instant::now() + wait;
    let mut pause = std::time::Duration::from_millis(1);
    #[cfg(test)]
    let mut waiting_noted = false;
    loop {
        // SAFETY: a valid descriptor for a file this process just opened.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Guard { file: Some(file), refused: None };
        }
        let err = std::io::Error::last_os_error();
        let held_elsewhere = err.kind() == std::io::ErrorKind::WouldBlock || err.kind() == std::io::ErrorKind::Interrupted;
        if !held_elsewhere {
            return Guard { file: None, refused: Some(err.kind()) };
        }
        #[cfg(test)]
        if !waiting_noted {
            waiting_noted = true;
            WAITERS.lock().unwrap().push(_lock_path.clone());
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Guard { file: None, refused: Some(std::io::ErrorKind::TimedOut) };
        }
        std::thread::sleep(pause.min(deadline - now));
        pause = (pause * 2).min(std::time::Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe_lock_case(reader_present: bool) {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            use std::os::unix::fs::OpenOptionsExt;
            let data = fixture.with_extension("data");
            let lock = lock_file_of(&data).unwrap();
            std::fs::rename(fixture, &lock).unwrap();
            let reader = reader_present.then(|| std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&lock).unwrap());
            let guard = exclusive_within(&data, std::time::Duration::from_millis(100));
            assert_eq!(guard.was_taken(), !fifo, "a non-regular companion was claimed as a lock");
            if fifo { assert_eq!(guard.refused_kind(), std::io::ErrorKind::InvalidInput); }
            drop(guard);
            drop(reader);
            std::fs::rename(&lock, fixture).unwrap();
        });
    }

    #[test]
    fn a_companion_pipe_without_a_reader_is_refused() { pipe_lock_case(false); }

    #[test]
    fn a_companion_pipe_with_a_reader_is_refused() { pipe_lock_case(true); }

    #[test]
    fn a_lock_held_too_long_is_refused_after_its_wait_and_taken_once_it_is_let_go() {
        let dir = crate::storage::scratch::root().join(format!("resolute-lock-wait-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        let holder = exclusive(&path);
        assert!(holder.was_taken(), "the control: the first taker did not get the lock");
        let begun = std::time::Instant::now();
        let waited = exclusive_within(&path, std::time::Duration::from_millis(200));
        let took = begun.elapsed();
        assert!(!waited.was_taken(), "a lock someone holds was taken twice");
        assert_eq!(waited.refused_kind(), std::io::ErrorKind::TimedOut, "a wait that ran out did not say it timed out");
        assert!(took < std::time::Duration::from_secs(5), "the wait went on for {took:?}, past the 200 ms it was given");
        let path_again = path.clone();
        let waiter = std::thread::spawn(move || exclusive_within(&path_again, std::time::Duration::from_secs(10)).was_taken());
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(holder);
        let taken = waiter.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(taken, "a lock let go of while another waited was not taken by the waiter");
    }

    #[test]
    fn the_lock_file_of_a_path_is_the_one_exclusive_takes() {
        let dir = crate::storage::scratch::root().join(format!("resolute-lock-name-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("queue.jsonl");
        let held = exclusive(&path);
        let named = lock_file_of(&path).expect("a path with a file name has a lock file");
        let exists = named.exists();
        let nameless = lock_file_of(Path::new("/"));
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(exists, "exclusive took a lock at a file other than {}", named.display());
        assert_eq!(named.file_name().unwrap().to_string_lossy(), lock_name_of("queue.jsonl"));
        assert!(nameless.is_none(), "a path with no file name was given a lock file");
    }

    #[test]
    fn the_directory_the_lock_creates_is_not_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-lock-mode-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let nested = dir.join(".resolute");
        assert!(
            !nested.exists(),
            "the directory is there before the lock made it"
        );

        let held = exclusive(&nested.join("metrics.jsonl"));
        assert!(
            held.was_taken(),
            "the lock was not taken, so nothing was created"
        );
        let mode = std::fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            mode, 0o700,
            "the lock created a data directory at the umask, so a project's metrics \
             and the lock serializing them are readable by every account on the host"
        );
    }

    #[test]
    fn two_writers_of_one_file_take_it_in_turns() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-lock-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let guarded = dir.join("ledger.jsonl");
        std::fs::write(&guarded, "0\n").unwrap();

        let mut threads = Vec::new();
        for _ in 0..8 {
            let guarded = guarded.clone();
            threads.push(std::thread::spawn(move || {
                let _held = exclusive(&guarded);
                let current: u32 = std::fs::read_to_string(&guarded)
                    .unwrap_or_default()
                    .trim()
                    .parse()
                    .unwrap_or(0);
                std::thread::sleep(std::time::Duration::from_millis(5));
                std::fs::write(&guarded, format!("{}\n", current + 1)).unwrap();
            }));
        }
        for thread in threads {
            thread.join().expect("a writer panicked");
        }

        let total: u32 = std::fs::read_to_string(&guarded)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(total, 8, "writers overwrote one another under the lock");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lock_file_sits_beside_the_file_and_not_on_it() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-lockside-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let guarded = dir.join("ledger.jsonl");
        {
            let _held = exclusive(&guarded);
            assert!(dir.join("ledger.jsonl.lock").exists());
        }
        assert!(!guarded.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
