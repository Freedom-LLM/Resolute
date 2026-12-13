use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use flate2::Compression;
use flate2::write::GzEncoder;

use super::Layout;
use super::perms::{Class, Policy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogLifecycle {
    pub max_size_mb: u64,
    pub retain_days: u64,
    pub compressed_retain_days: u64,
}

impl Default for LogLifecycle {
    fn default() -> Self {
        LogLifecycle {
            max_size_mb: 10,
            retain_days: 5,
            compressed_retain_days: 10,
        }
    }
}

impl LogLifecycle {
    pub fn from_config(config: &crate::config::Config) -> Self {
        let d = LogLifecycle::default();
        let get = |key: &str, fallback: u64| -> u64 {
            config
                .get(key)
                .and_then(|e| e.node.as_integer())
                .map(|v| v.max(0) as u64)
                .unwrap_or(fallback)
        };
        LogLifecycle {
            max_size_mb: get("daemon_log.max_size_mb", d.max_size_mb),
            retain_days: get("daemon_log.retain_days", d.retain_days),
            compressed_retain_days: get(
                "daemon_log.compressed_retain_days",
                d.compressed_retain_days,
            ),
        }
    }

    pub fn of_the_operator(home: &Path) -> Self {
        let paths = crate::config::load::Paths::discover_under(home, home);
        crate::config::load(&paths).map(|config| LogLifecycle::from_config(&config)).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    pub rotated: bool,
    pub compressed: Vec<PathBuf>,
    pub deleted: Vec<PathBuf>,
}

pub fn open_auxiliary(path: &Path, cfg: LogLifecycle, policy: Policy) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let guard = super::lock::exclusive(path);
    if !guard.was_taken() {
        return Err(io::Error::new(guard.refused_kind(), format!("{} could not be claimed for log rotation", path.display())));
    }
    let open = || super::atomic::open_regular_for_append(std::fs::OpenOptions::new().create(true).append(true).mode(policy.mode_for(Class::Data)), libc::O_NOFOLLOW, path);
    let mut file = open()?;
    if file.metadata()?.len() >= cfg.max_size_mb.saturating_mul(1024 * 1024) {
        drop(file);
        rotate_numbered(path, 2, policy)?;
        file = open()?;
    }
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(policy.mode_for(Class::Data)))?;
    Ok(file)
}

pub fn sweep(layout: &Layout, cfg: LogLifecycle, policy: Policy) -> io::Result<Swept> {
    rotate_startup_output(layout, cfg, policy)?;
    Ok(Swept {
        rotated: rotate_if_oversized(layout, cfg, policy)?,
        compressed: compress_aged(layout, cfg, policy)?,
        deleted: delete_expired(layout, cfg)?,
    })
}

pub fn oversized(layout: &Layout, cfg: LogLifecycle) -> io::Result<bool> {
    for live in [layout.daemon_log(), layout.root().join("daemon-start.log")] {
        match std::fs::symlink_metadata(&live) {
            Ok(meta) if meta.is_file() => {
                if meta.len() >= cfg.max_size_mb.saturating_mul(1024 * 1024) { return Ok(true); }
            }
            Ok(_) => return Err(unexamined(&live, io::Error::other("the log is not a regular unlinked file"))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(unexamined(&live, err)),
        }
    }
    Ok(false)
}

fn rotate_startup_output(layout: &Layout, cfg: LogLifecycle, policy: Policy) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = layout.root().join("daemon-start.log");
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_file() => return Err(unexamined(&path, io::Error::other("the startup log is not a regular unlinked file"))),
        Ok(meta) if meta.len() < cfg.max_size_mb.saturating_mul(1024 * 1024) => return Ok(()),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(unexamined(&path, err)),
    }
    let guard = super::lock::exclusive(&path);
    if !guard.was_taken() { return Err(unexamined(&path, io::Error::new(guard.refused_kind(), "the startup log could not be claimed for rotation"))); }
    let file = match std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(unexamined(&path, err)),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() { return Err(unexamined(&path, io::Error::other("the startup log is not a regular file"))); }
    if metadata.len() < cfg.max_size_mb.saturating_mul(1024 * 1024) { return Ok(()); }
    let copy = path.with_file_name(format!("daemon-start.log.copy.{}.{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let mut archive = std::fs::OpenOptions::new().write(true).create_new(true).mode(policy.mode_for(Class::Data)).custom_flags(libc::O_NOFOLLOW).open(&copy)?;
    let result = (|| {
        let copied = io::copy(&mut &file, &mut archive)?;
        if copied < metadata.len() { return Err(io::Error::other("the startup log shrank while it was copied")); }
        archive.sync_all()?;
        let one = path.with_file_name("daemon-start.log.1");
        let two = path.with_file_name("daemon-start.log.2");
        if there(&one)? { std::fs::rename(&one, &two)?; }
        std::fs::rename(&copy, &one)?;
        file.set_len(0)?;
        file.sync_all()?;
        std::fs::File::open(layout.root())?.sync_all()
    })();
    if result.is_err() { let _ = std::fs::remove_file(copy); }
    result
}

fn unexamined(path: &Path, err: io::Error) -> io::Error {
    io::Error::new(
        err.kind(),
        format!(
            "{} could not be examined ({err}), so the logs were left as they are rather than \
             rotated around it",
            path.display()
        ),
    )
}

fn there(path: &Path) -> io::Result<bool> {
    path.try_exists().map_err(|err| unexamined(path, err))
}

pub fn rotate_if_oversized(layout: &Layout, cfg: LogLifecycle, policy: Policy) -> io::Result<bool> {
    match std::fs::symlink_metadata(layout.daemon_log()) {
        Ok(meta) if meta.is_file() && meta.len() >= cfg.max_size_mb.saturating_mul(1024 * 1024) => {}
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(unexamined(&layout.daemon_log(), err)),
    }
    rotate(layout, policy)?;
    Ok(true)
}

pub fn rotate(layout: &Layout, policy: Policy) -> io::Result<()> {
    let live = layout.daemon_log();
    if !there(&live)? { return Ok(()); }
    let archives = numbered_archives(layout, false)?;
    if archives.last().is_some_and(|(number, _)| *number == u32::MAX) {
        return Err(io::Error::other("the log archive number cannot be advanced"));
    }
    for (number, path) in archives.into_iter().rev() {
        std::fs::rename(path, layout.rotated_log(number + 1))?;
    }
    std::fs::rename(live, layout.rotated_log(1))?;
    apply_mode(&layout.rotated_log(1), policy)
}

fn rotate_numbered(live: &Path, keep: u32, policy: Policy) -> io::Result<()> {
    if !there(live)? { return Ok(()); }
    let name = live.file_name().unwrap_or_default().to_string_lossy();
    let numbered = |number| live.with_file_name(format!("{name}.{number}"));
    if there(&numbered(keep))? { std::fs::remove_file(numbered(keep))?; }
    for number in (1..keep).rev() {
        let from = numbered(number);
        if there(&from)? { std::fs::rename(from, numbered(number + 1))?; }
    }
    std::fs::rename(live, numbered(1))?;
    apply_mode(&numbered(1), policy)?;
    Ok(())
}

pub fn compress_aged(
    layout: &Layout,
    cfg: LogLifecycle,
    policy: Policy,
) -> io::Result<Vec<PathBuf>> {
    let mut done = Vec::new();
    let Some(cutoff) = days(cfg.retain_days) else {
        return Ok(done);
    };

    for (_, raw) in numbered_archives(layout, false)?.into_iter().rev() {
        if !there(&raw)? || age(&raw)? < cutoff {
            continue;
        }

        let compressed = numbered_archives(layout, true)?;
        if compressed.last().is_some_and(|(number, _)| *number == u32::MAX) {
            return Err(io::Error::other("the compressed log archive number cannot be advanced"));
        }
        for (m, from) in compressed.into_iter().rev() {
            if there(&from)? {
                std::fs::rename(&from, layout.compressed_log(m + 1))?;
                if let Some(earlier) = done.iter_mut().find(|held| **held == from) {
                    *earlier = layout.compressed_log(m + 1);
                }
            }
        }
        let gz = layout.compressed_log(1);
        compress_file(&raw, &gz, policy)?;
        std::fs::remove_file(&raw)?;
        done.push(gz);
    }
    Ok(done)
}

pub fn delete_expired(layout: &Layout, cfg: LogLifecycle) -> io::Result<Vec<PathBuf>> {
    let mut done = Vec::new();
    let Some(cutoff) = days(cfg.compressed_retain_days) else {
        return Ok(done);
    };

    for (_, gz) in numbered_archives(layout, true)? {
        if !there(&gz)? || age(&gz)? < cutoff {
            continue;
        }
        std::fs::remove_file(&gz)?;
        done.push(gz);
    }
    Ok(done)
}

fn days(count: u64) -> Option<Duration> {
    count.checked_mul(86_400).map(Duration::from_secs)
}

fn compress_file(src: &Path, dst: &Path, policy: Policy) -> io::Result<()> {
    let bytes = crate::storage::atomic::read_regular(src)?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&bytes)?;
    super::atomic::write_replace(dst, &encoder.finish()?, policy, Class::Data)
}

fn apply_mode(path: &Path, policy: Policy) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(policy.mode_for(Class::Data));
    std::fs::set_permissions(path, perms)
}

fn age(path: &Path) -> io::Result<Duration> {
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(SystemTime::now()
        .duration_since(modified)
        .unwrap_or(Duration::ZERO))
}

fn numbered_archives(layout: &Layout, compressed: bool) -> io::Result<Vec<(u32, PathBuf)>> {
    let live = layout.daemon_log();
    let parent = live.parent().unwrap_or_else(|| Path::new("."));
    let prefix = format!("{}.", live.file_name().unwrap_or_default().to_string_lossy());
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(unexamined(parent, err)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| unexamined(parent, err))?;
        let name = entry.file_name();
        let Some(tail) = name.to_str().and_then(|name| name.strip_prefix(&prefix)) else { continue };
        let digits = if compressed {
            let Some(digits) = tail.strip_suffix(".gz") else { continue };
            digits
        } else {
            tail
        };
        let Ok(number) = digits.parse::<u32>() else { continue };
        if number == 0 || number.to_string() != digits { continue; }
        if there(&entry.path())? { found.push((number, entry.path())); }
    }
    found.sort_by_key(|(number, _)| *number);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn the_sweep_rotates_startup_output_without_replacing_its_open_file() {
        use std::os::unix::fs::MetadataExt;
        let layout = tree("held-startup");
        let path = layout.root().join("daemon-start.log");
        let cfg = LogLifecycle { max_size_mb: 1, ..Default::default() };
        let mut held = open_auxiliary(&path, cfg, Policy::default()).unwrap();
        let inode = held.metadata().unwrap().ino();
        held.write_all(b"first stderr line\n").unwrap();
        held.set_len(1024 * 1024).unwrap();
        assert!(oversized(&layout, cfg).unwrap(), "a large startup log never triggers the daemon sweep");
        sweep(&layout, cfg, Policy::default()).unwrap();
        assert_eq!(held.metadata().unwrap().len(), 0, "the daemon's held stderr file was not truncated");
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        assert!(std::fs::read(path.with_file_name("daemon-start.log.1")).unwrap().starts_with(b"first stderr line\n"));
        held.write_all(b"after the sweep\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "after the sweep\n");
        assert!(!oversized(&layout, cfg).unwrap(), "small startup control was rotated");
        for generation in 0..3 {
            held.set_len(1024 * 1024).unwrap();
            sweep(&layout, cfg, Policy::default()).unwrap();
            held.write_all(format!("generation {generation}\n").as_bytes()).unwrap();
        }
        assert!(path.with_file_name("daemon-start.log.2").exists());
        assert!(!path.with_file_name("daemon-start.log.3").exists());
        eprintln!("held stderr: same inode, copied then truncated, further output at live path; two prior copies; small control retained");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn auxiliary_logs_rotate_at_the_daemon_limit_and_keep_two_copies() {
        use std::io::Write;
        for name in ["update.log", "daemon-start.log"] {
            let layout = tree(name);
            let path = layout.root().join(name);
            let cfg = LogLifecycle { max_size_mb: 1, ..Default::default() };
            for generation in 0..4 {
                let mut file = open_auxiliary(&path, cfg, Policy::default()).unwrap();
                assert_eq!(file.metadata().unwrap().len(), 0, "{name}: an oversized log was opened for another append");
                writeln!(file, "generation {generation}").unwrap();
                file.set_len(1024 * 1024).unwrap();
            }
            assert!(path.with_file_name(format!("{name}.1")).exists());
            assert!(path.with_file_name(format!("{name}.2")).exists());
            assert!(!path.with_file_name(format!("{name}.3")).exists());
            eprintln!("{name}: four generations measured; live log and two prior copies retained");
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
    }

    fn tree(name: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-rot-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    #[test]
    fn a_log_the_sweep_cannot_examine_stops_it_rather_than_reading_as_small_or_absent() {
        use std::os::unix::fs::PermissionsExt;
        let l = tree("unexamined");
        write(&l.daemon_log(), 64);
        write(&l.rotated_log(1), 64);
        assert!(matches!(oversized(&l, LogLifecycle::default()), Ok(false)), "the control failed");
        std::fs::set_permissions(l.root(), std::fs::Permissions::from_mode(0o600)).unwrap();
        let examinable_anyway = std::fs::metadata(l.daemon_log()).is_ok();
        let size = oversized(&l, LogLifecycle::default()).map_err(|e| e.to_string());
        let swept = sweep(&l, LogLifecycle::default(), Policy::default()).map(|_| ()).map_err(|e| e.to_string());
        let compressed = compress_aged(&l, LogLifecycle::default(), Policy::default()).map_err(|e| e.to_string());
        std::fs::set_permissions(l.root(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(l.root());
        if examinable_anyway {
            crate::enforcement::stood_down(
                "a log this account may not examine",
                Some("this account examined a file in a directory it may not search, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(size.as_ref().is_err_and(|e| e.contains("daemon.log")), "a daemon log that could not be examined read as small: {size:?}");
        assert!(swept.as_ref().is_err_and(|e| e.contains("could not be examined")), "a sweep over logs it could not examine went ahead: {swept:?}");
        assert!(compressed.as_ref().is_err_and(|e| e.contains("daemon.log.1")), "rotated logs that could not be examined read as absent: {compressed:?}");
    }

    fn write(path: &Path, bytes: usize) {
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    fn backdate(path: &Path, days: u64) {
        let when = SystemTime::now() - Duration::from_secs(days * 86_400 + 60);
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(when).unwrap();
    }

    #[test]
    fn fresh_archives_survive_more_than_sixty_four_rotations() {
        let layout = tree("raw-retention");
        let cfg = LogLifecycle { max_size_mb: 1, ..Default::default() };
        for n in 1..=64 {
            std::fs::write(layout.rotated_log(n), format!("generation {}", 64 - n)).unwrap();
        }
        for generation in 64..66 {
            let log = crate::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap();
            log.write(&format!("generation {generation} {}", "x".repeat(1024 * 1024)));
            drop(log);
            crate::daemon::pidfile::check_path(&layout.daemon_log(), "daemon.log_path").unwrap();
            let swept = sweep(&layout, cfg, Policy::default()).unwrap();
            assert!(swept.rotated);
            assert!(swept.compressed.is_empty() && swept.deleted.is_empty());
        }
        let oldest = std::fs::read_to_string(layout.rotated_log(66));
        assert_eq!(oldest.unwrap(), "generation 0", "fresh history was removed before its retention age");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn compressed_archive_discovery_keeps_sparse_high_slots_and_ignores_other_names() {
        let layout = tree("compressed-discovery");
        std::fs::write(layout.compressed_log(70), "expired archive").unwrap();
        std::fs::write(layout.compressed_log(1), "fresh archive").unwrap();
        backdate(&layout.compressed_log(70), 11);
        let unrelated = layout.daemon_log().with_extension("log.070.gz");
        std::fs::write(&unrelated, "not a numbered archive").unwrap();
        let deleted = delete_expired(&layout, LogLifecycle::default()).unwrap();
        assert_eq!(deleted, vec![layout.compressed_log(70)]);
        assert!(layout.compressed_log(1).exists());
        assert!(unrelated.exists());
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn defaults_match_what_is_declared() {
        let d = LogLifecycle::default();
        assert_eq!(d.max_size_mb, 10);
        assert_eq!(d.retain_days, 5);
        assert_eq!(d.compressed_retain_days, 10);
        assert_eq!(d.retain_days + d.compressed_retain_days, 15);
    }

    #[test]
    fn a_small_log_is_not_rotated() {
        let l = tree("small");
        write(&l.daemon_log(), 1024);
        assert!(!rotate_if_oversized(&l, LogLifecycle::default(), Policy::default()).unwrap());
        assert!(l.daemon_log().exists());
        assert!(!l.rotated_log(1).exists());
    }

    #[test]
    fn an_oversized_log_rotates_to_dot_one() {
        let l = tree("oversized");
        let cfg = LogLifecycle {
            max_size_mb: 1,
            ..LogLifecycle::default()
        };
        write(&l.daemon_log(), 2 * 1024 * 1024);

        assert!(rotate_if_oversized(&l, cfg, Policy::default()).unwrap());
        assert!(!l.daemon_log().exists(), "the live log is moved aside");
        assert!(l.rotated_log(1).exists());
    }

    #[test]
    fn rotation_shifts_existing_logs_up_without_clobbering() {
        let l = tree("shift");
        std::fs::write(l.rotated_log(1), b"one").unwrap();
        std::fs::write(l.rotated_log(2), b"two").unwrap();
        std::fs::write(l.daemon_log(), b"live").unwrap();

        rotate(&l, Policy::default()).unwrap();

        assert_eq!(std::fs::read_to_string(l.rotated_log(1)).unwrap(), "live");
        assert_eq!(std::fs::read_to_string(l.rotated_log(2)).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(l.rotated_log(3)).unwrap(), "two");
    }

    #[test]
    fn aged_raw_logs_are_compressed_and_the_raw_removed() {
        let l = tree("compress");
        std::fs::write(l.rotated_log(1), b"old log content").unwrap();
        backdate(&l.rotated_log(1), 6);

        let done = compress_aged(&l, LogLifecycle::default(), Policy::default()).unwrap();
        assert_eq!(done, vec![l.compressed_log(1)]);
        assert!(
            !l.rotated_log(1).exists(),
            "the raw file is replaced by the .gz"
        );
        assert!(l.compressed_log(1).exists());

        let mut decoded = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(l.compressed_log(1)).unwrap())
            .read_to_string(&mut decoded)
            .unwrap();
        assert_eq!(decoded, "old log content");
    }

    #[test]
    fn a_young_raw_log_is_left_alone() {
        let l = tree("young");
        std::fs::write(l.rotated_log(1), b"fresh").unwrap();
        let done = compress_aged(&l, LogLifecycle::default(), Policy::default()).unwrap();
        assert!(done.is_empty());
        assert!(l.rotated_log(1).exists());
    }

    #[test]
    fn zero_retain_days_compresses_immediately() {
        let l = tree("retain-zero");
        std::fs::write(l.rotated_log(1), b"x").unwrap();
        let cfg = LogLifecycle {
            retain_days: 0,
            ..LogLifecycle::default()
        };
        let done = compress_aged(&l, cfg, Policy::default()).unwrap();
        assert_eq!(done.len(), 1);
    }

    #[test]
    fn expired_compressed_logs_are_deleted() {
        let l = tree("expire");
        std::fs::write(l.compressed_log(1), b"gz").unwrap();
        backdate(&l.compressed_log(1), 11);

        let done = delete_expired(&l, LogLifecycle::default()).unwrap();
        assert_eq!(done, vec![l.compressed_log(1)]);
        assert!(!l.compressed_log(1).exists());
    }

    #[test]
    fn a_young_compressed_log_survives() {
        let l = tree("survive");
        std::fs::write(l.compressed_log(1), b"gz").unwrap();
        assert!(
            delete_expired(&l, LogLifecycle::default())
                .unwrap()
                .is_empty()
        );
        assert!(l.compressed_log(1).exists());
    }

    #[test]
    fn zero_compressed_retain_days_deletes_immediately() {
        let l = tree("delete-zero");
        std::fs::write(l.compressed_log(1), b"gz").unwrap();
        let cfg = LogLifecycle {
            compressed_retain_days: 0,
            ..LogLifecycle::default()
        };
        assert_eq!(delete_expired(&l, cfg).unwrap().len(), 1);
    }

    #[test]
    fn a_full_sweep_runs_all_three_stages() {
        let l = tree("sweep");
        let cfg = LogLifecycle {
            max_size_mb: 1,
            retain_days: 5,
            compressed_retain_days: 10,
        };

        write(&l.daemon_log(), 2 * 1024 * 1024);
        std::fs::write(l.rotated_log(1), b"aged raw").unwrap();
        backdate(&l.rotated_log(1), 6);
        std::fs::write(l.compressed_log(4), b"aged gz").unwrap();
        backdate(&l.compressed_log(4), 11);

        let swept = sweep(&l, cfg, Policy::default()).unwrap();
        assert!(swept.rotated);
        assert_eq!(swept.compressed, vec![l.compressed_log(1)]);
        assert_eq!(swept.deleted, vec![l.compressed_log(5)]);
    }

    #[test]
    fn compressing_a_newer_log_keeps_every_older_archive() {
        let l = tree("keep-archives");
        std::fs::write(l.rotated_log(1), b"newer").unwrap();
        backdate(&l.rotated_log(1), 6);
        std::fs::write(l.rotated_log(2), b"older").unwrap();
        backdate(&l.rotated_log(2), 7);
        let mut archived = GzEncoder::new(Vec::new(), Compression::default());
        archived.write_all(b"oldest").unwrap();
        std::fs::write(l.compressed_log(1), archived.finish().unwrap()).unwrap();

        let done = compress_aged(&l, LogLifecycle::default(), Policy::default()).unwrap();

        let read = |n: u32| {
            let mut out = String::new();
            flate2::read::GzDecoder::new(std::fs::File::open(l.compressed_log(n)).unwrap())
                .read_to_string(&mut out)
                .unwrap();
            out
        };
        assert_eq!(
            [read(1), read(2), read(3)],
            ["newer".to_string(), "older".to_string(), "oldest".to_string()],
            "an archive was written over by a newer one, so days of the log are gone \
             before their retention ends"
        );
        assert_eq!(done, vec![l.compressed_log(2), l.compressed_log(1)]);
        assert!(!l.compressed_log(4).exists());
    }

    #[test]
    fn rotated_logs_stay_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let l = tree("perm");
        std::fs::write(l.daemon_log(), b"live").unwrap();
        rotate(&l, Policy::default()).unwrap();
        let mode = std::fs::metadata(l.rotated_log(1))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_missing_log_is_not_an_error() {
        let l = tree("absent");
        let swept = sweep(&l, LogLifecycle::default(), Policy::default()).unwrap();
        assert_eq!(swept, Swept::default());
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::check;

    #[test]
    fn rotated_log_compression_refuses_a_fifo() {
        check(b"log text\n", |path| {
            let output = path.with_file_name("compressed.gz");
            compress_file(path, &output, Policy::default()).map_err(|why| why.to_string())?;
            use std::io::Read;
            let mut text = String::new();
            flate2::read::GzDecoder::new(std::fs::File::open(output).unwrap()).read_to_string(&mut text).unwrap();
            assert_eq!(text, "log text\n");
            Ok(())
        });
    }

}

#[cfg(test)]
mod a_log_that_is_a_pipe {
    #[test]
    fn opening_a_log_that_is_a_pipe_is_refused_instead_of_waiting_for_a_reader() {
        let dir = crate::storage::scratch::root().join(format!("resolute-log-pipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("daemon.stdout.log");
        let named = std::ffi::CString::new(at.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: a valid C string and a literal mode; the call only creates a filesystem node and reports failure through its return value.
        assert_eq!(unsafe { libc::mkfifo(named.as_ptr(), 0o600) }, 0, "the control failed: no FIFO was made");
        let target = at.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(super::open_auxiliary(&target, super::LogLifecycle::default(), super::Policy::default()).map(|_| ()).map_err(|e| e.to_string()));
        });
        let answer = receiver.recv_timeout(std::time::Duration::from_secs(5)).expect("opening a log that is a pipe with no reader was still waiting after 5s");
        let _ = std::fs::remove_dir_all(&dir);
        let why = answer.expect_err("a pipe was opened as a log");
        assert!(why.contains("not a regular file"), "{why}");
    }
}
