use std::path::{Path, PathBuf};

use super::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Store {
    Prompts,
    Notes,
    Automations,
    Schedule,
}

pub static ALL: &[Store] = &[
    Store::Prompts,
    Store::Notes,
    Store::Automations,
    Store::Schedule,
];

impl Store {
    pub fn key(self) -> &'static str {
        match self {
            Store::Prompts => "prompts",
            Store::Notes => "notes",
            Store::Automations => "automations",
            Store::Schedule => "schedule",
        }
    }

    pub fn parse(raw: &str) -> Option<Store> {
        ALL.iter().copied().find(|store| store.key() == raw)
    }

    pub fn config_key(self) -> String {
        format!("stores.{}", self.key())
    }

    pub fn subject(self) -> &'static str {
        match self {
            Store::Prompts => "prompt name",
            Store::Notes => "note title",
            Store::Automations => "automation name",
            Store::Schedule => "calendar name",
        }
    }

    pub fn default_root(self, layout: &Layout) -> PathBuf {
        layout.root().join(self.key())
    }

    pub fn manifest_glob(self) -> String {
        format!("~/.resolute/{}/**", self.key())
    }

    pub fn database(self) -> Option<&'static str> {
        match self {
            Store::Prompts => Some(PROMPTS_FILE),
            Store::Notes => None,
            Store::Automations => Some(AUTOMATIONS_FILE),
            Store::Schedule => Some(SCHEDULE_FILE),
        }
    }
}

pub fn initialization_lock(path: &Path) -> rusqlite::Result<super::lock::Guard> {
    let held = super::lock::exclusive(path);
    if held.was_taken() { return Ok(held); }
    Err(rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(format!("Store initialization at {} is held by another process or cannot be locked. Check its permissions and retry after the other process finishes.", path.display())))))
}

pub fn recorded_schema_version(conn: &rusqlite::Connection) -> rusqlite::Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    let tables: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_version'",
        [],
        |row| row.get(0),
    )?;
    let other_tables: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name != 'schema_version'", [], |row| row.get(0))?;
    let missing = || rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other("This database has no recorded format version. Back it up and move it aside before creating a new store. Nothing was converted.")));
    if tables == 0 {
        return if other_tables == 0 { Ok(None) } else { Err(missing()) };
    }
    let version = conn.query_row("SELECT version FROM schema_version LIMIT 1", [], |row| row.get(0)).optional()?;
    if version.is_none() {
        let mut statement = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name != 'schema_version'")?;
        let names = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for name in names {
            let quoted = name.replace('"', "\"\"");
            let populated: bool = conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM \"{quoted}\" LIMIT 1)"), [], |row| row.get(0))?;
            if populated { return Err(missing()); }
        }
    }
    Ok(version)
}

pub(crate) fn schema_min_reader(conn: &rusqlite::Connection, writer: i64) -> rusqlite::Result<i64> {
    let columns = conn.prepare("PRAGMA table_info(schema_version)")?.query_map([], |row| row.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if !columns.iter().any(|name| name == "min_reader") { return Ok(writer); }
    let oldest: Option<i64> = conn.query_row("SELECT min_reader FROM schema_version LIMIT 1", [], |row| row.get(0))?;
    let oldest = oldest.unwrap_or(writer);
    if oldest < 1 || oldest > writer {
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other("The recorded oldest schema reader is invalid. Restore the store from backup; nothing was converted."))));
    }
    Ok(oldest)
}

pub(crate) fn record_schema_compatibility(conn: &rusqlite::Connection, writer: i64, oldest: i64) -> rusqlite::Result<()> {
    let columns = conn.prepare("PRAGMA table_info(schema_version)")?.query_map([], |row| row.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if !columns.iter().any(|name| name == "min_reader") {
        conn.execute_batch(&format!("ALTER TABLE schema_version ADD COLUMN min_reader INTEGER NOT NULL DEFAULT {oldest}"))?;
    }
    conn.execute("INSERT INTO schema_version (version, min_reader) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM schema_version)", rusqlite::params![writer, oldest])?;
    conn.execute("UPDATE schema_version SET version = MAX(version, ?1), min_reader = MAX(COALESCE(min_reader, ?2), ?2)", rusqlite::params![writer, oldest])?;
    Ok(())
}

pub fn checkpoint(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let conn = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if busy != 0 { return Err("database checkpoint is busy; committed pages remain in its journal".to_string()); }
    Ok(())
}

const TRIES_TO_HOLD_A_QUIET_DATABASE: usize = 5;

#[cfg(test)]
thread_local! {
    pub(crate) static BEFORE_THE_HOLD: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    pub(crate) static UNDER_THE_HOLD: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}

pub fn hold_still(layout: &Layout, databases: &[PathBuf]) -> Result<Vec<rusqlite::Connection>, String> {
    let mut still_changing = Vec::new();
    for _ in 0..TRIES_TO_HOLD_A_QUIET_DATABASE {
        #[cfg(test)]
        if let Some(hook) = BEFORE_THE_HOLD.with(|hook| hook.borrow_mut().take()) { hook(); }
        let held = hold_each(layout, databases)?;
        still_changing = databases.iter().filter(|database| journal_holds_frames(&layout.root().join(database))).cloned().collect();
        if still_changing.is_empty() {
            #[cfg(test)]
            if let Some(hook) = UNDER_THE_HOLD.with(|hook| hook.borrow_mut().take()) { hook(); }
            return Ok(held);
        }
        drop(held);
        for database in &still_changing {
            let _ = checkpoint(&layout.root().join(database));
        }
    }
    let named: Vec<String> = still_changing.iter().map(|database| layout.root().join(database).display().to_string()).collect();
    Err(format!(
        "{} kept changing: each of {TRIES_TO_HOLD_A_QUIET_DATABASE} tries to hold it still found newly committed pages that only its journal held, so nothing was copied. Retry when the work writing to it has finished",
        named.join(", ")
    ))
}

fn kept_in_its_journal(database: &Path) -> bool {
    database.is_file()
        && rusqlite::Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .and_then(|conn| conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0)))
            .is_ok_and(|mode| mode.eq_ignore_ascii_case("wal"))
}

fn journal_holds_frames(database: &Path) -> bool {
    let mut journal = database.as_os_str().to_owned();
    journal.push("-wal");
    match std::fs::metadata(PathBuf::from(journal)) {
        Ok(found) => found.len() > 0,
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}

fn hold_each(layout: &Layout, databases: &[PathBuf]) -> Result<Vec<rusqlite::Connection>, String> {
    databases
        .iter()
        .map(|database| {
            let path = layout.root().join(database);
            let held = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|e| format!("{} could not be opened to hold it still while it is copied: {e}", path.display()))?;
            held.execute_batch("BEGIN")
                .and_then(|()| held.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get::<_, i64>(0)))
                .map_err(|e| format!("{} could not be held still while it is copied: {e}", path.display()))?;
            Ok(held)
        })
        .collect()
}

pub fn checkpoint_every_database(layout: &Layout, roots: &Roots) -> Result<Vec<PathBuf>, String> {
    let mut paths: Vec<PathBuf> = ALL
        .iter()
        .filter_map(|store| store.database().map(|file| roots.get(*store).join(file)))
        .collect();
    paths.push(layout.prompts_db_at_home_root());
    if let Ok(agents) = std::fs::read_dir(layout.agents()) {
        paths.extend(agents.flatten().map(|agent| agent.path().join(crate::daemon::platforms::UPDATES_TAKEN_FILE)).filter(|record| kept_in_its_journal(record)));
    }

    let mut flushed = Vec::new();
    for path in paths.into_iter().filter(|path| path.is_file()) {
        checkpoint(&path).map_err(|why| format!("Cannot checkpoint {}: {why}", path.display()))?;
        if let Ok(relative) = path.strip_prefix(layout.root()) {
            flushed.push(relative.to_path_buf());
        }
    }
    Ok(flushed)
}

pub fn outside_the_data_root(layout: &Layout, roots: &Roots) -> Vec<(String, PathBuf)> {
    roots
        .each()
        .map(|(store, root)| (store.config_key(), root.to_path_buf()))
        .chain(std::iter::once((Roots::AUTOMATION_RESULTS_KEY.to_string(), roots.results_root().to_path_buf())))
        .filter(|(_, root)| !root.starts_with(layout.root()) && std::fs::symlink_metadata(root).is_ok())
        .collect()
}

pub fn left_out_of(key: &str, root: &Path, what: &str) -> String {
    format!(
        "`{key}` keeps its store at {}, outside the data root, so it is not in this {what}. Copy that folder yourself, or set `{key}` to a folder inside the data root.",
        root.display()
    )
}

impl std::fmt::Display for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roots {
    prompts: PathBuf,
    notes: PathBuf,
    automations: PathBuf,
    schedule: PathBuf,
    automation_results: PathBuf,
    home: PathBuf,
}

fn under_the_home_root(layout: &Layout, raw: &str) -> PathBuf {
    let path = crate::config::load::expand_home(raw);
    match path.is_absolute() {
        true => path,
        false => layout.root().join(path),
    }
}

impl Roots {
    pub fn under_home(layout: &Layout) -> Roots {
        Roots {
            prompts: Store::Prompts.default_root(layout),
            notes: Store::Notes.default_root(layout),
            automations: Store::Automations.default_root(layout),
            schedule: Store::Schedule.default_root(layout),
            automation_results: Store::Automations
                .default_root(layout)
                .join(AUTOMATION_RESULTS_DIR),
            home: layout.root().to_path_buf(),
        }
    }

    pub const AUTOMATION_RESULTS_KEY: &'static str = "stores.automation_results";

    pub fn resolve(layout: &Layout, config: &crate::config::Config) -> Roots {
        let mut roots = Roots::under_home(layout);
        for store in ALL {
            let Some(raw) = config
                .get(&store.config_key())
                .and_then(|entry| entry.node.as_str())
            else {
                continue;
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            roots.set(*store, under_the_home_root(layout, trimmed));
        }
        let configured = config
            .get(Roots::AUTOMATION_RESULTS_KEY)
            .and_then(|entry| entry.node.as_str())
            .map(str::trim)
            .filter(|held| !held.is_empty())
            .map(|held| under_the_home_root(layout, held));
        roots.automation_results = match configured {
            Some(held) => held,
            None => roots.automations.join(AUTOMATION_RESULTS_DIR),
        };
        roots
    }

    pub fn zone_in_effect(&self) -> crate::daemon::settings::OperatorZone {
        crate::daemon::settings::operator_zone_of_home(&self.home)
    }

    pub fn results_root(&self) -> &Path {
        &self.automation_results
    }

    pub fn set(&mut self, store: Store, path: PathBuf) {
        match store {
            Store::Prompts => self.prompts = path,
            Store::Notes => self.notes = path,
            Store::Automations => {
                let derived = self.automations.join(AUTOMATION_RESULTS_DIR);
                if self.automation_results == derived {
                    self.automation_results = path.join(AUTOMATION_RESULTS_DIR);
                }
                self.automations = path;
            }
            Store::Schedule => self.schedule = path,
        }
    }

    pub fn get(&self, store: Store) -> &Path {
        match store {
            Store::Prompts => &self.prompts,
            Store::Notes => &self.notes,
            Store::Automations => &self.automations,
            Store::Schedule => &self.schedule,
        }
    }

    pub fn each(&self) -> impl Iterator<Item = (Store, &Path)> {
        ALL.iter().map(move |store| (*store, self.get(*store)))
    }

    pub fn ensure(&self) -> std::io::Result<Vec<PathBuf>> {
        let mut created = Vec::new();
        for (_, dir) in self.each() {
            if !dir.exists() {
                created.push(dir.to_path_buf());
            }
            std::fs::create_dir_all(dir).map_err(|err| super::obstacle::with_its_repair(dir, err))?;
            super::tree::tighten_dir(dir).map_err(|err| super::obstacle::with_its_repair(dir, err))?;
        }
        std::fs::create_dir_all(&self.automation_results).map_err(|err| super::obstacle::with_its_repair(&self.automation_results, err))?;
        super::tree::tighten_dir(&self.automation_results).map_err(|err| super::obstacle::with_its_repair(&self.automation_results, err))?;
        Ok(created)
    }
}

pub const PROMPTS_FILE: &str = "library.db";
pub const AUTOMATIONS_FILE: &str = "automations.db";
pub const SCHEDULE_FILE: &str = "schedule.db";
pub const AUTOMATION_RESULTS_DIR: &str = "results";

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_where_a_store_folder_belongs_is_named_with_what_to_do() {
        let root = crate::storage::scratch::root().join(format!("stores-in-the-way-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let roots = super::Roots::under_home(&super::Layout::at(&root));
        std::fs::write(roots.get(super::Store::Notes), "x").unwrap();
        let refused = roots.ensure().map_err(|err| err.to_string());
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("notes") && why.contains("move it aside")),
            "a store folder blocked by a file says only the operating system's words: {refused:?}"
        );
    }

    #[test]
    fn a_relative_store_path_is_under_the_home_root_wherever_the_process_started() {
        let layout = Layout::at("/srv/home-root");
        let config = crate::config::from_str_for_test("[stores]\nnotes = \"my-notes\"\nprompts = \"/elsewhere/prompts\"\n");
        let roots = Roots::resolve(&layout, &config);
        assert_eq!(roots.get(Store::Notes), Path::new("/srv/home-root/my-notes"));
        assert_eq!(roots.get(Store::Prompts), Path::new("/elsewhere/prompts"), "the control: a full path is kept");
    }

    use super::*;

    #[test]
    fn a_database_held_still_is_not_changed_by_a_checkpoint_while_it_is_copied() {
        let dir = crate::storage::scratch::root().join(format!("hold-still-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let writer = rusqlite::Connection::open(dir.join("live.db")).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE t(n INTEGER);").unwrap();
        checkpoint(&dir.join("live.db")).unwrap();
        let before = std::fs::read(dir.join("live.db")).unwrap();
        let held = hold_still(&layout, &[PathBuf::from("live.db")]).unwrap();
        for n in 0..500 {
            writer.execute("INSERT INTO t VALUES (?1)", [n]).unwrap();
        }
        let _ = writer.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| row.get::<_, i64>(0));
        let during = std::fs::read(dir.join("live.db")).unwrap();
        drop(held);
        let _ = writer.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get::<_, i64>(0));
        let after = std::fs::read(dir.join("live.db")).unwrap();
        drop(writer);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(during, before, "a checkpoint wrote into the main file while it was held still for a copy");
        assert_ne!(after, before, "the control failed: the checkpoint never reached the main file at all");
    }

    #[test]
    fn a_database_whose_journal_cannot_be_emptied_is_refused_rather_than_copied() {
        let dir = crate::storage::scratch::root().join(format!("hold-still-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let writer = rusqlite::Connection::open(dir.join("busy.db")).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE t(n INTEGER); INSERT INTO t VALUES (1);").unwrap();
        let pinning = rusqlite::Connection::open(dir.join("busy.db")).unwrap();
        pinning.execute_batch("BEGIN").unwrap();
        let _: i64 = pinning.query_row("SELECT count(*) FROM t", [], |row| row.get(0)).unwrap();
        writer.execute("INSERT INTO t VALUES (2)", []).unwrap();
        let held = hold_still(&layout, &[PathBuf::from("busy.db")]);
        drop(pinning);
        drop(writer);
        std::fs::remove_dir_all(&dir).unwrap();
        let refused = held.err().unwrap_or_default();
        assert!(refused.contains("kept changing") && refused.contains("nothing was copied"), "a database whose journal never emptied was held for a copy anyway: {refused:?}");
    }

    #[test]
    fn every_store_has_a_distinct_key_and_round_trips() {
        let mut seen = std::collections::BTreeSet::new();
        for store in ALL {
            assert!(
                seen.insert(store.key()),
                "{} is a duplicate key",
                store.key()
            );
            assert_eq!(Store::parse(store.key()), Some(*store));
        }
        assert_eq!(seen.len(), 4);
    }

    #[test]
    fn defaults_sit_beside_the_directories_that_already_exist() {
        let layout = Layout::at("/tmp/resolute-home");
        let roots = Roots::under_home(&layout);
        assert_eq!(
            roots.get(Store::Prompts),
            Path::new("/tmp/resolute-home/prompts")
        );
        assert_eq!(
            roots.get(Store::Notes),
            Path::new("/tmp/resolute-home/notes")
        );
        assert_eq!(
            roots.get(Store::Automations),
            Path::new("/tmp/resolute-home/automations")
        );
        assert_eq!(
            roots.get(Store::Schedule),
            Path::new("/tmp/resolute-home/schedule")
        );
    }

    #[test]
    fn a_configured_directory_replaces_the_default() {
        let config = crate::config::from_str_for_test(
            "[stores]\nnotes = \"/opt/notes-elsewhere\"\nprompts = \"\"\n",
        );
        let layout = Layout::at("/tmp/resolute-home");
        let roots = Roots::resolve(&layout, &config);
        assert_eq!(roots.get(Store::Notes), Path::new("/opt/notes-elsewhere"));
        assert_eq!(
            roots.get(Store::Prompts),
            Path::new("/tmp/resolute-home/prompts"),
            "an empty override leaves the default standing"
        );
    }

    #[test]
    fn every_store_declares_a_manifest_glob() {
        for store in ALL {
            let glob = store.manifest_glob();
            assert!(glob.starts_with("~/.resolute/"), "{glob}");
            assert!(glob.ends_with("/**"), "{glob}");
        }
    }

    #[test]
    fn every_store_root_confines_a_path_that_tries_to_leave_it() {
        let layout = Layout::at("/tmp/resolute-home");
        let roots = Roots::under_home(&layout);
        for store in ALL {
            let root = roots.get(*store);
            assert!(
                super::super::confine::resolve(root, "../../etc/passwd").is_err(),
                "{store} accepted an escape"
            );
            assert!(
                super::super::confine::resolve(root, "ordinary.md").is_ok(),
                "{store}"
            );
        }
    }
}
