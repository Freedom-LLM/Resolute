mod common;

use common::Fixture;
use resolute::storage::{Layout, stores};
use rusqlite::Connection;

struct Journal {
    fixture: Fixture,
    database: std::path::PathBuf,
    writer: Connection,
    reader: Connection,
}

impl Journal {
    fn held() -> Self {
        let fixture = Fixture::new("busy-backup");
        let database = fixture.home().join("prompts/library.db");
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        let writer = Connection::open(&database).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE held(value TEXT); INSERT INTO held VALUES ('earlier');").unwrap();
        let reader = Connection::open(&database).unwrap();
        reader.execute_batch("BEGIN;").unwrap();
        let count: i64 = reader.query_row("SELECT count(*) FROM held", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 1);
        writer.execute("INSERT INTO held VALUES ('later')", []).unwrap();
        let checkpoint: (i64, i64, i64) = writer.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
        assert!(checkpoint.1 > checkpoint.2, "no committed page is held back: {checkpoint:?}");
        Self { fixture, database, writer, reader }
    }
}

#[test]
fn a_busy_checkpoint_cannot_be_reported_as_flushed() {
    let journal = Journal::held();
    let result = stores::checkpoint(&journal.database);
    assert!(result.is_err(), "the busy checkpoint was accepted: {result:?}");
    let result = stores::checkpoint_every_database(&Layout::at(journal.fixture.home()), &stores::Roots::under_home(&Layout::at(journal.fixture.home())));
    assert!(result.as_ref().is_err_and(|why| why.contains("library.db") && why.contains("busy")), "{result:?}");
    journal.reader.execute_batch("ROLLBACK;").unwrap();
    let flushed = stores::checkpoint_every_database(&Layout::at(journal.fixture.home()), &stores::Roots::under_home(&Layout::at(journal.fixture.home()))).unwrap();
    assert!(flushed.contains(&std::path::PathBuf::from("prompts/library.db")));
}

#[test]
fn a_busy_backup_is_refused_and_a_settled_backup_preserves_the_late_row() {
    let journal = Journal::held();
    let target = journal.fixture.root.join("backup.tar.gz");
    let result = journal.fixture.cli(&["export", target.to_str().unwrap(), "--with-secrets"]);
    println!("BUSY\n{}\nexit={:?} archive_exists={}", result.all(), result.code, target.exists());
    assert!(!result.ok && !target.exists(), "{}", result.all());
    assert!(result.all().contains("library.db") && result.all().contains("busy"), "{}", result.all());
    journal.reader.execute_batch("ROLLBACK;").unwrap();
    let result = journal.fixture.cli(&["export", target.to_str().unwrap(), "--with-secrets"]);
    println!("SETTLED\n{}\nexit={:?} archive_exists={}", result.all(), result.code, target.exists());
    assert!(result.ok, "{}", result.all());
    let entries = resolute::storage::archive::read(std::fs::File::open(&target).unwrap()).unwrap();
    assert!(!entries.iter().any(|entry| entry.path.to_string_lossy().ends_with("-wal")));
    let database = entries.iter().find(|entry| entry.path == std::path::Path::new("prompts/library.db")).unwrap();
    let restored = journal.fixture.root.join("restored.db");
    std::fs::write(&restored, &database.data).unwrap();
    let connection = Connection::open(restored).unwrap();
    let count: i64 = connection.query_row("SELECT count(*) FROM held WHERE value = 'later'", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 1);
    let live: i64 = journal.writer.query_row("SELECT count(*) FROM held", [], |row| row.get(0)).unwrap();
    assert_eq!(live, 2);
}
