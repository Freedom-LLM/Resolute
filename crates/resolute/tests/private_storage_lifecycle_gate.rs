mod common;

use common::{Fixture, reads};
use resolute::storage::{Layout, automations::Automations, perms::Policy, prompts::Library, schedule::Schedule};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).expect("inspect stored file permissions").permissions().mode() & 0o777
}

#[test]
fn database_pages_and_live_journals_are_private_before_the_store_returns() {
    for wanted in [0o600, 0o640] {
        let fixture = Fixture::new("private-db");
        let layout = Layout::at(fixture.home());
        let policy = Policy::new(wanted);
        let prompts = Library::open(&layout, policy).expect("open prompt library");
        let automations = Automations::at(layout.automations(), policy).expect("open automations");
        let schedule = Schedule::at(layout.schedule_dir(), policy).expect("open schedule");
        for db in [layout.prompts_db(), layout.automations().join("automations.db"), layout.schedule_dir().join("schedule.db")] {
            for suffix in ["", "-wal", "-shm"] {
                let path = std::path::PathBuf::from(format!("{}{suffix}", db.display()));
                println!("OPEN {} {:04o}", path.file_name().expect("store filename").to_string_lossy(), mode(&path));
                assert_eq!(mode(&path), wanted, "SQLite opened a private store with a differently protected page or journal");
            }
        }
        drop((prompts, automations, schedule));
        for db in [layout.prompts_db(), layout.automations().join("automations.db"), layout.schedule_dir().join("schedule.db")] {
            assert!(db.is_file(), "closing a store removed its durable data");
            for suffix in ["-wal", "-shm"] {
                let path = std::path::PathBuf::from(format!("{}{suffix}", db.display()));
                println!("CLOSED {} exists={}", path.file_name().expect("journal filename").to_string_lossy(), path.exists());
                assert!(!path.exists(), "SQLite did not release its cleanly closed journal");
            }
        }
    }
}

#[test]
fn reopening_a_store_tightens_existing_journals_without_erasing_recovery_bytes() {
    let fixture = Fixture::new("existing-db");
    let path = fixture.home().join("library.db");
    let first = Library::open_at(&path, Policy::default()).expect("first connection");
    let raw = rusqlite::Connection::open(&path).expect("write fixture database");
    raw.execute_batch("CREATE TABLE recovery (body TEXT); INSERT INTO recovery VALUES ('private recovery bytes');").expect("commit recovery data");
    for suffix in ["", "-wal", "-shm"] {
        std::fs::set_permissions(format!("{}{suffix}", path.display()), std::fs::Permissions::from_mode(0o644)).expect("plant legacy permissions");
    }
    let second = Library::open_at(&path, Policy::default()).expect("reopen private store");
    for suffix in ["", "-wal", "-shm"] {
        let held = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        println!("REOPEN {suffix:?} mode={:04o}", mode(&held));
        assert_eq!(mode(&held), 0o600, "existing journal was left readable");
    }
    let body: String = raw.query_row("SELECT body FROM recovery", [], |row| row.get(0)).expect("recover committed bytes");
    assert_eq!(body, "private recovery bytes", "permission repair changed functional data");
    drop((first, second, raw));
}

#[test]
fn a_database_symlink_is_refused_without_changing_the_target() {
    let fixture = Fixture::new("linked-db");
    let target = fixture.home().join("original");
    let link = fixture.home().join("library.db");
    drop(Library::open_at(&target, Policy::default()).expect("original database"));
    let original = reads::must_read_bytes(&target);
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).expect("original mode");
    std::os::unix::fs::symlink(&target, &link).expect("database symlink");
    assert!(Library::open_at(&link, Policy::default()).is_err(), "a database path followed an unrelated file");
    assert_eq!(reads::must_read_bytes(&target), original);
    assert_eq!(mode(&target), 0o644, "the refused path changed another file's mode");
}

fn watch_private(path: &Path, action: impl FnOnce()) {
    let done = std::sync::atomic::AtomicBool::new(false);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let watch = scope.spawn(|| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            let mut samples = 0;
            let mut exposed = Vec::new();
            barrier.wait();
            while !done.load(std::sync::atomic::Ordering::Acquire) && std::time::Instant::now() < deadline {
                match std::fs::metadata(path) {
                    Ok(meta) => {
                        samples += 1;
                        let held = meta.permissions().mode() & 0o777;
                        if held & 0o077 != 0 && exposed.last() != Some(&held) { exposed.push(held); }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => panic!("cannot inspect the output while it is written: {err}"),
                }
                std::thread::yield_now();
            }
            (samples, exposed)
        });
        barrier.wait();
        action();
        done.store(true, std::sync::atomic::Ordering::Release);
        let (samples, exposed) = watch.join().expect("permission observer");
        println!("WRITE samples={samples} exposed_modes={exposed:?} final={:04o}", mode(path));
        assert!(exposed.is_empty(), "private output was readable while it was being written: {exposed:?}");
        assert_eq!(mode(path), 0o600);
    });
}

fn incompressible() -> Vec<u8> {
    let mut state = 0x1735acb9u32;
    (0..16 * 1024 * 1024).map(|_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u8
    }).collect()
}

#[test]
fn compressed_logs_are_private_from_creation_and_preserve_the_original_bytes() {
    let fixture = Fixture::new("private-gzip");
    let layout = Layout::at(fixture.home());
    let bytes = incompressible();
    let raw = layout.rotated_log(1);
    std::fs::write(&raw, &bytes).expect("rotated log fixture");
    let target = layout.compressed_log(1);
    watch_private(&target, || {
        let lifecycle = resolute::storage::logrotate::LogLifecycle { retain_days: 0, ..Default::default() };
        resolute::storage::logrotate::compress_aged(&layout, lifecycle, Policy::default()).expect("compress aged log");
    });
    let mut restored = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(reads::must_read_bytes(&target).as_slice()), &mut restored).expect("decode stored log");
    assert_eq!(restored, bytes, "compression altered source history");
    assert!(!raw.exists(), "successful compression retained its raw duplicate");
}

#[test]
fn an_explicit_raw_backup_is_private_during_writing() {
    let fixture = Fixture::new("private-export");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/v1\"\n");
    std::fs::write(fixture.home().join("payload"), incompressible()).expect("raw backup payload");
    let archive = fixture.root.join("private.tar.gz");
    watch_private(&archive, || {
        let result = fixture.cli(&["export", archive.to_str().expect("archive path"), "--with-secrets"]);
        println!("{}", result.all());
        assert!(result.ok, "{}", result.all());
    });
}

#[test]
fn a_backup_never_follows_a_dangling_destination_link() {
    let fixture = Fixture::new("linked-export");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1/v1\"\n");
    let target = fixture.root.join("not-created");
    let link = fixture.root.join("linked.tar.gz");
    std::os::unix::fs::symlink(&target, &link).expect("dangling archive link");
    let result = fixture.cli(&["export", link.to_str().expect("link path"), "--with-secrets"]);
    println!("LINK {}", result.all());
    assert!(!result.ok && !target.exists(), "export followed a dangling link: {}", result.all());
}

#[test]
fn restoring_a_private_member_protects_its_bytes_before_writing_them() {
    let fixture = Fixture::new("private-import");
    let target = fixture.home().join("private.dat");
    let bytes = incompressible();
    let entry = resolute::storage::archive::Entry {
        path: "private.dat".into(), is_dir: false, mode: 0o600,
        data: bytes.clone(), link: None,
    };
    watch_private(&target, || {
        resolute::storage::archive::unpack(&[entry], &fixture.home()).expect("restore private member");
    });
    assert_eq!(reads::must_read_bytes(&target), bytes, "restore changed the operator's source bytes");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).expect("existing broad destination");
    let replacement = resolute::storage::archive::Entry {
        path: "private.dat".into(), is_dir: false, mode: 0o600,
        data: bytes.clone(), link: None,
    };
    resolute::storage::archive::unpack(&[replacement], &fixture.home()).expect("replace private member");
    assert_eq!(mode(&target), 0o600);
    assert_eq!(reads::must_read_bytes(&target), bytes);
    let alias = fixture.home().join("alias");
    std::fs::write(&alias, "replace me").expect("occupied alias forces copy fallback");
    let linked = resolute::storage::archive::Entry {
        path: "alias".into(), is_dir: false, mode: 0o600,
        data: Vec::new(), link: Some("private.dat".into()),
    };
    resolute::storage::archive::unpack(&[linked], &fixture.home()).expect("restore hardlink through fallback");
    assert_eq!(reads::must_read_bytes(&alias), bytes);
    assert_eq!(mode(&alias), 0o600);
}

#[test]
fn an_import_destination_link_does_not_replace_another_file() {
    let fixture = Fixture::new("linked-import");
    let target = fixture.root.join("original");
    std::fs::write(&target, "keep these bytes").expect("original file");
    let link = fixture.home().join("link");
    std::os::unix::fs::symlink(&target, &link).expect("import destination link");
    let entry = resolute::storage::archive::Entry {
        path: "link".into(), is_dir: false, mode: 0o600,
        data: b"replacement".to_vec(), link: None,
    };
    assert!(resolute::storage::archive::unpack(&[entry], &fixture.home()).is_err(), "restore followed a destination link");
    assert_eq!(reads::must_read(&target), "keep these bytes");
}

#[test]
fn an_existing_hardlink_source_link_does_not_expose_another_file() {
    let fixture = Fixture::new("linked-existing-source");
    let outside = fixture.root.join("outside-source");
    std::fs::write(&outside, b"outside bytes").unwrap();
    std::os::unix::fs::symlink(&outside, fixture.home().join("private.dat")).unwrap();
    let entry = resolute::storage::archive::Entry { path: "alias".into(), is_dir: false, mode: 0o600, data: Vec::new(), link: Some("private.dat".into()) };
    assert!(resolute::storage::archive::unpack(&[entry], &fixture.home()).is_err());
    assert!(!fixture.home().join("alias").exists());
    assert_eq!(std::fs::read(outside).unwrap(), b"outside bytes");
}
