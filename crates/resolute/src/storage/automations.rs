use rusqlite::Connection;

use super::confine;
use super::cronreading;

pub const SCHEMA_VERSION: i64 = 3;
pub const NAME_CAP: usize = 48;
pub const DESCRIPTION_CAP: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Discord,
    Telegram,
    Slack,
    Dashboard,
}

pub static DELIVERIES: &[Delivery] = &[
    Delivery::Discord,
    Delivery::Telegram,
    Delivery::Slack,
    Delivery::Dashboard,
];

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Delivery::Discord => "discord",
            Delivery::Telegram => "telegram",
            Delivery::Slack => "slack",
            Delivery::Dashboard => "dashboard",
        }
    }

    pub fn parse(raw: &str) -> Option<Delivery> {
        DELIVERIES
            .iter()
            .copied()
            .find(|d| d.as_str() == raw.trim().to_ascii_lowercase())
    }

    pub fn accepted() -> String {
        DELIVERIES
            .iter()
            .map(|d| d.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn label(self) -> &'static str {
        match self {
            Delivery::Discord => "Discord",
            Delivery::Telegram => "Telegram",
            Delivery::Slack => "Slack",
            Delivery::Dashboard => "Dashboard",
        }
    }

    pub fn where_it_goes(self) -> &'static str {
        match self {
            Delivery::Discord => "Posted to the Discord channel named below when the run finishes.",
            Delivery::Telegram => "Sent to the Telegram chat named below when the run finishes.",
            Delivery::Slack => "Posted to the Slack channel named below when the run finishes.",
            Delivery::Dashboard => {
                "Opens as a new session in the rail, so the result is \
                                    waiting in the session list when you come back."
            }
        }
    }

    pub fn opens_a_session(self) -> bool {
        self == Delivery::Dashboard
    }

    pub fn needs_a_destination(self) -> bool {
        !self.opens_a_session()
    }

    pub fn platform(self) -> Option<crate::agents::connector::Platform> {
        use crate::agents::connector::Platform;
        match self {
            Delivery::Discord => Some(Platform::Discord),
            Delivery::Telegram => Some(Platform::Telegram),
            Delivery::Slack => Some(Platform::Slack),
            Delivery::Dashboard => None,
        }
    }
}

impl std::fmt::Display for Delivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Started,
    Delivered,
    Parked,
    Failed,
}

impl RunState {
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Started => "started",
            RunState::Delivered => "delivered",
            RunState::Parked => "parked",
            RunState::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Option<RunState> {
        match raw {
            "started" => Some(RunState::Started),
            "delivered" => Some(RunState::Delivered),
            "parked" => Some(RunState::Parked),
            "failed" => Some(RunState::Failed),
            _ => None,
        }
    }
}

#[cfg(test)]
mod run_state_tests {
    use super::RunState;

    #[test]
    fn the_four_outcomes_are_four_distinct_words_that_round_trip() {
        let all = [
            (RunState::Started, "started"),
            (RunState::Delivered, "delivered"),
            (RunState::Parked, "parked"),
            (RunState::Failed, "failed"),
        ];
        let mut said: Vec<&str> = all.iter().map(|(_, word)| *word).collect();
        said.sort_unstable();
        let total = said.len();
        said.dedup();
        assert_eq!(said.len(), total, "two outcomes share a word: {said:?}");
        for (state, word) in all {
            assert_eq!(state.as_str(), word, "{state:?} does not say `{word}`");
            assert_eq!(
                RunState::parse(word),
                Some(state),
                "`{word}` does not read back as the outcome that wrote it"
            );
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Automation {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub enabled: bool,
    pub cron: String,
    pub instructions: String,
    pub delivery: String,
    pub destination: String,
    pub mode: String,
    pub created_at: i64,
    pub updated_at: i64,
}

pub const NOT_FOUND_LEAD: &str = "No automation with id";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub enabled: bool,
    pub cron: String,
    pub instructions: String,
    pub delivery: String,
    pub destination: String,
    pub mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: i64,
    pub automation_id: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub state: String,
    pub detail: String,
    pub result_path: String,
    pub was_test: bool,
}

#[derive(Debug)]
pub enum Error {
    Sqlite(String),
    Io(String),
    NotFound { id: i64 },
    Invalid(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sqlite(err) => write!(f, "automations: {err}"),
            Error::Io(err) => write!(f, "automations: {err}"),
            Error::NotFound { id } => write!(f, "{NOT_FOUND_LEAD} {id}."),
            Error::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Error {
        Error::Sqlite(err.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Error {
        Error::Io(err.to_string())
    }
}

struct HeldResult {
    directory: std::fs::File,
    path: std::path::PathBuf,
}

fn held_results_directory(directory: &std::fs::File) -> std::path::PathBuf {
    use std::os::fd::AsRawFd;
    std::path::PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()))
}

fn open_results_directory(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)
}

fn run_generation() -> &'static str {
    static GENERATION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    GENERATION.get_or_init(crate::session::live::new_id)
}

pub struct Automations {
    conn: Connection,
    root: std::path::PathBuf,
    results: std::path::PathBuf,
    results_directory: Result<std::fs::File, std::io::Error>,
}

impl Automations {
    pub fn at(
        root: impl Into<std::path::PathBuf>,
        policy: super::perms::Policy,
    ) -> Result<Automations, Error> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        super::tree::tighten_dir(&root)?;
        let results = root.join(super::stores::AUTOMATION_RESULTS_DIR);
        std::fs::create_dir_all(&results)?;
        super::tree::tighten_dir(&results)?;

        let path = root.join(super::stores::AUTOMATIONS_FILE);
        super::perms::prepare_database(&path, policy)?;
        let _initialization = super::stores::initialization_lock(&path)?;
        let conn = Connection::open(&path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        let found: Option<i64> = super::stores::recorded_schema_version(&conn)?;
        if let Some(writer) = found
            && writer >= 2 {
            let version = super::stores::schema_min_reader(&conn, writer)?;
            if version > SCHEMA_VERSION {
                return Err(Error::Invalid(format!(
                    "Automation store schema v{version} is newer than this binary \
                     supports (v{SCHEMA_VERSION}). Ask the operator to update Resolute."
                )));
            }
        }
        if found.is_some_and(|version| version < 2) {
            return Err(Error::Invalid(format!("Automation store at {} requires schema v{SCHEMA_VERSION}. Back it up and move it aside before creating a new store. No conversion was performed.", path.display())));
        }
        if found.is_some() {
            conn.prepare("SELECT destination, mode FROM automations LIMIT 0").map_err(|err| Error::Invalid(format!("Automation store at {} has an unsupported schema: {err}. Back up the file and move it aside to create a new store.", path.display())))?;
        }
        if found.is_some_and(|version| version >= SCHEMA_VERSION) {
            conn.query_row("SELECT last FROM id_sequences WHERE name = 'automations'", [], |row| row.get::<_, i64>(0)).map_err(|error| Error::Invalid(format!("The automations identity sequence cannot be read: {error}. Ask the operator to restore this store from backup.")))?;
            conn.query_row("SELECT last FROM id_sequences WHERE name = 'runs'", [], |row| row.get::<_, i64>(0)).map_err(|error| Error::Invalid(format!("The runs identity sequence cannot be read: {error}. Ask the operator to restore this store from backup.")))?;
        }
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        conn.execute_batch("BEGIN IMMEDIATE")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS automations (
                 id           INTEGER PRIMARY KEY,
                 name         TEXT NOT NULL,
                 description  TEXT NOT NULL DEFAULT '',
                 icon         TEXT NOT NULL DEFAULT '',
                 color        TEXT NOT NULL DEFAULT '',
                 enabled      INTEGER NOT NULL DEFAULT 1,
                 cron         TEXT NOT NULL,
                 instructions TEXT NOT NULL DEFAULT '',
                 delivery     TEXT NOT NULL,
                 destination  TEXT NOT NULL DEFAULT '',
                 mode         TEXT NOT NULL DEFAULT '',
                 created_at   INTEGER NOT NULL,
                 updated_at   INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS runs (
                 id            INTEGER PRIMARY KEY,
                 automation_id INTEGER NOT NULL,
                 started_at    INTEGER NOT NULL,
                 finished_at   INTEGER,
                 state         TEXT NOT NULL,
                 detail        TEXT NOT NULL DEFAULT '',
                 result_path   TEXT NOT NULL DEFAULT '',
                 was_test      INTEGER NOT NULL DEFAULT 0,
                 generation    TEXT NOT NULL DEFAULT ''
             );
             CREATE INDEX IF NOT EXISTS runs_by_automation ON runs (automation_id, started_at);
             CREATE TABLE IF NOT EXISTS swept (
                 one INTEGER PRIMARY KEY CHECK (one = 1),
                 at  INTEGER NOT NULL
             );",
        )?;
        let has_generation = conn.prepare("PRAGMA table_info(runs)")?.query_map([], |row| row.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?.iter().any(|name| name == "generation");
        if !has_generation {
            conn.execute_batch("ALTER TABLE runs ADD COLUMN generation TEXT NOT NULL DEFAULT '';")?;
        }
        conn.execute_batch("CREATE TABLE IF NOT EXISTS id_sequences (name TEXT PRIMARY KEY, last INTEGER NOT NULL CHECK(last >= 0));")?;
        if found.is_none_or(|version| version < SCHEMA_VERSION) {
            conn.execute("INSERT INTO id_sequences (name, last) VALUES ('automations', (SELECT COALESCE(MAX(id), 0) FROM automations)) ON CONFLICT(name) DO UPDATE SET last = MAX(last, excluded.last)", [])?;
            conn.execute("INSERT INTO id_sequences (name, last) VALUES ('runs', (SELECT COALESCE(MAX(id), 0) FROM runs)) ON CONFLICT(name) DO UPDATE SET last = MAX(last, excluded.last)", [])?;
        }
        conn.execute_batch("CREATE TRIGGER IF NOT EXISTS automations_keep_identity AFTER INSERT ON automations BEGIN UPDATE id_sequences SET last = MAX(last, NEW.id) WHERE name = 'automations'; END;")?;
        conn.execute_batch("CREATE TRIGGER IF NOT EXISTS runs_keep_identity AFTER INSERT ON runs BEGIN UPDATE id_sequences SET last = MAX(last, NEW.id) WHERE name = 'runs'; END;")?;
        super::stores::record_schema_compatibility(&conn, SCHEMA_VERSION, 3)?;
        conn.execute_batch("COMMIT")?;
        Ok(Automations {
            conn,
            results_directory: open_results_directory(&results),
            results: root.join(super::stores::AUTOMATION_RESULTS_DIR),
            root,
        })
    }

    pub(crate) fn delivery_connection(&self) -> Result<Self, Error> {
        let conn = Connection::open_with_flags(
            self.root.join(super::stores::AUTOMATIONS_FILE),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        Ok(Self {
            conn,
            root: self.root.clone(),
            results: self.results.clone(),
            results_directory: open_results_directory(&self.results),
        })
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub fn results_dir(&self) -> std::path::PathBuf {
        self.results.clone()
    }

    pub fn keeping_results_in(mut self, dir: impl Into<std::path::PathBuf>) -> Automations {
        self.results = dir.into();
        self.results_directory = std::fs::create_dir_all(&self.results).and_then(|()| open_results_directory(&self.results));
        self
    }

    fn held_result(&self, path: &std::path::Path, make: bool) -> std::io::Result<HeldResult> {
        let relative = path.strip_prefix(&self.results).map_err(|_| std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The automation result is outside its store."))?;
        let root = self.results_directory.as_ref().map_err(|err| std::io::Error::other(err.to_string()))?;
        let mut directory = root.try_clone()?;
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(name) = part else {
                return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The automation result must stay inside its store."));
            };
            let child = held_results_directory(&directory).join(name);
            if parts.peek().is_none() {
                return Ok(HeldResult { directory, path: child });
            }
            if make {
                match std::fs::create_dir(&child) {
                    Ok(()) => {},
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {},
                    Err(err) => return Err(err),
                }
            }
            directory = open_results_directory(&child)?;
            super::tree::tighten_dir(&held_results_directory(&directory))?;
        }
        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "The automation result needs a file name."))
    }

    pub fn result_path(
        &self,
        automation: &Automation,
        started_at: i64,
    ) -> Result<std::path::PathBuf, Error> {
        let stem = confine::sanitize_segment(&automation.name);
        let stem = if stem.is_empty() {
            format!("automation-{}", automation.id)
        } else {
            stem
        };
        let stamp = crate::events::clock::iso8601(started_at).replace(':', "-");
        let relative = format!("{stem}-{}/{stamp}.md", automation.id);
        let directory = self.results_directory.as_ref().map_err(|err| Error::Io(err.to_string()))?;
        confine::resolve(&held_results_directory(directory), &relative)
            .map_err(|r| Error::Invalid(r.message("automation name")))?;
        Ok(self.results.join(relative))
    }

    pub fn list(&self) -> Result<Vec<Automation>, Error> {
        let mut stmt = self.conn.prepare(&format!("{SELECT} ORDER BY name"))?;
        let rows = stmt.query_map([], row_to_automation)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get(&self, id: i64) -> Result<Automation, Error> {
        self.conn
            .query_row(&format!("{SELECT} WHERE id = ?1"), [id], row_to_automation)
            .map_err(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Error::NotFound { id },
                other => Error::Sqlite(other.to_string()),
            })
    }

    fn in_one_automation_write<T>(&self, work: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match work() {
            Ok(done) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(done)
            }
            Err(why) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(why)
            }
        }
    }

    pub fn create(&self, draft: &Draft) -> Result<i64, Error> {
        self.in_one_automation_write(|| self.create_automation_checked(draft))
    }

    fn create_automation_checked(&self, draft: &Draft) -> Result<i64, Error> {
        let clean = self.check(draft, None)?;
        let now = now_secs();
        self.conn.execute(
            "INSERT INTO automations
             (id, name, description, icon, color, enabled, cron, instructions, delivery,
              destination, mode, created_at, updated_at)
             VALUES ((SELECT last + 1 FROM id_sequences WHERE name = 'automations'), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            rusqlite::params![
                clean.name,
                clean.description,
                clean.icon,
                clean.color,
                i64::from(clean.enabled),
                clean.cron,
                clean.instructions,
                clean.delivery,
                clean.destination,
                clean.mode,
                now,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update(&self, id: i64, draft: &Draft) -> Result<Automation, Error> {
        self.in_one_automation_write(|| self.update_automation_checked(id, draft))
    }

    fn update_automation_checked(&self, id: i64, draft: &Draft) -> Result<Automation, Error> {
        self.get(id)?;
        let clean = self.check(draft, Some(id))?;
        self.conn.execute(
            "UPDATE automations SET name = ?2, description = ?3, icon = ?4, color = ?5, \
             enabled = ?6, cron = ?7, instructions = ?8, delivery = ?9, \
             destination = ?10, mode = ?11, updated_at = ?12 WHERE id = ?1",
            rusqlite::params![
                id,
                clean.name,
                clean.description,
                clean.icon,
                clean.color,
                i64::from(clean.enabled),
                clean.cron,
                clean.instructions,
                clean.delivery,
                clean.destination,
                clean.mode,
                now_secs(),
            ],
        )?;
        self.get(id)
    }

    pub fn set_enabled(&self, id: i64, enabled: bool) -> Result<Automation, Error> {
        self.get(id)?;
        self.conn.execute(
            "UPDATE automations SET enabled = ?2, updated_at = ?3 WHERE id = ?1",
            rusqlite::params![id, i64::from(enabled), now_secs()],
        )?;
        self.get(id)
    }

    pub fn delete_automation(&self, id: i64) -> Result<usize, Error> {
        let guard = super::lock::exclusive(&self.root.join("result-writes"));
        if !guard.was_taken() { return Err(Error::Io("cannot lock automation results for removal; retry when the store is writable".into())); }
        self.get(id)?;
        let transaction = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let mut query = transaction.prepare("SELECT result_path, state FROM runs WHERE automation_id = ?1")?;
        let rows = query.query_map([id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
        drop(query);
        let root = self.results_dir();
        let mut paths = std::collections::BTreeSet::new();
        for (raw, _) in rows {
            if raw.is_empty() { continue; }
            let path = std::path::Path::new(&raw);
            let relative = path.strip_prefix(&root).map_err(|_| Error::Invalid(format!("Automation {id} records a result outside {} at {raw}. Move that result into the results directory and repair its run record before removing the automation.", root.display())))?;
            let directory = self.results_directory.as_ref().map_err(|err| Error::Io(err.to_string()))?;
            confine::resolve(&held_results_directory(directory), &relative.to_string_lossy()).map_err(|why| Error::Invalid(why.message("automation result")))?;
            let confined = root.join(relative);
            let shared: i64 = transaction.query_row("SELECT COUNT(*) FROM runs WHERE automation_id != ?1 AND result_path = ?2", rusqlite::params![id, raw], |row| row.get(0))?;
            if shared != 0 { return Err(Error::Invalid(format!("Automation {id} shares result {raw} with another automation. Separate those run records and their result files before removing it."))); }
            paths.insert(confined);
        }
        let mut held_paths = Vec::new();
        for path in paths {
            let held = match self.held_result(&path, false) {
                Ok(held) => held,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            };
            held_paths.push((path, held));
        }
        transaction.execute("DELETE FROM runs WHERE automation_id = ?1", [id])?;
        transaction.execute("DELETE FROM automations WHERE id = ?1", [id])?;
        transaction.commit()?;
        let mut removed = 0;
        for (path, held) in held_paths {
            match std::fs::remove_file(&held.path) {
                Ok(()) => removed += 1,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {},
                Err(err) => return Err(Error::Io(format!("Automation {id} and its run records were removed, but the result at {} could not be removed ({err}); {removed} result file(s) were removed. Correct access and remove the leftover results in this directory; removing the automation again is not needed.", path.display()))),
            }
        }
        Ok(removed)
    }

    pub fn swept_at(&self) -> Result<Option<i64>, Error> {
        let mut ask = self.conn.prepare("SELECT at FROM swept WHERE one = 1")?;
        let mut rows = ask.query([])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    pub fn record_swept(&self, epoch: i64) -> Result<(), Error> {
        self.conn.execute(
            "INSERT INTO swept (one, at) VALUES (1, ?1) \
             ON CONFLICT(one) DO UPDATE SET at = ?1",
            rusqlite::params![epoch],
        )?;
        Ok(())
    }

    pub fn due_at(&self, epoch: i64, zone: &jiff::tz::TimeZone) -> Result<Vec<Automation>, Error> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|a| a.enabled && crate::storage::cronreading::fires_at_in(&a.cron, epoch, zone))
            .collect())
    }

    pub fn open_run(
        &self,
        automation_id: i64,
        started_at: i64,
        was_test: bool,
    ) -> Result<i64, Error> {
        self.get(automation_id)?;
        self.conn.execute(
            "INSERT INTO runs (id, automation_id, started_at, state, was_test, generation) VALUES ((SELECT last + 1 FROM id_sequences WHERE name = 'runs'), ?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                automation_id,
                started_at,
                RunState::Started.as_str(),
                i64::from(was_test),
                run_generation()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn close_run(
        &self,
        run_id: i64,
        state: RunState,
        detail: &str,
        result_path: &str,
    ) -> Result<(), Error> {
        let closed = self.conn.execute(
            "UPDATE runs SET finished_at = ?2, state = ?3, detail = ?4, result_path = ?5 \
             WHERE id = ?1",
            rusqlite::params![run_id, now_secs(), state.as_str(), detail, result_path],
        )?;
        if closed == 0 {
            return Err(Error::NotFound { id: run_id });
        }
        Ok(())
    }

    pub fn write_audit_copy(
        &self,
        automation: &Automation,
        started_at: i64,
        body: &str,
    ) -> Result<std::path::PathBuf, Error> {
        let path = self.result_path(automation, started_at)?;
        let held = self.held_result(&path, true)?;
        super::tree::tighten_dir(&held_results_directory(&held.directory))?;
        for suffix in 0..1000 {
            let candidate = if suffix == 0 { path.clone() } else { path.with_file_name(format!("{}-{suffix}.md", path.file_stem().unwrap().to_string_lossy())) };
            let anchored = held.path.with_file_name(candidate.file_name().unwrap());
            match super::atomic::write_new(&anchored, body.as_bytes(), super::perms::Policy::configured_for_operator(), super::perms::Class::Data) {
                Ok(()) => return Ok(candidate),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {},
                Err(err) => return Err(err.into()),
            }
        }
        Err(Error::Io(format!("cannot allocate a distinct automation result under {}; retry the run after inspecting that directory", self.results_dir().display())))
    }

    pub fn write_run_audit_copy(&self, run_id: i64, automation: &Automation, started_at: i64, body: &str) -> Result<std::path::PathBuf, Error> {
        let guard = super::lock::exclusive(&self.root.join("result-writes"));
        if !guard.was_taken() { return Err(Error::Io("cannot lock automation results for writing; retry when the store is writable".into())); }
        self.get(automation.id)?;
        let path = self.write_audit_copy(automation, started_at, body)?;
        if let Err(err) = self.note_result_path(run_id, &path.to_string_lossy()) {
            let held = self.held_result(&path, false)?;
            std::fs::remove_file(&held.path)?;
            return Err(err);
        }
        Ok(path)
    }

    pub fn runs_still_open(&self) -> Result<Vec<Run>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, automation_id, started_at, finished_at, state, detail, \
             result_path, was_test FROM runs WHERE state = ?1 ORDER BY started_at",
        )?;
        let rows = stmt.query_map([RunState::Started.as_str()], row_to_run)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn runs_from_another_generation(&self) -> Result<Vec<Run>, Error> {
        let mut stmt = self.conn.prepare("SELECT id, automation_id, started_at, finished_at, state, detail, result_path, was_test FROM runs WHERE state = ?1 AND generation != ?2 ORDER BY id")?;
        let rows = stmt.query_map(rusqlite::params![RunState::Started.as_str(), run_generation()], row_to_run)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn note_result_path(&self, run_id: i64, path: &str) -> Result<(), Error> {
        let noted = self.conn.execute(
            "UPDATE runs SET result_path = ?2 WHERE id = ?1",
            rusqlite::params![run_id, path],
        )?;
        if noted == 0 {
            return Err(Error::NotFound { id: run_id });
        }
        Ok(())
    }

    pub fn note_session(&self, run_id: i64, session: &str) -> Result<(), Error> {
        let noted = self.conn.execute(
            "UPDATE runs SET detail = ?2 WHERE id = ?1",
            rusqlite::params![run_id, session],
        )?;
        if noted == 0 {
            return Err(Error::NotFound { id: run_id });
        }
        Ok(())
    }

    pub fn runs(&self, automation_id: Option<i64>, limit: usize) -> Result<Vec<Run>, Error> {
        let limit = limit.clamp(1, 500) as i64;
        let mut out = Vec::new();
        match automation_id {
            Some(id) => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, automation_id, started_at, finished_at, state, detail, \
                     result_path, was_test FROM runs WHERE automation_id = ?1 \
                     ORDER BY started_at DESC LIMIT ?2",
                )?;
                let rows = stmt.query_map(rusqlite::params![id, limit], row_to_run)?;
                for row in rows {
                    out.push(row?);
                }
            }
            None => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, automation_id, started_at, finished_at, state, detail, \
                     result_path, was_test FROM runs ORDER BY started_at DESC LIMIT ?1",
                )?;
                let rows = stmt.query_map([limit], row_to_run)?;
                for row in rows {
                    out.push(row?);
                }
            }
        }
        Ok(out)
    }

    fn check(&self, draft: &Draft, updating: Option<i64>) -> Result<Draft, Error> {
        let name = draft.name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("An automation needs a name.".to_string()));
        }
        if name.chars().count() > NAME_CAP {
            return Err(Error::Invalid(format!(
                "An automation name is at most {NAME_CAP} characters."
            )));
        }
        if name.contains('\n') {
            return Err(Error::Invalid(
                "An automation name must be a single line.".to_string(),
            ));
        }
        if confine::sanitize_segment(name).is_empty() {
            return Err(Error::Invalid(format!(
                "`{name}` leaves nothing usable as a directory name for its results."
            )));
        }
        if draft.description.chars().count() > DESCRIPTION_CAP {
            return Err(Error::Invalid(format!(
                "An automation description is at most {DESCRIPTION_CAP} characters."
            )));
        }
        let cron = draft.cron.split_whitespace().collect::<Vec<_>>().join(" ");
        if !crate::agents::schedule::valid_cron(&cron)
            || cronreading::Expanded::parse(&cron).is_none()
        {
            return Err(Error::Invalid(format!(
                "`{}` is not a five-field cron expression this build can fire.",
                draft.cron
            )));
        }
        let delivery = Delivery::parse(&draft.delivery).ok_or_else(|| {
            Error::Invalid(format!(
                "`{}` is not a delivery channel. They are {}.",
                draft.delivery,
                Delivery::accepted()
            ))
        })?;
        let destination = draft.destination.trim();
        if delivery.needs_a_destination() && destination.is_empty() {
            return Err(Error::Invalid(format!(
                "A `{delivery}` delivery needs a destination to send the result \
                 to, which is the channel or chat it goes in. Give one, or use \
                 `dashboard`, which delivers by leaving the session in the rail."
            )));
        }
        if !delivery.needs_a_destination() && !destination.is_empty() {
            return Err(Error::Invalid(format!(
                "A `{delivery}` delivery is the session itself and goes nowhere \
                 else, so it takes no destination."
            )));
        }
        if destination.chars().count() > NAME_CAP {
            return Err(Error::Invalid(format!(
                "A destination is at most {NAME_CAP} characters."
            )));
        }
        if draft.instructions.trim().is_empty() {
            return Err(Error::Invalid(
                "An automation needs instructions to give the agent.".to_string(),
            ));
        }
        let color = super::prompts::normalize_color(&draft.color).ok_or_else(|| {
            Error::Invalid(format!(
                "`{}` is not a color. Give three or six hexadecimal digits, \
                 with or without a leading `#`, or leave it empty.",
                draft.color
            ))
        })?;

        let clash = self
            .list()?
            .into_iter()
            .find(|a| a.name == name && Some(a.id) != updating);
        if clash.is_some() {
            return Err(Error::Invalid(format!(
                "An automation called `{name}` already exists."
            )));
        }

        Ok(Draft {
            name: name.to_string(),
            description: draft.description.trim().to_string(),
            icon: draft.icon.trim().to_string(),
            color,
            enabled: draft.enabled,
            cron,
            instructions: draft.instructions.clone(),
            delivery: delivery.as_str().to_string(),
            destination: destination.to_string(),
            mode: draft.mode.trim().to_string(),
        })
    }
}

const SELECT: &str = "SELECT id, name, description, icon, color, enabled, cron, \
                      instructions, delivery, destination, mode, created_at, \
                      updated_at FROM automations";

fn row_to_automation(row: &rusqlite::Row<'_>) -> rusqlite::Result<Automation> {
    Ok(Automation {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        icon: row.get(3)?,
        color: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        cron: row.get(6)?,
        instructions: row.get(7)?,
        delivery: row.get(8)?,
        destination: row.get(9)?,
        mode: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn row_to_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        id: row.get(0)?,
        automation_id: row.get(1)?,
        started_at: row.get(2)?,
        finished_at: row.get(3)?,
        state: row.get(4)?,
        detail: row.get(5)?,
        result_path: row.get(6)?,
        was_test: row.get::<_, i64>(7)? != 0,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invalid_oldest_reader_refuses_without_changing_rows() {
        for oldest in [0, SCHEMA_VERSION + 1] {
            let (store, dir) = store("invalid-reader-floor");
            store.create(&draft("Retained", "0 6 * * *")).unwrap();
            store.conn.execute("UPDATE schema_version SET min_reader = ?1", [oldest]).unwrap();
            let before: i64 = store.conn.query_row("SELECT COUNT(*) FROM automations", [], |row| row.get(0)).unwrap();
            drop(store);
            let result = Automations::at(&dir, super::super::perms::Policy::default());
            let refused = result.err().map(|why| why.to_string());
            let conn = Connection::open(dir.join(super::super::stores::AUTOMATIONS_FILE)).unwrap();
            let after: i64 = conn.query_row("SELECT COUNT(*) FROM automations", [], |row| row.get(0)).unwrap();
            drop(conn);
            std::fs::remove_dir_all(dir).unwrap();
            assert!(refused.is_some_and(|why| why.contains("oldest schema reader is invalid")), "an invalid reader floor opened");
            assert_eq!(after, before);
        }
    }

    #[test]
    fn the_recorded_reader_floor_preserves_monotonic_identities() {
        let (store, dir) = store("recorded-floor");
        assert_eq!(store.conn.query_row("SELECT min_reader FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), 3, "the oldest reader can still reuse deleted identities");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_newer_writer_with_a_known_reader_floor_opens_without_downgrading() {
        let (store, dir) = store("reader-floor");
        let id = store.create(&draft("Retained", "0 6 * * *")).unwrap();
        if store.conn.prepare("SELECT min_reader FROM schema_version").is_err() { store.conn.execute_batch("ALTER TABLE schema_version ADD COLUMN min_reader INTEGER").unwrap(); }
        store.conn.execute("UPDATE schema_version SET version = ?1, min_reader = ?2", rusqlite::params![SCHEMA_VERSION + 1, SCHEMA_VERSION]).unwrap();
        drop(store);
        let reopened = Automations::at(&dir, super::super::perms::Policy::default()).expect("a compatible additive schema was refused");
        assert!(reopened.get(id).is_ok());
        assert_eq!(reopened.conn.query_row("SELECT version FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION + 1, "opening downgraded the newer writer's version");
        assert_eq!(reopened.conn.query_row("SELECT min_reader FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unknown_reader_floor_is_refused_with_the_existing_sentence() {
        let (store, dir) = store("reader-floor");
        if store.conn.prepare("SELECT min_reader FROM schema_version").is_err() { store.conn.execute_batch("ALTER TABLE schema_version ADD COLUMN min_reader INTEGER").unwrap(); }
        store.conn.execute("UPDATE schema_version SET version = ?1, min_reader = ?1", [SCHEMA_VERSION + 1]).unwrap();
        drop(store);
        let why = Automations::at(&dir, super::super::perms::Policy::default()).err().expect("an incompatible schema was accepted").to_string();
        assert!(why.contains("newer than this binary") && why.contains("update Resolute"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }


    #[test]
    fn an_older_store_adds_run_generations_without_losing_open_runs() {
        let (old, root) = store("run-generation-upgrade");
        let automation = old.create(&draft("Scheduled", "0 6 * * *")).unwrap();
        let previous = old.open_run(automation, 20, false).unwrap();
        old.conn.execute_batch("ALTER TABLE runs DROP COLUMN generation; UPDATE schema_version SET version = 3;").unwrap();
        drop(old);
        let upgraded = Automations::at(&root, super::super::perms::Policy::default()).unwrap();
        let current = upgraded.open_run(automation, 0, false).unwrap();
        let orphaned = upgraded.runs_from_another_generation().unwrap();
        assert_eq!(orphaned.iter().map(|run| run.id).collect::<Vec<_>>(), vec![previous]);
        assert!(upgraded.runs_still_open().unwrap().iter().any(|run| run.id == current));
        assert_eq!(upgraded.conn.query_row("SELECT version FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), 3, "an additive generation column made rollback unreadable");
        let generation: String = upgraded.conn.query_row("SELECT generation FROM runs WHERE id = ?1", [current], |row| row.get(0)).unwrap();
        assert!(!generation.is_empty());
        drop(upgraded);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_automation_and_its_first_schedule_are_one_failed_write() {
        let (store, root) = store("create-failure");
        store.conn.execute_batch("CREATE TRIGGER refuse_create BEFORE INSERT ON automations BEGIN SELECT RAISE(ABORT, 'planted create fault'); END;").unwrap();
        assert!(store.create(&draft("Digest", "0 6 * * *")).is_err());
        assert_eq!(store.conn.query_row("SELECT count(*) FROM automations", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
        store.conn.execute_batch("DROP TRIGGER refuse_create").unwrap();
        let id = store.create(&draft("Digest", "0 6 * * *")).unwrap();
        assert_eq!(store.get(id).unwrap().cron, "0 6 * * *");
        std::fs::remove_dir_all(root).unwrap();
    }


    #[test]
    fn a_checked_automation_result_stays_in_the_open_store() {
        let (store, root) = store("held-results");
        let id = store.create(&draft("Digest", "0 6 * * *")).unwrap();
        let automation = store.get(id).unwrap();
        let checked = store.result_path(&automation, 1_800_000_000).unwrap();
        let relative = checked.strip_prefix(store.results_dir()).unwrap().to_path_buf();
        let results = store.results_dir();
        let held = root.join("held-results");
        let outside = root.join("outside-results");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::rename(&results, &held).unwrap();
        std::os::unix::fs::symlink(&outside, &results).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        let written = store.write_run_audit_copy(run, &automation, 1_800_000_000, "chosen").unwrap();
        assert_eq!(written, checked);
        assert!(!outside.join(&relative).exists());
        assert_eq!(std::fs::read_to_string(held.join(&relative)).unwrap(), "chosen");
        store.close_run(run, RunState::Delivered, "", &written.to_string_lossy()).unwrap();
        store.delete_automation(id).unwrap();
        assert!(!held.join(relative).exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_commit_failure_keeps_automation_results_and_the_rows_that_name_them() {
        let (store, root) = store("refused-delete-commit");
        let id = store.create(&draft("Digest", "0 6 * * *")).unwrap();
        let automation = store.get(id).unwrap();
        let mut paths = Vec::new();
        for started in [100, 101, 102] {
            let run = store.open_run(id, started, false).unwrap();
            let path = store.write_run_audit_copy(run, &automation, started, "kept result").unwrap();
            store.close_run(run, RunState::Delivered, "", &path.to_string_lossy()).unwrap();
            paths.push(path);
        }
        store.conn.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE held_delete (id INTEGER NOT NULL REFERENCES automations(id) DEFERRABLE INITIALLY DEFERRED);").unwrap();
        store.conn.execute("INSERT INTO held_delete VALUES (?1)", [id]).unwrap();
        let deleted = store.delete_automation(id);
        let definition_kept = store.get(id).is_ok();
        let runs = store.runs(Some(id), 10).unwrap();
        let bodies: Vec<_> = paths.iter().map(std::fs::read).collect();
        store.conn.execute_batch("DROP TABLE held_delete").unwrap();
        let retry = store.delete_automation(id);
        let cleared = store.get(id).is_err() && store.runs(Some(id), 10).unwrap().is_empty();
        let files_gone = paths.iter().all(|path| !path.exists());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(deleted.is_err(), "the control failed: the deferred constraint did not refuse commit");
        assert!(definition_kept && runs.len() == 3, "the failed commit did not restore its rows");
        for body in bodies {
            assert!(body.is_ok(), "a result was unlinked before the refused commit: {body:?}");
            assert_eq!(body.unwrap(), b"kept result");
        }
        assert_eq!(retry.unwrap(), 3, "a successful retry did not remove exactly its three results");
        assert!(cleared && files_gone, "the successful delete left its records or results");
    }

    pub(super) fn store(tag: &str) -> (Automations, std::path::PathBuf) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-autos-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Automations::at(&dir, super::super::perms::Policy::default()).unwrap();
        (store, dir)
    }

    pub(super) fn draft(name: &str, cron: &str) -> Draft {
        Draft {
            name: name.to_string(),
            cron: cron.to_string(),
            instructions: "Summarize yesterday's commits.".to_string(),
            delivery: "dashboard".to_string(),
            enabled: true,
            ..Draft::default()
        }
    }

    #[test]
    fn an_automation_round_trips() {
        let (store, dir) = store("roundtrip");
        let id = store.create(&draft("Nightly digest", "0 6 * * *")).unwrap();
        let got = store.get(id).unwrap();
        assert_eq!(got.name, "Nightly digest");
        assert_eq!(got.cron, "0 6 * * *");
        assert_eq!(got.delivery, "dashboard");
        assert!(got.enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_expression_the_daemon_cannot_fire_is_refused_at_the_store() {
        let (store, dir) = store("badcron");
        for bad in ["", "0 6 * *", "0 99 * * *", "every morning", "0 6 * * 9"] {
            assert!(
                store.create(&draft("x", bad)).is_err(),
                "`{bad}` was accepted"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_stored_expression_is_one_the_daemon_matcher_accepts() {
        let (store, dir) = store("agreement");
        for good in ["0 6 * * *", "*/15 * * * *", "30 15 * * 4", "0 8 1 * *"] {
            let id = store.create(&draft(good, good)).unwrap();
            let stored = store.get(id).unwrap();
            assert!(
                crate::agents::schedule::valid_cron(&stored.cron),
                "the store kept `{}` the daemon would not fire",
                stored.cron
            );
            assert!(!cronreading::next_fires_in(&stored.cron, 1_800_000_000, 1, &jiff::tz::TimeZone::UTC).is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_delivery_channels_this_build_can_send_over_are_accepted() {
        let (store, dir) = store("delivery");
        for channel in DELIVERIES {
            let mut d = draft(channel.as_str(), "0 6 * * *");
            d.delivery = channel.as_str().to_string();
            if channel.needs_a_destination() {
                d.destination = "C123".to_string();
            }
            assert!(store.create(&d).is_ok(), "{channel} was refused");
        }
        let mut bad = draft("webhook", "0 6 * * *");
        bad.delivery = "webhook".to_string();
        let err = store
            .create(&bad)
            .expect_err("an unknown channel was taken");
        assert!(err.to_string().contains("dashboard"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_disabled_automation_is_never_due() {
        let (store, dir) = store("disabled");
        let id = store.create(&draft("Nightly", "* * * * *")).unwrap();
        assert_eq!(store.due_at(1_800_000_000, &jiff::tz::TimeZone::UTC).unwrap().len(), 1);
        store.set_enabled(id, false).unwrap();
        assert!(store.due_at(1_800_000_000, &jiff::tz::TimeZone::UTC).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_automations_whose_expression_fires_are_due() {
        let (store, dir) = store("due");
        store.create(&draft("Six", "0 6 * * *")).unwrap();
        store.create(&draft("Seven", "0 7 * * *")).unwrap();
        let at_six = crate::events::clock::epoch_from_iso8601("2026-08-29T06:00:00Z").unwrap();
        let due = store.due_at(at_six, &jiff::tz::TimeZone::UTC).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].name, "Six");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_run_writes_an_audit_copy_whatever_the_channel() {
        let (store, dir) = store("audit");
        for channel in DELIVERIES {
            let mut d = draft(channel.as_str(), "0 6 * * *");
            d.delivery = channel.as_str().to_string();
            if channel.needs_a_destination() {
                d.destination = "C123".to_string();
            }
            let id = store.create(&d).unwrap();
            let automation = store.get(id).unwrap();
            let started = 1_800_000_000;
            let run = store.open_run(id, started, false).unwrap();
            let path = store
                .write_audit_copy(&automation, started, "# Result\n\nthe body\n")
                .unwrap();
            store
                .close_run(
                    run,
                    RunState::Delivered,
                    "sent",
                    &path.display().to_string(),
                )
                .unwrap();
            assert!(path.exists(), "{channel} left no audit copy");
            assert!(path.starts_with(store.results_dir()));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hostile_automation_name_cannot_place_a_result_outside_the_results_directory() {
        let (store, dir) = store("hostile");
        let mut automation = Automation {
            id: 1,
            name: "../../../etc/cron.d/evil".to_string(),
            ..Automation::default()
        };
        let path = store.result_path(&automation, 1_800_000_000).unwrap();
        assert!(path.starts_with(store.results_dir()), "{}", path.display());

        automation.name = "...".to_string();
        let fallback = store.result_path(&automation, 1_800_000_000).unwrap();
        assert!(fallback.starts_with(store.results_dir()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_that_sanitizes_to_nothing_is_refused_at_creation() {
        let (store, dir) = store("empty-name");
        for bad in ["...", "   ", "/", "//"] {
            assert!(store.create(&draft(bad, "0 6 * * *")).is_err(), "`{bad}`");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_duplicate_name_is_refused_and_a_rename_onto_itself_is_not() {
        let (store, dir) = store("dupe");
        let id = store.create(&draft("Nightly", "0 6 * * *")).unwrap();
        assert!(store.create(&draft("Nightly", "0 7 * * *")).is_err());
        assert!(store.update(id, &draft("Nightly", "0 8 * * *")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_an_automation_takes_its_runs_with_it() {
        let (store, dir) = store("cascade");
        let id = store.create(&draft("Nightly", "0 6 * * *")).unwrap();
        store.open_run(id, 1_800_000_000, false).unwrap();
        assert_eq!(store.runs(Some(id), 10).unwrap().len(), 1);
        store.delete_automation(id).unwrap();
        assert!(store.runs(Some(id), 10).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_test_run_is_recorded_as_one_and_still_writes_its_copy() {
        let (store, dir) = store("test-run");
        let id = store.create(&draft("Nightly", "0 6 * * *")).unwrap();
        let automation = store.get(id).unwrap();
        let run = store.open_run(id, 1_800_000_000, true).unwrap();
        let path = store
            .write_audit_copy(&automation, 1_800_000_000, "body")
            .unwrap();
        store
            .close_run(run, RunState::Delivered, "", &path.display().to_string())
            .unwrap();
        let recorded = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert!(recorded.was_test);
        assert_eq!(recorded.state, RunState::Delivered.as_str());
        assert!(std::path::Path::new(&recorded.result_path).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_holds_no_calendar_vocabulary() {
        let source = include_str!("automations.rs");
        let shipping = crate::reachability::strip_test_blocks(source);
        for word in ["calendar", "meeting", "appointment", "all_day"] {
            assert!(
                !shipping.contains(word),
                "the automation store speaks the calendar's vocabulary: {word}"
            );
        }
    }

    #[test]
    fn every_run_state_survives_the_crossing_into_the_store() {
        for state in [RunState::Started, RunState::Delivered, RunState::Failed] {
            assert_eq!(RunState::parse(state.as_str()), Some(state));
        }
        for delivery in DELIVERIES {
            assert_eq!(Delivery::parse(delivery.as_str()), Some(*delivery));
        }
        assert!(Delivery::Dashboard.opens_a_session());
        assert!(!Delivery::Dashboard.needs_a_destination());
        let sent: Vec<&Delivery> = DELIVERIES.iter().filter(|d| **d != Delivery::Dashboard).collect();
        assert!(
            !sent.is_empty(),
            "the deliveries hold nothing but the dashboard, so no channel that sends somewhere was checked"
        );
        for delivery in sent {
            assert!(
                !delivery.opens_a_session() && delivery.needs_a_destination(),
                "`{delivery}` is delivered somewhere and so it needs somewhere to \
                 be delivered to"
            );
            assert!(
                delivery.platform().is_some(),
                "`{delivery}` names no platform this build can send over"
            );
        }
    }

    #[test]
    fn a_delivery_that_is_sent_somewhere_is_refused_without_somewhere_to_send_it() {
        let (store, dir) = store("destination");
        let sent_somewhere: Vec<_> = DELIVERIES.iter().filter(|d| d.needs_a_destination()).collect();
        assert_eq!(
            sent_somewhere.len(),
            DELIVERIES.len() - 1,
            "a delivery other than the dashboard needs no destination, so it was not checked here"
        );
        for channel in sent_somewhere {
            let mut d = draft(channel.as_str(), "0 6 * * *");
            d.delivery = channel.as_str().to_string();
            let err = match store.create(&d) {
                Err(err) => err.to_string(),
                Ok(_) => panic!("`{channel}` was created with nowhere to deliver to"),
            };
            assert!(
                err.contains("needs a destination") && err.contains("dashboard"),
                "the refusal does not say what to give or what takes none: {err}"
            );
        }

        let mut dashboard = draft("Rail", "0 6 * * *");
        dashboard.destination = "C123".to_string();
        let err = match store.create(&dashboard) {
            Err(err) => err.to_string(),
            Ok(_) => panic!("a dashboard delivery took a destination it never sends to"),
        };
        assert!(err.contains("takes no destination"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_survives_being_closed_and_reopened() {
        let (store, dir) = store("reopen");
        store.create(&draft("Kept", "0 6 * * *")).unwrap();
        drop(store);
        let again = Automations::at(&dir, super::super::perms::Policy::default()).unwrap();
        assert_eq!(again.list().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_schema_is_refused_rather_than_written_to() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-automations-newer-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(super::super::stores::AUTOMATIONS_FILE);
        {
            let conn = Connection::open(&file).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_version (version INTEGER NOT NULL);
                 INSERT INTO schema_version (version) VALUES (99);
                 CREATE TABLE automations (
                     id           INTEGER PRIMARY KEY,
                     name         TEXT NOT NULL,
                     cron         TEXT NOT NULL,
                     delivery     TEXT NOT NULL,
                     created_at   INTEGER NOT NULL,
                     updated_at   INTEGER NOT NULL
                 );",
            )
            .unwrap();
        }
        let before = std::fs::read(&file).unwrap();
        let err = match Automations::at(&dir, super::super::perms::Policy::default()) {
            Err(err) => err.to_string(),
            Ok(_) => panic!("a newer schema opened rather than being refused"),
        };
        assert!(err.contains("v99"), "{err}");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            before,
            "a store this binary refuses to read was written to on the way to \
             refusing it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod durable_values {
    use super::*;
    use crate::storage::perms::Policy;

    #[test]
    fn a_deleted_automation_id_is_not_given_out_after_reopening() {
        let (store, root) = tests::store("retained-automation-id");
        let first = store.create(&tests::draft("First", "0 6 * * *")).unwrap();
        store.conn.execute_batch("DROP TRIGGER IF EXISTS automations_keep_identity; DROP TRIGGER IF EXISTS runs_keep_identity; DROP TABLE IF EXISTS id_sequences; ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version=2;").unwrap();
        drop(store);
        let store=Automations::at(&root,Policy::default()).unwrap();
        assert_eq!(store.get(first).unwrap().id,first,"migration lost the existing automation");
        store.delete_automation(first).unwrap();
        drop(store);
        let reopened = Automations::at(&root, Policy::default()).unwrap();
        let second = reopened.create(&tests::draft("Second", "0 6 * * *")).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(second > first, "a restarted store reused a deleted automation id");
    }
    #[test]
    fn a_deleted_run_id_is_not_given_out_after_reopening() {
        let (store, root) = tests::store("retained-run-id");
        let first = store.create(&tests::draft("First", "0 6 * * *")).unwrap();
        let first_run = store.open_run(first, 100, false).unwrap();
        store.conn.execute_batch("DROP TRIGGER IF EXISTS automations_keep_identity; DROP TRIGGER IF EXISTS runs_keep_identity; DROP TABLE IF EXISTS id_sequences; ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version=2;").unwrap();
        drop(store);
        let store=Automations::at(&root,Policy::default()).unwrap();
        assert_eq!(store.get(first).unwrap().id,first,"migration lost the existing automation");
        assert_eq!(store.runs(Some(first),10).unwrap()[0].id,first_run,"migration lost the existing run");
        store.delete_automation(first).unwrap();
        drop(store);
        let reopened = Automations::at(&root, Policy::default()).unwrap();
        let second = reopened.create(&tests::draft("Second", "0 6 * * *")).unwrap();
        let second_run = reopened.open_run(second, 101, false).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(second_run > first_run, "a restarted store reused a removed run id");
    }

}
