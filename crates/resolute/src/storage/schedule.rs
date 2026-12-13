use rusqlite::Connection;

use crate::events::clock;

pub const SCHEMA_VERSION: i64 = 3;
pub const TITLE_CAP: usize = 80;
pub const NOTES_CAP: usize = 2000;
pub const MAX_RANGE_DAYS: i64 = 1461;
pub const DAY: i64 = 86_400;
pub const DEFAULT_MODEL_EVENTS: u32 = 1000;
const MAX_EVENT_DURATION: i64 = 366 * DAY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    Never,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

pub static REPEATS: &[Repeat] = &[
    Repeat::Never,
    Repeat::Daily,
    Repeat::Weekly,
    Repeat::Monthly,
    Repeat::Yearly,
];

impl Repeat {
    pub fn as_str(self) -> &'static str {
        match self {
            Repeat::Never => "never",
            Repeat::Daily => "daily",
            Repeat::Weekly => "weekly",
            Repeat::Monthly => "monthly",
            Repeat::Yearly => "yearly",
        }
    }

    pub fn reading(self) -> &'static str {
        match self {
            Repeat::Never => "Does not repeat",
            Repeat::Daily => "Every day",
            Repeat::Weekly => "Every week",
            Repeat::Monthly => "Every month",
            Repeat::Yearly => "Every year",
        }
    }

    pub fn parse(raw: &str) -> Option<Repeat> {
        REPEATS
            .iter()
            .copied()
            .find(|r| r.as_str() == raw.trim().to_ascii_lowercase())
    }
}

impl std::fmt::Display for Repeat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub id: i64,
    pub title: String,
    pub location: String,
    pub notes: String,
    pub color: String,
    pub starts_at: i64,
    pub duration_secs: i64,
    pub all_day: bool,
    pub repeat: String,
    pub reminder_secs: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub zone: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub location: String,
    pub notes: String,
    pub color: String,
    pub starts_at: i64,
    pub duration_secs: i64,
    pub all_day: bool,
    pub repeat: String,
    pub reminder_secs: Option<i64>,
    pub zone: String,
}

impl Draft {
    fn write_bytes(&self) -> usize {
        [&self.title, &self.location, &self.notes, &self.color, &self.repeat, &self.zone]
            .into_iter().fold(0usize, |bytes, text| bytes.saturating_add(text.len()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    pub event_id: i64,
    pub title: String,
    pub location: String,
    pub notes: String,
    pub color: String,
    pub starts_at: i64,
    pub ends_at: i64,
    pub duration_secs: i64,
    pub all_day: bool,
    pub repeat: String,
    pub reminder_secs: Option<i64>,
    pub is_repeat: bool,
    pub zone: String,
}

impl Occurrence {
    pub fn starts_iso(&self) -> String {
        clock::iso8601(self.starts_at)
    }

    pub fn ends_iso(&self) -> String {
        clock::iso8601(self.ends_at)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub event_id: i64,
    pub title: String,
    pub fires_at: i64,
    pub starts_at: i64,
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
            Error::Sqlite(err) => write!(f, "schedule: {err}"),
            Error::Io(err) => write!(f, "schedule: {err}"),
            Error::NotFound { id } => write!(f, "No event with id {id}."),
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

pub struct Schedule {
    conn: Connection,
    path: std::path::PathBuf,
}

impl Schedule {
    fn reserve_write(&self, bytes: usize) -> Result<crate::sandbox::disk::WriteLease, Error> {
        Ok(crate::sandbox::disk::reserve_write(&self.path, (bytes as u64).saturating_add(64 * 1024), None)?)
    }

    pub fn at(
        root: impl AsRef<std::path::Path>,
        policy: super::perms::Policy,
    ) -> Result<Schedule, Error> {
        let root = root.as_ref();
        let disk_root = std::path::absolute(root).map_err(|error| Error::Io(format!("The calendar path cannot be resolved: {error}. The operator must restore the working directory and retry.")))?;
        let _reserve = crate::sandbox::disk::reserve_write(&disk_root, 64 * 1024, None)?;
        std::fs::create_dir_all(root)?;
        super::tree::tighten_dir(root)?;
        let path = root.join(super::stores::SCHEDULE_FILE);
        super::perms::prepare_database(&path, policy)?;
        let _initialization = super::stores::initialization_lock(&path)?;
        let conn = Connection::open(&path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        let found: Option<i64> = super::stores::recorded_schema_version(&conn)?;
        if let Some(writer) = found
            && writer >= 1 {
            let version = super::stores::schema_min_reader(&conn, writer)?;
            if version > SCHEMA_VERSION {
                return Err(Error::Invalid(format!(
                    "Schedule store schema v{version} is newer than this binary \
                     supports (v{SCHEMA_VERSION}). Ask the operator to update Resolute."
                )));
            }
        }
        if found.is_some_and(|version| version < 1) {
            return Err(Error::Invalid(format!("Schedule store at {} requires schema v{SCHEMA_VERSION}. Back up this file and move it aside to create a new store.", path.display())));
        }
        if found.is_some() {
            for query in ["SELECT location, zone FROM events LIMIT 0", "SELECT sent_at FROM reminder_notices LIMIT 0"] {
                conn.prepare(query).map_err(|err| Error::Invalid(format!("Schedule store at {} has an unsupported schema: {err}. Back up the file and move it aside to create a new store.", path.display())))?;
            }
        }
        if found.is_some_and(|version| version >= SCHEMA_VERSION) {
            conn.prepare("SELECT call_id, session_id FROM events LIMIT 0")
                .map_err(|err| Error::Invalid(format!("Schedule store at {} has an unsupported schema: {err}. Back up the file and move it aside to create a new store.", path.display())))?;
        }
        if found.is_some_and(|version| version >= SCHEMA_VERSION) {
            conn.query_row("SELECT last FROM id_sequences WHERE name = 'events'", [], |row| row.get::<_, i64>(0)).map_err(|error| Error::Invalid(format!("The events identity sequence cannot be read: {error}. Ask the operator to restore this store from backup.")))?;
        }
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        conn.execute_batch("BEGIN IMMEDIATE")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS events (
                 id            INTEGER PRIMARY KEY,
                 title         TEXT NOT NULL,
                 notes         TEXT NOT NULL DEFAULT '',
                 location      TEXT NOT NULL DEFAULT '',
                 zone          TEXT NOT NULL DEFAULT '',
                 color         TEXT NOT NULL DEFAULT '',
                 starts_at     INTEGER NOT NULL,
                 duration_secs INTEGER NOT NULL,
                 all_day       INTEGER NOT NULL DEFAULT 0,
                 repeat        TEXT NOT NULL DEFAULT 'never',
                 reminder_secs INTEGER,
                 created_at    INTEGER NOT NULL,
                 updated_at    INTEGER NOT NULL,
                 call_id       TEXT,
                 session_id    TEXT
             );
             CREATE INDEX IF NOT EXISTS events_by_start ON events (starts_at);
             CREATE INDEX IF NOT EXISTS events_once_by_start ON events (starts_at) WHERE repeat = 'never';
             CREATE INDEX IF NOT EXISTS events_once_by_duration ON events (duration_secs) WHERE repeat = 'never';
             CREATE INDEX IF NOT EXISTS events_series_by_start ON events (starts_at) WHERE repeat != 'never';",
        )?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS reminder_notices (
                 event_id   INTEGER NOT NULL,
                 occurrence INTEGER NOT NULL,
                 state      TEXT NOT NULL,
                 fires_at   INTEGER NOT NULL,
                 decided_at INTEGER,
                 sent_at    INTEGER,
                 delivered_at INTEGER,
                 PRIMARY KEY (event_id, occurrence)
             );
             CREATE INDEX IF NOT EXISTS notices_by_fire ON reminder_notices (fires_at);
             CREATE TABLE IF NOT EXISTS agent_reminders (
                 event_id   INTEGER PRIMARY KEY,
                 session_id TEXT NOT NULL
             );",
        )?;
        if conn.prepare("SELECT delivered_at FROM reminder_notices LIMIT 0").is_err() {
            conn.execute_batch("ALTER TABLE reminder_notices ADD COLUMN delivered_at INTEGER")?;
        }
        if conn.prepare("SELECT written_by_session FROM events LIMIT 0").is_err() {
            conn.execute_batch("ALTER TABLE events ADD COLUMN written_by_session TEXT")?;
        }
        if found == Some(1) {
            conn.execute_batch("ALTER TABLE events ADD COLUMN call_id TEXT; ALTER TABLE events ADD COLUMN session_id TEXT;")?;
        }
        conn.execute_batch("CREATE INDEX IF NOT EXISTS events_from_model ON events (session_id, call_id) WHERE session_id IS NOT NULL;")?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS id_sequences (name TEXT PRIMARY KEY, last INTEGER NOT NULL CHECK(last >= 0));")?;
        if found.is_none_or(|version| version < SCHEMA_VERSION) {
            conn.execute("INSERT INTO id_sequences (name, last) VALUES ('events', (SELECT COALESCE(MAX(id), 0) FROM events)) ON CONFLICT(name) DO UPDATE SET last = MAX(last, excluded.last)", [])?;
        }
        conn.execute_batch("CREATE TRIGGER IF NOT EXISTS events_keep_identity AFTER INSERT ON events BEGIN UPDATE id_sequences SET last = MAX(last, NEW.id) WHERE name = 'events'; END;")?;
        super::stores::record_schema_compatibility(&conn, SCHEMA_VERSION, 3)?;
        conn.execute_batch("COMMIT")?;
        Ok(Schedule { conn, path: disk_root.join(super::stores::SCHEDULE_FILE) })
    }

    pub fn create(&self, draft: &Draft) -> Result<i64, Error> {
        self.create_from_call(draft, None)
    }

    pub fn create_from_call(&self, draft: &Draft, origin: Option<(&str, &str)>) -> Result<i64, Error> {
        self.create_from_call_with_limit(draft, origin, DEFAULT_MODEL_EVENTS)
    }

    pub fn create_from_call_with_limit(&self, draft: &Draft, origin: Option<(&str, &str)>, limit: u32) -> Result<i64, Error> {
        let origin_bytes = origin.map_or(0, |(session, call)| session.len().saturating_add(call.len()));
        let _reserve = self.reserve_write(draft.write_bytes().saturating_add(origin_bytes))?;
        let clean = check(draft)?;
        let now = now_secs();
        let transaction = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        if origin.is_some() {
            let kept: i64 = transaction.query_row("SELECT COUNT(*) FROM events WHERE session_id IS NOT NULL", [], |row| row.get(0))?;
            if kept >= i64::from(limit) {
                return Err(Error::Invalid(format!("The model has reached the calendar's limit of {limit} events. The operator should remove unneeded model-created events or raise `schedule.max_model_events` in the configuration, then retry.")));
            }
        }
        transaction.execute(
            "INSERT INTO events
             (id, title, notes, color, starts_at, duration_secs, all_day, repeat, reminder_secs,
              created_at, updated_at, location, zone, session_id, call_id)
             VALUES ((SELECT last + 1 FROM id_sequences WHERE name = 'events'), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                clean.title,
                clean.notes,
                clean.color,
                clean.starts_at,
                clean.duration_secs,
                i64::from(clean.all_day),
                clean.repeat,
                clean.reminder_secs,
                now,
                clean.location,
                clean.zone,
                origin.map(|(session, _)| session),
                origin.map(|(_, call)| call),
            ],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.commit()?;
        Ok(id)
    }

    pub fn event_from_call(&self, session_id: &str, call_id: &str) -> Result<Option<Event>, Error> {
        use rusqlite::OptionalExtension;
        Ok(self.conn.query_row(&format!("{SELECT} WHERE session_id = ?1 AND call_id = ?2"), rusqlite::params![session_id, call_id], row_to_event).optional()?)
    }

    pub fn update(&self, id: i64, draft: &Draft) -> Result<Event, Error> {
        let _reserve = self.reserve_write(draft.write_bytes())?;
        let before = self.get(id)?;
        let clean = check(draft)?;
        let transaction = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute(
            "UPDATE events SET title = ?2, notes = ?3, color = ?4, starts_at = ?5, \
             duration_secs = ?6, all_day = ?7, repeat = ?8, reminder_secs = ?9, \
             updated_at = ?10, location = ?11, zone = ?12 WHERE id = ?1",
            rusqlite::params![
                id,
                clean.title,
                clean.notes,
                clean.color,
                clean.starts_at,
                clean.duration_secs,
                i64::from(clean.all_day),
                clean.repeat,
                clean.reminder_secs,
                now_secs(),
                clean.location,
                clean.zone,
            ],
        )?;
        let changed = self.get(id)?;
        let raised = {
            let mut query = transaction.prepare("SELECT occurrence, fires_at FROM reminder_notices WHERE event_id = ?1 AND state = ?2")?;
            let rows = query.query_map(rusqlite::params![id, NoticeState::Raised.as_str()], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (occurrence, fires_at) in raised {
            let snoozed = before.reminder_secs.is_none_or(|lead| fires_at != occurrence - lead);
            let lead_moved = before.reminder_secs != changed.reminder_secs && !snoozed;
            if !holds_occurrence(&changed, occurrence)? || changed.reminder_secs.is_none() || lead_moved {
                transaction.execute("DELETE FROM reminder_notices WHERE event_id = ?1 AND occurrence = ?2 AND state = ?3", rusqlite::params![id, occurrence, NoticeState::Raised.as_str()])?;
            }
        }
        transaction.commit()?;
        Ok(changed)
    }

    pub fn get(&self, id: i64) -> Result<Event, Error> {
        self.conn
            .query_row(&format!("{SELECT} WHERE id = ?1"), [id], row_to_event)
            .map_err(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Error::NotFound { id },
                other => Error::Sqlite(other.to_string()),
            })
    }

    pub fn delete_event(&self, id: i64) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        let transaction = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?;
        let removed = transaction
            .execute("DELETE FROM events WHERE id = ?1", [id])?;
        if removed == 0 {
            return Err(Error::NotFound { id });
        }
        transaction
            .execute("DELETE FROM reminder_notices WHERE event_id = ?1", [id])?;
        transaction
            .execute("DELETE FROM agent_reminders WHERE event_id = ?1", [id])?;
        transaction.commit()?;
        Ok(())
    }

    pub fn remind_the_agent(&self, event_id: i64, session_id: Option<&str>) -> Result<(), Error> {
        let _reserve = self.reserve_write(session_id.map_or(0, str::len))?;
        match session_id {
            Some(session) => self.conn.execute(
                "INSERT INTO agent_reminders (event_id, session_id) VALUES (?1, ?2) \
                 ON CONFLICT(event_id) DO UPDATE SET session_id = excluded.session_id",
                rusqlite::params![event_id, session],
            )?,
            None => self.conn.execute("DELETE FROM agent_reminders WHERE event_id = ?1", [event_id])?,
        };
        Ok(())
    }

    pub fn agent_reminders_of(&self, session_id: &str, now: i64) -> Result<Vec<(i64, i64)>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT e.id, e.starts_at - COALESCE(e.reminder_secs, 0) FROM events e JOIN agent_reminders a ON a.event_id = e.id \
             WHERE a.session_id = ?1 AND (e.repeat != 'never' OR e.starts_at - COALESCE(e.reminder_secs, 0) > ?2)",
        )?;
        let held = stmt.query_map(rusqlite::params![session_id, now], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(held)
    }

    pub fn written_by_session(&self, event_id: i64) -> Result<Option<String>, Error> {
        use rusqlite::OptionalExtension;
        Ok(self.conn.query_row("SELECT written_by_session FROM events WHERE id = ?1", [event_id], |row| row.get::<_, Option<String>>(0)).optional()?.flatten())
    }

    pub fn last_written_by(&self, event_id: i64, session: Option<&str>) -> Result<(), Error> {
        let _reserve = self.reserve_write(session.map_or(0, str::len))?;
        self.conn.execute("UPDATE events SET written_by_session = ?2 WHERE id = ?1", rusqlite::params![event_id, session])?;
        Ok(())
    }

    pub fn made_by_session(&self, event_id: i64) -> Result<Option<String>, Error> {
        use rusqlite::OptionalExtension;
        Ok(self.conn.query_row("SELECT session_id FROM events WHERE id = ?1", [event_id], |row| row.get::<_, Option<String>>(0)).optional()?.flatten())
    }

    pub fn reminded_session(&self, event_id: i64) -> Result<Option<String>, Error> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row("SELECT session_id FROM agent_reminders WHERE event_id = ?1", [event_id], |row| row.get(0))
            .optional()?)
    }

    pub fn all(&self) -> Result<Vec<Event>, Error> {
        let mut stmt = self.conn.prepare(&format!("{SELECT} ORDER BY starts_at"))?;
        let rows = stmt.query_map([], row_to_event)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn window_candidates(&self, from: i64, to: i64, reminders: bool) -> Result<Vec<Event>, Error> {
        if to < from {
            return Err(Error::Invalid("A date range ends before it starts. The operator should give an increasing window and retry.".into()));
        }
        let upper = to.checked_add(if reminders { MAX_REMINDER_LEAD } else { 0 })
            .ok_or_else(|| Error::Invalid("The calendar window exceeds the supported time range. The operator should request a shorter window and retry.".into()))?;
        let width = upper.checked_sub(from).ok_or_else(|| Error::Invalid("The calendar window exceeds the supported time range. The operator should request a shorter window and retry.".into()))?;
        if width / DAY > MAX_RANGE_DAYS {
            return Err(Error::Invalid(format!("A date range covers at most {MAX_RANGE_DAYS} days. The operator should ask for a shorter window and retry.")));
        }
        let lower = from.saturating_sub(if reminders { 0 } else { MAX_EVENT_DURATION });
        let once = if reminders { "AND reminder_secs IS NOT NULL AND starts_at - reminder_secs >= ?1 AND starts_at - reminder_secs < ?2" } else { "AND starts_at + duration_secs > ?1" };
        let series = if reminders { "AND reminder_secs IS NOT NULL" } else { "" };
        let older = if reminders { String::new() } else { format!(" UNION ALL {SELECT} INDEXED BY events_once_by_duration WHERE repeat = 'never' AND duration_secs > {MAX_EVENT_DURATION} AND starts_at < ?4 AND starts_at + duration_secs > ?1") };
        let mut statement = self.conn.prepare(&format!("{SELECT} WHERE repeat = 'never' AND starts_at >= ?4 AND starts_at < ?3 {once} UNION ALL {SELECT} WHERE repeat != 'never' AND starts_at < ?3 {series}{older} ORDER BY starts_at"))?;
        let rows = statement.query_map(rusqlite::params![from, to, upper, lower], row_to_event)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn events_in_range(&self, from: i64, to: i64) -> Result<Vec<Event>, Error> {
        let mut events = Vec::new();
        for event in self.window_candidates(from, to, false)? {
            let mut occurrences = Vec::new();
            expand_calendar_limited(&event, from, to, &mut occurrences, 1)?;
            if !occurrences.is_empty() { events.push(event); }
        }
        Ok(events)
    }

    pub fn in_range(&self, from: i64, to: i64) -> Result<Vec<Occurrence>, Error> {
        let mut out = Vec::new();
        for event in self.window_candidates(from, to, false)? {
            expand_into(&event, from, to, &mut out)?;
        }
        out.sort_by(|a, b| {
            a.starts_at
                .cmp(&b.starts_at)
                .then_with(|| a.title.cmp(&b.title))
        });
        Ok(out)
    }

    pub fn on_day(&self, day_epoch: i64, offset_seconds: i32) -> Result<Vec<Occurrence>, Error> {
        let offset = i64::from(offset_seconds);
        let start = day_epoch.checked_add(offset).and_then(|local| local.div_euclid(DAY).checked_mul(DAY))
            .and_then(|midnight| midnight.checked_sub(offset))
            .ok_or_else(|| Error::Invalid("The day is outside the supported time range.".to_string()))?;
        let end = start.checked_add(DAY).ok_or_else(|| Error::Invalid("The day is outside the supported time range.".to_string()))?;
        self.in_range(start, end)
    }

    pub fn on_day_in(&self, day_epoch: i64, zone: &jiff::tz::TimeZone) -> Result<Vec<Occurrence>, Error> {
        let outside = || Error::Invalid("The day is outside the supported time range.".to_string());
        let local = jiff::Timestamp::from_second(day_epoch).map_err(|_| outside())?.to_zoned(zone.clone());
        let start = local.start_of_day().map_err(|_| outside())?;
        let end = start.tomorrow().and_then(|next| next.start_of_day()).map_err(|_| outside())?;
        self.in_range(start.timestamp().as_second(), end.timestamp().as_second())
    }

    pub fn next_after(&self, epoch: i64, count: usize) -> Result<Vec<Occurrence>, Error> {
        if count == 0 { return Ok(Vec::new()); }
        let to = epoch.checked_add(MAX_RANGE_DAYS * DAY).ok_or_else(|| Error::Invalid("The date is outside the supported time range.".into()))?;
        let mut found = Vec::new();
        for event in self.window_candidates(epoch, to, false)? {
            expand_calendar_limited(&event, epoch, to, &mut found, count)?;
            found.sort_by(|a, b| a.starts_at.cmp(&b.starts_at).then_with(|| a.title.cmp(&b.title)));
            found.truncate(count);
        }
        Ok(found)
    }

    pub fn notice_for(&self, event_id: i64, occurrence: i64) -> Result<Option<Notice>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT state, fires_at, decided_at, sent_at, delivered_at FROM reminder_notices \
             WHERE event_id = ?1 AND occurrence = ?2",
        )?;
        let mut rows = stmt.query(rusqlite::params![event_id, occurrence])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let held: String = row.get(0)?;
        let Some(state) = NoticeState::parse(&held) else {
            return Err(Error::Invalid(format!(
                "The reminder notice for event {event_id} at {occurrence} is recorded as \
                 `{held}`, which is not a state Resolute recognizes."
            )));
        };
        Ok(Some(Notice {
            event_id,
            occurrence,
            state,
            fires_at: row.get(1)?,
            decided_at: row.get(2)?,
            sent_at: row.get(3)?,
            delivered_at: row.get(4)?,
        }))
    }

    pub fn raise_notice(&self, event_id: i64, occurrence: i64, fires_at: i64) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        self.conn.execute(
            "INSERT INTO reminder_notices (event_id, occurrence, state, fires_at, decided_at) \
             VALUES (?1, ?2, ?3, ?4, NULL) \
             ON CONFLICT(event_id, occurrence) DO NOTHING",
            rusqlite::params![event_id, occurrence, NoticeState::Raised.as_str(), fires_at],
        )?;
        Ok(())
    }

    pub fn mark_delivered(&self, event_id: i64, occurrence: i64, at: i64) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        let marked = self.conn.execute(
            "UPDATE reminder_notices SET delivered_at = ?3 WHERE event_id = ?1 AND occurrence = ?2",
            rusqlite::params![event_id, occurrence, at],
        )?;
        if marked == 0 {
            return Err(no_notice(event_id, occurrence));
        }
        Ok(())
    }

    pub fn release_sent(&self, event_id: i64, occurrence: i64) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        let released = self.conn.execute(
            "UPDATE reminder_notices SET sent_at = NULL WHERE event_id = ?1 AND occurrence = ?2",
            rusqlite::params![event_id, occurrence],
        )?;
        if released == 0 {
            return Err(no_notice(event_id, occurrence));
        }
        Ok(())
    }

    pub fn mark_sent(&self, event_id: i64, occurrence: i64, at: i64) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        let marked = self.conn.execute(
            "UPDATE reminder_notices SET sent_at = ?3 WHERE event_id = ?1 AND occurrence = ?2",
            rusqlite::params![event_id, occurrence, at],
        )?;
        if marked == 0 {
            return Err(no_notice(event_id, occurrence));
        }
        Ok(())
    }

    pub fn close_notice(
        &self,
        event_id: i64,
        occurrence: i64,
        state: NoticeState,
        at: i64,
    ) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        if !state.closes_a_notice() {
            return Err(Error::Invalid(format!(
                "`{}` does not close a reminder, so recording it here would leave the \
                 notice open while reading as answered",
                state.as_str()
            )));
        }
        let closed = self.conn.execute(
            "UPDATE reminder_notices SET state = ?3, decided_at = ?4 \
             WHERE event_id = ?1 AND occurrence = ?2",
            rusqlite::params![event_id, occurrence, state.as_str(), at],
        )?;
        if closed == 0 {
            return Err(no_notice(event_id, occurrence));
        }
        Ok(())
    }

    pub fn snooze_notice(
        &self,
        event_id: i64,
        occurrence: i64,
        fires_at: i64,
    ) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        let moved = self.conn.execute(
            "UPDATE reminder_notices SET state = ?3, fires_at = ?4, decided_at = NULL \
             WHERE event_id = ?1 AND occurrence = ?2",
            rusqlite::params![event_id, occurrence, NoticeState::Raised.as_str(), fires_at],
        )?;
        if moved == 0 {
            return Err(no_notice(event_id, occurrence));
        }
        Ok(())
    }

    pub fn reminders_due(&self, now: i64, since: i64) -> Result<Vec<Reminder>, Error> {
        let mut out = Vec::new();
        for reminder in self.reminders_between(since + 1, now + 1)? {
            match self.notice_for(reminder.event_id, reminder.starts_at)? {
                Some(notice) if notice.state.closes_a_notice() => continue,
                Some(notice) if notice.fires_at > now => continue,
                Some(notice) => out.push(Reminder {
                    fires_at: notice.fires_at,
                    ..reminder
                }),
                None => out.push(reminder),
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT event_id, occurrence, fires_at FROM reminder_notices \
             WHERE state = ?1 AND fires_at <= ?2",
        )?;
        let mut rows = stmt.query(rusqlite::params![NoticeState::Raised.as_str(), now])?;
        while let Some(row) = rows.next()? {
            let event_id: i64 = row.get(0)?;
            let occurrence: i64 = row.get(1)?;
            if out
                .iter()
                .any(|held| held.event_id == event_id && held.starts_at == occurrence)
            {
                continue;
            }
            let event = match self.get(event_id) {
                Ok(event) => event,
                Err(Error::NotFound { .. }) => continue,
                Err(other) => return Err(other),
            };
            if !holds_occurrence(&event, occurrence)? {
                continue;
            }
            out.push(Reminder {
                event_id,
                title: event.title,
                fires_at: row.get(2)?,
                starts_at: occurrence,
            });
        }
        out.sort_by_key(|r| (r.fires_at, r.event_id));
        Ok(out)
    }

    pub fn reminders_between(&self, from: i64, to: i64) -> Result<Vec<Reminder>, Error> {
        let mut out = Vec::new();
        let events = self.window_candidates(from, to, true)?;
        let end = to.checked_add(MAX_REMINDER_LEAD).ok_or_else(|| Error::Invalid("The reminder window exceeds the supported time range. The operator should ask for a shorter window and retry.".into()))?;
        let mut occurrences = Vec::new();
        for event in events { expand_into(&event, from, end, &mut occurrences)?; }
        for occurrence in occurrences {
            let Some(lead) = occurrence.reminder_secs else {
                continue;
            };
            let fires_at = occurrence.starts_at - lead;
            if fires_at < from || fires_at >= to {
                continue;
            }
            out.push(Reminder {
                event_id: occurrence.event_id,
                title: occurrence.title.clone(),
                fires_at,
                starts_at: occurrence.starts_at,
            });
        }
        out.sort_by_key(|r| r.fires_at);
        Ok(out)
    }
}

pub const MAX_REMINDER_LEAD: i64 = 7 * DAY;

pub const REMINDER_LADDER: &[i64] = &[DAY, 2 * 3600, 3600, 1800, 900, 600, 300];

pub fn shorter_lead(lead: i64) -> Option<i64> {
    REMINDER_LADDER.iter().copied().find(|rung| *rung < lead)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeState {
    Raised,
    Confirmed,
    Ignored,
    Missed,
}

impl NoticeState {
    pub fn as_str(self) -> &'static str {
        match self {
            NoticeState::Raised => "raised",
            NoticeState::Confirmed => "confirmed",
            NoticeState::Ignored => "ignored",
            NoticeState::Missed => "missed",
        }
    }

    pub fn parse(held: &str) -> Option<NoticeState> {
        match held {
            "raised" => Some(NoticeState::Raised),
            "confirmed" => Some(NoticeState::Confirmed),
            "ignored" => Some(NoticeState::Ignored),
            "missed" => Some(NoticeState::Missed),
            _ => None,
        }
    }

    pub fn closes_a_notice(self) -> bool {
        !matches!(self, NoticeState::Raised)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub event_id: i64,
    pub occurrence: i64,
    pub state: NoticeState,
    pub fires_at: i64,
    pub decided_at: Option<i64>,
    pub sent_at: Option<i64>,
    pub delivered_at: Option<i64>,
}

const SELECT: &str = "SELECT id, title, notes, color, starts_at, duration_secs, all_day, \
                      repeat, reminder_secs, created_at, updated_at, location, zone FROM events";

fn no_notice(event_id: i64, occurrence: i64) -> Error {
    Error::Invalid(format!(
        "Event {event_id} has no reminder notice for the occurrence starting at \
         {occurrence}, so there is nothing to answer."
    ))
}

fn holds_occurrence(event: &Event, occurrence: i64) -> Result<bool, Error> {
    let mut found = Vec::new();
    expand_into(event, occurrence - 1, occurrence + 1, &mut found)?;
    Ok(found.iter().any(|held| held.starts_at == occurrence))
}

#[cfg(test)]
thread_local! {
    static MATERIALIZED_OCCURRENCES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static EXPANSION_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn expand_into(event: &Event, from: i64, to: i64, out: &mut Vec<Occurrence>) -> Result<(), Error> {
    expand_calendar_limited(event, from, to, out, usize::MAX)
}

fn expand_calendar_limited(event: &Event, from: i64, to: i64, out: &mut Vec<Occurrence>, count: usize) -> Result<(), Error> {
    if count == 0 { return Ok(()); }
    let enough = out.len().saturating_add(count);
    let repeat = Repeat::parse(&event.repeat).unwrap_or(Repeat::Never);
    let duration = event.duration_secs.max(0);
    let mut push = |starts_at: i64, is_repeat: bool| {
        let ends_at = starts_at + duration;
        if ends_at <= from || starts_at >= to {
            return false;
        }
        #[cfg(test)]
        MATERIALIZED_OCCURRENCES.with(|count| count.set(count.get()+1));
        out.push(Occurrence {
            event_id: event.id,
            title: event.title.clone(),
            location: event.location.clone(),
            notes: event.notes.clone(),
            color: event.color.clone(),
            starts_at,
            ends_at,
            duration_secs: duration,
            all_day: event.all_day,
            repeat: event.repeat.clone(),
            reminder_secs: event.reminder_secs,
            is_repeat,
            zone: event.zone.clone(),
        });
        out.len() >= enough
    };

    if repeat == Repeat::Never {
        push(event.starts_at, false);
        return Ok(());
    }
    if event.zone.is_empty() { return Err(Error::Invalid(format!("Event {} has no series zone. The operator must edit its time zone before its series can be expanded; no replacement zone was guessed.", event.id))); }
    let zone = jiff::tz::TimeZone::get(&event.zone).ok().filter(|zone| zone.iana_name().is_some()).ok_or_else(|| Error::Invalid(format!("Event {} has an invalid series zone. The operator must edit its time zone before its series can be expanded; no replacement zone was guessed.", event.id)))?;
    let Some(first) = jiff::Timestamp::from_second(event.starts_at).ok().map(|at| at.to_zoned(zone.clone()).datetime()) else {
        return Ok(());
    };
    let step_days = match repeat {
        Repeat::Daily => 1,
        Repeat::Weekly => 7,
        _ => 0,
    };
    let beginning = from.saturating_sub(duration);
    let local = jiff::Timestamp::from_second(beginning).ok().map(|at| at.to_zoned(zone.clone()).date());
    let mut step = if step_days > 0 {
        (beginning.saturating_sub(event.starts_at).div_euclid(step_days * DAY) - 1).max(0)
    } else {
        local.map(|date| match repeat {
            Repeat::Monthly => ((i64::from(date.year()) - i64::from(first.year())) * 12 + i64::from(date.month()) - i64::from(first.month()) - 1).max(0),
            Repeat::Yearly => (i64::from(date.year()) - i64::from(first.year()) - 1).max(0),
            _ => 0,
        }).unwrap_or(0)
    };
    let mut guard = 0;
    while guard <= MAX_RANGE_DAYS {
        #[cfg(test)]
        EXPANSION_STEPS.with(|count| count.set(count.get() + 1));
        guard += 1;
        let date = match repeat {
            Repeat::Monthly => {
                let total = (first.month() as i64 - 1) + step;
                let year = first.year() as i64 + total.div_euclid(12);
                jiff::civil::Date::new(year as i16, (total.rem_euclid(12) + 1) as i8, first.day()).ok()
            }
            Repeat::Yearly => jiff::civil::Date::new((first.year() as i64 + step) as i16, first.month(), first.day()).ok(),
            _ => first.date().checked_add(jiff::Span::new().days(step * step_days)).ok(),
        };
        let at = date.and_then(|date| date.to_datetime(first.time()).to_zoned(zone.clone()).ok()).map(|at| at.timestamp().as_second());
        step += 1;
        let Some(at) = at else {
            continue;
        };
        if at >= to {
            break;
        }
        if push(at, at != event.starts_at) { break; }
    }
    Ok(())
}

fn check(draft: &Draft) -> Result<Draft, Error> {
    let title = draft.title.trim();
    if title.is_empty() {
        return Err(Error::Invalid("An event needs a title.".to_string()));
    }
    if title.chars().count() > TITLE_CAP {
        return Err(Error::Invalid(format!(
            "An event title is at most {TITLE_CAP} characters."
        )));
    }
    if draft.notes.chars().count() > NOTES_CAP {
        return Err(Error::Invalid(format!(
            "Event notes are at most {NOTES_CAP} characters."
        )));
    }
    if draft.location.chars().count() > NOTES_CAP {
        return Err(Error::Invalid(format!("An event location is at most {NOTES_CAP} characters.")));
    }
    if draft.duration_secs < 0 {
        return Err(Error::Invalid(
            "An event lasts for a duration, so it cannot end before it starts.".to_string(),
        ));
    }
    if draft.duration_secs > MAX_EVENT_DURATION {
        return Err(Error::Invalid("An event lasts at most a year.".to_string()));
    }
    let repeat = Repeat::parse(&draft.repeat).ok_or_else(|| {
        Error::Invalid(format!(
            "`{}` is not a repetition. The five are {}.",
            draft.repeat,
            REPEATS
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    if let Some(lead) = draft.reminder_secs
        && !(0..=MAX_REMINDER_LEAD).contains(&lead)
    {
        return Err(Error::Invalid(format!(
            "A reminder fires between the event and {} days before it.",
            MAX_REMINDER_LEAD / DAY
        )));
    }
    let color = super::prompts::normalize_color(&draft.color).ok_or_else(|| {
        Error::Invalid(format!(
            "`{}` is not a color. Give three or six hexadecimal digits, \
             with or without a leading `#`, or leave it empty.",
            draft.color
        ))
    })?;

    let zone = if draft.zone.trim().is_empty() {
        let local = jiff::tz::TimeZone::try_system().map_err(|why| Error::Invalid(format!("This machine's time zone cannot be read: {why}. The operator must give this event an IANA time zone explicitly.")))?;
        local.iana_name().ok_or_else(|| Error::Invalid("This machine's time zone has no IANA name. The operator must give this event an IANA time zone explicitly.".into()))?.to_string()
    } else { draft.zone.trim().to_string() };
    if !zone.is_empty() && jiff::tz::TimeZone::get(&zone).ok().is_none_or(|held| held.iana_name().is_none()) {
        return Err(Error::Invalid(format!(
            "`{zone}` is not a time zone this build knows. Give an IANA name such as \
             America/Denver, or leave it empty for this machine's zone."
        )));
    }

    Ok(Draft {
        title: title.to_string(),
        location: draft.location.trim().to_string(),
        notes: draft.notes.clone(),
        color,
        starts_at: draft.starts_at,
        duration_secs: draft.duration_secs,
        all_day: draft.all_day,
        repeat: repeat.as_str().to_string(),
        reminder_secs: draft.reminder_secs,
        zone,
    })
}

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    #[cfg(test)]
    ROWS_READ.with(|count| count.set(count.get() + 1));
    Ok(Event {
        id: row.get(0)?,
        title: row.get(1)?,
        notes: row.get(2)?,
        color: row.get(3)?,
        starts_at: row.get(4)?,
        duration_secs: row.get(5)?,
        all_day: row.get::<_, i64>(6)? != 0,
        repeat: row.get(7)?,
        reminder_secs: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        location: row.get(11)?,
        zone: row.get(12)?,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod scheduling_guards {
    use super::*;
    fn event_draft() -> Draft {
        Draft { title:"Appointment".into(), notes:"Notes".into(), location:"Office".into(), color:String::new(), starts_at:crate::events::clock::epoch_from_iso8601("2026-09-03T10:00:00Z").unwrap(), duration_secs:3600, all_day:false, repeat:"daily".into(), reminder_secs:Some(300), zone:"UTC".into() }
    }
    #[test]
    fn editing_words_keeps_a_reminder_already_sent() {
        let (store,root)=super::tests::store("sent-reminder-edit");
        let mut d=event_draft();let id=store.create(&d).unwrap();
        store.raise_notice(id,d.starts_at,d.starts_at-300).unwrap();
        store.mark_sent(id,d.starts_at,d.starts_at-299).unwrap();
        store.mark_delivered(id,d.starts_at,d.starts_at-298).unwrap();
        d.title="New title".into();d.notes="New notes".into();d.location="Other office".into();
        store.update(id,&d).unwrap();
        let notice=store.notice_for(id,d.starts_at).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(notice.and_then(|n|n.sent_at),Some(d.starts_at-299),"an unchanged occurrence lost its delivery history");
    }
    #[test]
    fn editing_a_series_keeps_unchanged_occurrences_snoozed() {
        let (store,root)=super::tests::store("snoozed-series-edit");
        let mut d=event_draft();d.reminder_secs=Some(DAY);let id=store.create(&d).unwrap();
        let occurrence=d.starts_at+DAY;
        store.raise_notice(id,occurrence,occurrence-DAY).unwrap();
        store.snooze_notice(id,occurrence,occurrence-300).unwrap();
        d.duration_secs=7200;d.reminder_secs=Some(3600);
        store.update(id,&d).unwrap();let notice=store.notice_for(id,occurrence).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(notice.map(|n|n.fires_at),Some(occurrence-300),"editing the series undid an existing snooze");
    }
    #[test]
    fn moving_a_series_keeps_notices_for_occurrences_that_still_exist() {
        let (store,root)=super::tests::store("partial-series-edit");let mut d=event_draft();d.reminder_secs=Some(DAY);let id=store.create(&d).unwrap();
        let retained=d.starts_at+2*DAY;store.raise_notice(id,retained,retained-DAY).unwrap();store.snooze_notice(id,retained,retained-300).unwrap();
        store.raise_notice(id,d.starts_at,d.starts_at-DAY).unwrap();let removed=d.starts_at;
        d.starts_at+=DAY;store.update(id,&d).unwrap();
        let held=store.notice_for(id,retained).unwrap();let gone=store.notice_for(id,removed).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(held.map(|n|n.fires_at),Some(retained-300),"a moved series lost a snooze for an unchanged occurrence");
        assert!(gone.is_none(),"a moved-away occurrence kept an open notice");
    }

    #[test]
    fn a_new_lead_reminds_again_at_the_new_time() {
        let (store,root)=super::tests::store("new-lead-edit");
        let mut d=event_draft();d.reminder_secs=Some(3600);let id=store.create(&d).unwrap();
        store.raise_notice(id,d.starts_at,d.starts_at-3600).unwrap();
        store.mark_sent(id,d.starts_at,d.starts_at-3600).unwrap();
        d.reminder_secs=Some(900);store.update(id,&d).unwrap();
        let due=store.reminders_due(d.starts_at-900,d.starts_at-901).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(due.iter().any(|r|r.event_id==id&&r.fires_at==d.starts_at-900),"the reminder moved to 15 minutes before and was never sent at its new time: {due:?}");
    }
    #[test]
    fn a_removed_reminder_leaves_nothing_open_to_be_called_missed() {
        let (store,root)=super::tests::store("removed-reminder-edit");
        let mut d=event_draft();let id=store.create(&d).unwrap();
        store.raise_notice(id,d.starts_at,d.starts_at-300).unwrap();
        store.mark_sent(id,d.starts_at,d.starts_at-299).unwrap();
        d.reminder_secs=None;store.update(id,&d).unwrap();
        let open=store.notice_for(id,d.starts_at).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(open.is_none(),"a reminder the operator removed is still open and is told as missed when the event begins: {open:?}");
    }

    #[test]
    fn an_event_location_has_the_same_bound_as_notes() {
        let (store,root)=super::tests::store("location-cap");
        let mut d=event_draft();d.location="é".repeat(NOTES_CAP+1);
        let too_long=store.create(&d);d.location="é".repeat(NOTES_CAP);let bounded=store.create(&d);
        std::fs::remove_dir_all(root).unwrap();
        assert!(too_long.is_err(),"an arbitrarily long location was stored");assert!(bounded.is_ok(),"the bound counted bytes instead of characters");
    }
    #[test]
    fn the_next_event_does_not_materialize_four_years_of_series() {
        let (store,root)=super::tests::store("next-event-bound");let d=event_draft();
        let mut old_series=d.clone();old_series.starts_at-=365*DAY;store.create(&old_series).unwrap();
        let mut earlier=d.clone();earlier.title="Earlier".into();earlier.repeat="never".into();earlier.starts_at-=1800;store.create(&earlier).unwrap();
        MATERIALIZED_OCCURRENCES.with(|n|n.set(0));
        let next=store.next_after(d.starts_at-3600,1).unwrap();let copies=MATERIALIZED_OCCURRENCES.with(|n|n.get());
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(next.len(),1);assert_eq!(next[0].title,"Earlier");
        assert!(copies<=2,"requesting one occurrence copied {copies} occurrences and their notes/location");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_writes_keep_the_free_disk_reserve() {
        let started = std::time::Instant::now();
        let scratch = crate::storage::scratch::root();
        let here = std::env::current_dir().unwrap();
        if [&scratch, &here].into_iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR) {
            crate::enforcement::stood_down("calendar reserve writes", Some("the scratch disk has less than the test write floor free"), "this filtered library test after the operator frees scratch space");
            return;
        }
        let relative = std::path::PathBuf::from(format!(".calendar-relative-{}", crate::session::live::new_id()));
        let relative_write = (|| {
            let store = Schedule::at(&relative, crate::storage::perms::Policy::default())?;
            store.create(&Draft { title:"Plan".into(), starts_at:3600, duration_secs:600, repeat:"never".into(), zone:"UTC".into(), ..Draft::default() }).map(|_| ())
        })();
        if relative.exists() { std::fs::remove_dir_all(&relative).unwrap(); }
        assert!(relative_write.is_ok(), "the control failed: a relative store path could not write: {relative_write:?}");
        let (store, root) = store("disk-reserve");
        let _config = crate::config::held::hold_for_this_session(&root, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=64\nfree_disk_reserve_inodes=0\n"));
        let roomy = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024 * 1024));
        let draft = Draft { title: "Plan".into(), notes: "retained".into(), starts_at: 3600, duration_secs: 600, repeat: "never".into(), zone: "UTC".into(), ..Draft::default() };
        let id = store.create(&draft).expect("the control failed: a calendar entry with room was not created");
        store.update(id, &draft).expect("the control failed: a calendar entry with room was not updated");
        store.remind_the_agent(id, Some("s_owner")).unwrap();
        store.last_written_by(id, Some("s_owner")).unwrap();
        store.raise_notice(id, 3600, 3300).unwrap();
        store.mark_sent(id, 3600, 3301).unwrap();
        store.release_sent(id, 3600).unwrap();
        store.mark_delivered(id, 3600, 3302).unwrap();
        store.snooze_notice(id, 3600, 3400).unwrap();
        store.close_notice(id, 3600, NoticeState::Ignored, 3401).unwrap();
        let removed = store.create(&draft).unwrap();
        store.delete_event(removed).unwrap();
        let event = store.get(id).unwrap();
        let notice = store.notice_for(id, 3600).unwrap();
        drop(roomy);
        let tight = crate::sandbox::disk::free_space_for_this_thread(|_| Some(64 * 1024 * 1024 + 1));
        let initialization = Schedule::at(root.join("fresh"), crate::storage::perms::Policy::default()).err().map(|err| err.to_string());
        let initialized = root.join("fresh").join(super::super::stores::SCHEDULE_FILE).exists();
        let changed = Draft { notes: "replacement".into(), ..draft.clone() };
        let results = [
            store.create(&draft).map(|_| ()),
            store.create_from_call(&draft, Some(("s_owner", "c_new"))).map(|_| ()),
            store.update(id, &changed).map(|_| ()),
            store.remind_the_agent(id, Some("s_other")),
            store.last_written_by(id, Some("s_other")),
            store.raise_notice(id, 7200, 6900),
            store.mark_sent(id, 3600, 3500),
            store.release_sent(id, 3600),
            store.mark_delivered(id, 3600, 3501),
            store.snooze_notice(id, 3600, 3550),
            store.close_notice(id, 3600, NoticeState::Ignored, 3502),
            store.delete_event(id),
        ];
        let after = store.get(id);
        let after_notice = store.notice_for(id, 3600).unwrap();
        let author = store.written_by_session(id).unwrap();
        let recipient = store.reminded_session(id).unwrap();
        let count = store.all().unwrap().len();
        drop(tight);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        let said = initialization.expect("database initialization spent the free-disk reserve");
        assert!(said.contains("free_disk_reserve_mb") && said.contains("operator"), "the initialization refusal does not name the reserve and remedy: {said}");
        assert!(!initialized, "refused initialization left a database");
        for result in results {
            let said = result.expect_err("a calendar write spent the free-disk reserve").to_string();
            assert!(said.contains("free_disk_reserve_mb") && said.contains("operator"), "the refusal does not name the reserve and remedy: {said}");
        }
        assert_eq!(after.unwrap(), event);
        assert_eq!(after_notice, notice);
        assert_eq!(author.as_deref(), Some("s_owner"));
        assert_eq!(recipient.as_deref(), Some("s_owner"));
        assert_eq!(count, 1);
        println!("measured twelve calendar writer paths with roomy controls and an injected reserve boundary in {:?}", started.elapsed());
    }


    #[test]
    fn an_invalid_oldest_reader_refuses_without_changing_rows() {
        for oldest in [0, SCHEMA_VERSION + 1] {
            let (store, dir) = store("invalid-reader-floor");
            store.create(&Draft { title: "Retained".into(), starts_at: now_secs(), duration_secs: 3600, repeat: "never".into(), ..Draft::default() }).unwrap();
            store.conn.execute("UPDATE schema_version SET min_reader = ?1", [oldest]).unwrap();
            let before: i64 = store.conn.query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0)).unwrap();
            drop(store);
            let result = Schedule::at(&dir, super::super::perms::Policy::default());
            let refused = result.err().map(|why| why.to_string());
            let conn = Connection::open(dir.join(super::super::stores::SCHEDULE_FILE)).unwrap();
            let after: i64 = conn.query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0)).unwrap();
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
        let id = store.create(&Draft { title: "Retained".into(), starts_at: 1_900_000_000, duration_secs: 600, repeat: "never".into(), ..Default::default() }).unwrap();
        if store.conn.prepare("SELECT min_reader FROM schema_version").is_err() { store.conn.execute_batch("ALTER TABLE schema_version ADD COLUMN min_reader INTEGER").unwrap(); }
        store.conn.execute("UPDATE schema_version SET version = ?1, min_reader = ?2", rusqlite::params![SCHEMA_VERSION + 1, SCHEMA_VERSION]).unwrap();
        drop(store);
        let reopened = Schedule::at(&dir, super::super::perms::Policy::default()).expect("a compatible additive schema was refused");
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
        let why = Schedule::at(&dir, super::super::perms::Policy::default()).err().expect("an incompatible schema was accepted").to_string();
        assert!(why.contains("newer than this binary") && why.contains("update Resolute"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_event_and_its_reminder_are_one_failed_write() {
        let (store, root) = store("create-failure");
        let mut event = draft("Before", "2026-09-03T10:00:00Z", 1);
        event.reminder_secs = Some(300);
        store.conn.execute_batch("CREATE TRIGGER refuse_create BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'planted event fault'); END;").unwrap();
        assert!(store.create(&event).is_err());
        assert_eq!(store.conn.query_row("SELECT count(*) FROM events", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
        store.conn.execute_batch("DROP TRIGGER refuse_create").unwrap();
        let id = store.create(&event).unwrap();
        assert_eq!(store.get(id).unwrap().reminder_secs, Some(300));
        std::fs::remove_dir_all(root).unwrap();
    }


    pub(super) fn store(tag: &str) -> (Schedule, std::path::PathBuf) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-schedule-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Schedule::at(&dir, super::super::perms::Policy::default()).unwrap();
        (store, dir)
    }

    pub(super) fn at(text: &str) -> i64 {
        clock::epoch_from_iso8601(text).expect("a fixture timestamp")
    }

    #[test]
    fn a_failed_calendar_edit_keeps_the_event_and_its_reminder() {
        for statement in ["BEFORE DELETE ON reminder_notices", "BEFORE UPDATE ON events"] {
        let (store, dir) = store("edit-failure");
        let d = draft("Before", "2026-09-03T15:30:00Z", 1);
        let id = store.create(&d).unwrap();
        store.raise_notice(id, d.starts_at, d.starts_at - 60).unwrap();
        store.conn.execute_batch(&format!("CREATE TRIGGER fail_edit {statement} BEGIN SELECT RAISE(ABORT, 'planted update fault'); END;")).unwrap();
        let mut changed = d.clone(); changed.title = "After".into(); changed.starts_at += 60;
        assert!(store.update(id, &changed).is_err());
        assert_eq!(store.get(id).unwrap().title, "Before");
        assert!(store.notice_for(id, d.starts_at).unwrap().is_some(), "failed event edit had already removed its reminder");
        store.conn.execute_batch("DROP TRIGGER fail_edit;").unwrap();
        assert_eq!(store.update(id, &changed).unwrap().title, "After");
        assert!(store.notice_for(id, d.starts_at).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_failed_calendar_delete_keeps_the_event_and_its_reminder() {
        for table in ["events", "reminder_notices"] {
        let (store, dir) = store("delete-failure");
        let d = draft("Before", "2026-09-03T15:30:00Z", 1);
        let id = store.create(&d).unwrap();
        store.raise_notice(id, d.starts_at, d.starts_at - 60).unwrap();
        store.conn.execute_batch(&format!("CREATE TRIGGER fail_notice_delete BEFORE DELETE ON {table} BEGIN SELECT RAISE(ABORT, 'planted reminder fault'); END;")).unwrap();
        assert!(store.delete_event(id).is_err());
        assert!(store.get(id).is_ok(), "failed reminder deletion had already removed its event");
        assert!(store.notice_for(id, d.starts_at).unwrap().is_some());
        store.conn.execute_batch("DROP TRIGGER fail_notice_delete;").unwrap();
        store.delete_event(id).unwrap();
        assert!(store.get(id).is_err());
        assert!(store.notice_for(id, d.starts_at).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn an_old_schedule_migrates_without_losing_rows_and_a_future_one_names_the_operator() {
        let (store, dir) = store("migration");
        let first = store.create(&Draft { title:"First retained row".into(), starts_at:1_900_000_000, duration_secs:600, repeat:"never".into(), ..Default::default() }).unwrap();
        let second = store.create(&Draft { title:"Second retained row".into(), starts_at:1_900_001_000, duration_secs:600, repeat:"never".into(), ..Default::default() }).unwrap();
        let before = store.all().unwrap();
        store.conn.execute_batch("DROP INDEX events_from_model; ALTER TABLE events DROP COLUMN call_id; ALTER TABLE events DROP COLUMN session_id; ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version = 1;").unwrap();
        drop(store);
        let opened = Schedule::at(&dir, crate::storage::perms::Policy::default()).unwrap();
        assert_eq!(opened.all().unwrap(), before);
        assert_eq!(opened.get(first).unwrap().title, "First retained row");
        assert_eq!(opened.get(second).unwrap().title, "Second retained row");
        assert_eq!(opened.conn.query_row("SELECT version FROM schema_version", [], |r| r.get::<_,i64>(0)).unwrap(), SCHEMA_VERSION, "the old schedule was not migrated");
        opened.conn.execute("UPDATE schema_version SET version = 99, min_reader = 99", []).unwrap();
        drop(opened);
        let why = Schedule::at(&dir, crate::storage::perms::Policy::default()).err().unwrap().to_string();
        assert!(why.contains("newer") && why.contains("operator") && why.contains("update Resolute"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_store_written_before_reminders_recorded_delivery_opens_and_reads_its_notices() {
        let (store, dir) = store("before-delivery");
        let id = store.create(&draft("Standup", "2026-10-05T09:00:00Z", 1)).unwrap();
        store.raise_notice(id, at("2026-10-05T09:00:00Z"), at("2026-10-05T08:30:00Z")).unwrap();
        drop(store);
        Connection::open(dir.join(super::super::stores::SCHEDULE_FILE))
            .unwrap()
            .execute_batch("ALTER TABLE reminder_notices DROP COLUMN delivered_at")
            .unwrap();
        let reopened = Schedule::at(&dir, super::super::perms::Policy::default());
        let notice = reopened.as_ref().ok().map(|again| again.notice_for(id, at("2026-10-05T09:00:00Z")));
        let _ = std::fs::remove_dir_all(&dir);
        let Some(Ok(Some(notice))) = notice else {
            panic!("a store from before delivery was recorded no longer reads its notices: {:?}", reopened.err());
        };
        assert_eq!(notice.delivered_at, None);
    }

    #[test]
    fn a_newer_schema_is_refused_and_the_store_is_left_as_it_stands() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-schedule-newer-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(super::super::stores::SCHEDULE_FILE);
        {
            let conn = Connection::open(&file).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_version (version INTEGER NOT NULL);
                 INSERT INTO schema_version (version) VALUES (99);
                 CREATE TABLE events (
                     id            INTEGER PRIMARY KEY,
                     title         TEXT NOT NULL,
                     starts_at     INTEGER NOT NULL,
                     duration_secs INTEGER NOT NULL,
                     created_at    INTEGER NOT NULL,
                     updated_at    INTEGER NOT NULL,
                 call_id       TEXT,
                 session_id    TEXT
                 );",
            )
            .unwrap();
        }
        let before = std::fs::read(&file).unwrap();

        let err = match Schedule::at(&dir, super::super::perms::Policy::default()) {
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

    pub(super) fn draft(title: &str, starts: &str, hours: i64) -> Draft {
        Draft {
            title: title.to_string(),
            starts_at: at(starts),
            duration_secs: hours * 3600,
            repeat: "never".to_string(),
            ..Draft::default()
        }
    }

    fn starts_in(store: &Schedule, from: &str, to: &str) -> Vec<String> {
        store
            .in_range(at(from), at(to))
            .unwrap()
            .iter()
            .map(|held| clock::iso8601(held.starts_at))
            .collect()
    }

    fn series(tag: &str, repeat: &str, starts: &str, zone: &str) -> (Schedule, std::path::PathBuf) {
        let (store, dir) = store(tag);
        store
            .create(&Draft {
                repeat: repeat.to_string(),
                zone: zone.to_string(),
                ..draft("Standup", starts, 1)
            })
            .unwrap();
        (store, dir)
    }

    #[test]
    fn a_daily_series_stays_at_its_wall_clock_time_when_its_zone_leaves_daylight_time() {
        let (store, dir) = series("dst-daily", "daily", "2026-10-30T15:00:00Z", "America/Denver");
        let held = starts_in(&store, "2026-10-30T00:00:00Z", "2026-11-04T00:00:00Z");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            held,
            [
                "2026-10-30T15:00:00Z",
                "2026-10-31T15:00:00Z",
                "2026-11-01T16:00:00Z",
                "2026-11-02T16:00:00Z",
                "2026-11-03T16:00:00Z",
            ],
            "a 09:00 Denver series did not stay at 09:00 local after the clocks went back"
        );
    }

    #[test]
    fn a_monthly_series_stays_at_its_wall_clock_time_when_its_zone_enters_daylight_time() {
        let (store, dir) = series("dst-monthly", "monthly", "2027-02-20T16:00:00Z", "America/Denver");
        let held = starts_in(&store, "2027-02-01T00:00:00Z", "2027-04-30T00:00:00Z");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            held,
            ["2027-02-20T16:00:00Z", "2027-03-20T15:00:00Z", "2027-04-20T15:00:00Z"],
            "a 09:00 Denver monthly series did not stay at 09:00 local after the clocks went forward"
        );
    }

    #[test]
    fn control_a_series_kept_in_utc_does_not_move() {
        let (store, dir) = series("dst-utc", "weekly", "2026-10-26T15:00:00Z", "UTC");
        let held = starts_in(&store, "2026-10-26T00:00:00Z", "2026-11-10T00:00:00Z");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(held, ["2026-10-26T15:00:00Z", "2026-11-02T15:00:00Z", "2026-11-09T15:00:00Z"]);
    }

    #[test]
    fn a_zone_this_build_does_not_know_is_refused() {
        let (store, dir) = store("dst-unknown");
        let refused = store.create(&Draft { zone: "Mars/Olympus".to_string(), ..draft("Standup", "2026-10-30T15:00:00Z", 1) });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.is_err_and(|err| err.to_string().contains("Mars/Olympus")));
    }

    #[test]
    fn an_event_round_trips() {
        let (store, dir) = store("roundtrip");
        let id = store
            .create(&draft("Standup", "2026-09-03T15:30:00Z", 1))
            .unwrap();
        let got = store.get(id).unwrap();
        assert_eq!(got.title, "Standup");
        assert_eq!(got.starts_at, at("2026-09-03T15:30:00Z"));
        assert_eq!(got.duration_secs, 3600);
        assert_eq!(got.repeat, "never");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_range_query_returns_structured_events_not_a_blob() {
        let (store, dir) = store("range");
        store
            .create(&draft("Standup", "2026-09-03T15:30:00Z", 1))
            .unwrap();
        store
            .create(&draft("Elsewhere", "2026-10-03T15:30:00Z", 1))
            .unwrap();

        let thursday = store
            .in_range(at("2026-09-03T00:00:00Z"), at("2026-09-04T00:00:00Z"))
            .unwrap();
        assert_eq!(thursday.len(), 1);
        assert_eq!(thursday[0].title, "Standup");
        assert_eq!(thursday[0].starts_iso(), "2026-09-03T15:30:00Z");
        assert_eq!(thursday[0].ends_iso(), "2026-09-03T16:30:00Z");
        assert!(!thursday[0].is_repeat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_event_overlapping_the_window_edge_is_returned() {
        let (store, dir) = store("overlap");
        store
            .create(&draft("Long", "2026-09-02T23:00:00Z", 4))
            .unwrap();
        let next_day = store
            .in_range(at("2026-09-03T00:00:00Z"), at("2026-09-04T00:00:00Z"))
            .unwrap();
        assert_eq!(next_day.len(), 1, "an overlapping event was dropped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_event_ending_exactly_at_the_window_start_is_not_returned() {
        let (store, dir) = store("edge");
        store
            .create(&draft("Ends at midnight", "2026-09-02T23:00:00Z", 1))
            .unwrap();
        let next_day = store
            .in_range(at("2026-09-03T00:00:00Z"), at("2026-09-04T00:00:00Z"))
            .unwrap();
        assert!(next_day.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_weekly_event_appears_once_a_week_in_the_window() {
        let (store, dir) = store("weekly");
        let mut d = draft("Standup", "2026-09-03T15:30:00Z", 1);
        d.repeat = "weekly".to_string();
        store.create(&d).unwrap();

        let month = store
            .in_range(at("2026-09-01T00:00:00Z"), at("2026-10-01T00:00:00Z"))
            .unwrap();
        assert_eq!(month.len(), 4);
        for pair in month.windows(2) {
            assert_eq!(pair[1].starts_at - pair[0].starts_at, 7 * DAY);
        }
        assert!(!month[0].is_repeat);
        assert!(month[1].is_repeat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repeating_event_is_found_in_a_window_long_after_it_was_created() {
        let (store, dir) = store("far-future");
        let mut d = draft("Standup", "2026-09-03T15:30:00Z", 1);
        d.repeat = "weekly".to_string();
        store.create(&d).unwrap();
        let later = store
            .in_range(at("2027-06-03T00:00:00Z"), at("2027-06-10T00:00:00Z"))
            .unwrap();
        assert_eq!(later.len(), 1);
        assert!(later[0].is_repeat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repeating_event_never_appears_before_its_first_occurrence() {
        let (store, dir) = store("before");
        let mut d = draft("Standup", "2026-09-03T15:30:00Z", 1);
        d.repeat = "daily".to_string();
        store.create(&d).unwrap();
        let earlier = store
            .in_range(at("2026-08-01T00:00:00Z"), at("2026-09-01T00:00:00Z"))
            .unwrap();
        assert!(earlier.is_empty(), "{earlier:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_monthly_event_on_the_31st_skips_the_months_that_have_no_31st() {
        let (store, dir) = store("monthly-31");
        let mut d = draft("Rent", "2026-01-31T09:00:00Z", 1);
        d.repeat = "monthly".to_string();
        store.create(&d).unwrap();

        let february = store
            .in_range(at("2026-02-01T00:00:00Z"), at("2026-03-01T00:00:00Z"))
            .unwrap();
        assert!(february.is_empty(), "February grew a 31st: {february:?}");

        let march = store
            .in_range(at("2026-03-01T00:00:00Z"), at("2026-04-01T00:00:00Z"))
            .unwrap();
        assert_eq!(march.len(), 1);
        assert_eq!(march[0].starts_iso(), "2026-03-31T09:00:00Z");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_yearly_event_on_february_29th_only_lands_on_leap_years() {
        let (store, dir) = store("leap");
        let mut d = draft("Leap day", "2028-02-29T09:00:00Z", 1);
        d.repeat = "yearly".to_string();
        store.create(&d).unwrap();

        assert!(
            store
                .in_range(at("2029-01-01T00:00:00Z"), at("2030-01-01T00:00:00Z"))
                .unwrap()
                .is_empty()
        );
        let leap = store
            .in_range(at("2032-01-01T00:00:00Z"), at("2033-01-01T00:00:00Z"))
            .unwrap();
        assert_eq!(leap.len(), 1);
        assert_eq!(leap[0].starts_iso(), "2032-02-29T09:00:00Z");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_monthly_event_crosses_the_year_boundary() {
        let (store, dir) = store("year-cross");
        let mut d = draft("Invoice", "2026-11-15T09:00:00Z", 1);
        d.repeat = "monthly".to_string();
        store.create(&d).unwrap();
        let january = store
            .in_range(at("2027-01-01T00:00:00Z"), at("2027-02-01T00:00:00Z"))
            .unwrap();
        assert_eq!(january.len(), 1);
        assert_eq!(january[0].starts_iso(), "2027-01-15T09:00:00Z");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_day_in_a_named_zone_is_as_long_as_its_clock_change_makes_it() {
        let (store, dir) = store("day-zone");
        store.create(&Draft { duration_secs: 1800, ..draft("Late call", "2026-11-02T06:15:00Z", 0) }).unwrap();
        let denver = jiff::tz::TimeZone::get("America/Denver").unwrap();
        assert_eq!(store.on_day_in(at("2026-11-01T12:00:00Z"), &denver).unwrap().len(), 1, "23:15 on the day the clocks go back fell off its 25-hour day");
        assert!(store.on_day_in(at("2026-11-02T12:00:00Z"), &denver).unwrap().is_empty());
        assert!(store.on_day(at("2026-11-01T12:00:00Z"), -6 * 3600).unwrap().is_empty(), "control: a fixed offset draws a 24-hour day");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_day_query_is_the_range_query_with_a_days_width() {
        let (store, dir) = store("day");
        store
            .create(&draft("Standup", "2026-09-03T15:30:00Z", 1))
            .unwrap();
        assert_eq!(store.on_day(at("2026-09-03T11:11:11Z"), 0).unwrap().len(), 1);
        assert!(store.on_day(at("2026-09-04T11:11:11Z"), 0).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_next_events_after_a_moment_come_back_in_order() {
        let (store, dir) = store("next");
        store
            .create(&draft("Second", "2026-09-04T09:00:00Z", 1))
            .unwrap();
        store
            .create(&draft("First", "2026-09-03T09:00:00Z", 1))
            .unwrap();
        let next = store.next_after(at("2026-09-01T00:00:00Z"), 2).unwrap();
        assert_eq!(
            next.iter().map(|o| o.title.clone()).collect::<Vec<_>>(),
            vec!["First".to_string(), "Second".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reminder_fires_its_lead_time_before_the_event() {
        let (store, dir) = store("reminder");
        let mut d = draft("Dentist", "2026-09-03T15:30:00Z", 1);
        d.reminder_secs = Some(30 * 60);
        store.create(&d).unwrap();

        let due = store
            .reminders_between(at("2026-09-03T14:00:00Z"), at("2026-09-03T15:30:00Z"))
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(clock::iso8601(due[0].fires_at), "2026-09-03T15:00:00Z");
        assert_eq!(due[0].starts_at, at("2026-09-03T15:30:00Z"));

        assert!(
            store
                .reminders_between(at("2026-09-03T15:05:00Z"), at("2026-09-03T15:30:00Z"))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_event_with_no_reminder_never_appears_in_the_reminder_sweep() {
        let (store, dir) = store("no-reminder");
        store
            .create(&draft("Quiet", "2026-09-03T15:30:00Z", 1))
            .unwrap();
        assert!(
            store
                .reminders_between(at("2026-09-01T00:00:00Z"), at("2026-09-05T00:00:00Z"))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_backwards_range_is_refused_rather_than_returning_nothing() {
        let (store, dir) = store("backwards");
        assert!(
            store
                .in_range(at("2026-09-04T00:00:00Z"), at("2026-09-03T00:00:00Z"))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unbounded_range_is_refused_rather_than_expanding_for_ever() {
        let (store, dir) = store("unbounded");
        let mut d = draft("Daily", "2026-09-03T09:00:00Z", 1);
        d.repeat = "daily".to_string();
        store.create(&d).unwrap();
        assert!(store.in_range(0, i64::MAX / 2).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_negative_duration_is_refused_so_an_end_never_precedes_a_start() {
        let (store, dir) = store("negative");
        let mut d = draft("Backwards", "2026-09-03T09:00:00Z", 1);
        d.duration_secs = -3600;
        assert!(store.create(&d).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_occurrence_ends_at_or_after_it_starts() {
        let (store, dir) = store("ordering");
        let mut d = draft("Standup", "2026-09-03T15:30:00Z", 1);
        d.repeat = "daily".to_string();
        store.create(&d).unwrap();
        for occurrence in store
            .in_range(at("2026-09-01T00:00:00Z"), at("2026-09-30T00:00:00Z"))
            .unwrap()
        {
            assert!(occurrence.ends_at >= occurrence.starts_at);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_declared_repetitions_are_accepted() {
        let (store, dir) = store("repeat");
        for repeat in REPEATS {
            let mut d = draft(repeat.as_str(), "2026-09-03T09:00:00Z", 1);
            d.repeat = repeat.as_str().to_string();
            assert!(store.create(&d).is_ok(), "{repeat} was refused");
            assert!(!repeat.reading().is_empty());
        }
        let mut bad = draft("Fortnightly", "2026-09-03T09:00:00Z", 1);
        bad.repeat = "fortnightly".to_string();
        assert!(store.create(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_cron_expression_appears_anywhere_in_this_store() {
        let source = include_str!("schedule.rs");
        let shipping = crate::reachability::strip_test_blocks(source);
        for word in ["cron", "expression", "* * * *"] {
            assert!(
                !shipping.to_lowercase().contains(word),
                "the calendar speaks cron: {word}"
            );
        }
    }

    #[test]
    fn an_all_day_event_survives_the_round_trip_as_one() {
        let (store, dir) = store("all-day");
        let mut d = draft("Holiday", "2026-09-03T00:00:00Z", 24);
        d.all_day = true;
        let id = store.create(&d).unwrap();
        assert!(store.get(id).unwrap().all_day);
        assert!(store.on_day(at("2026-09-03T12:00:00Z"), 0).unwrap()[0].all_day);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_an_event_removes_every_occurrence_of_it() {
        let (store, dir) = store("delete");
        let mut d = draft("Standup", "2026-09-03T15:30:00Z", 1);
        d.repeat = "weekly".to_string();
        let id = store.create(&d).unwrap();
        assert!(
            !store
                .in_range(at("2026-09-01T00:00:00Z"), at("2026-10-01T00:00:00Z"))
                .unwrap()
                .is_empty()
        );
        store.delete_event(id).unwrap();
        assert!(
            store
                .in_range(at("2026-09-01T00:00:00Z"), at("2026-10-01T00:00:00Z"))
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_the_start_of_an_event_moves_every_later_occurrence() {
        let (store, dir) = store("move");
        let mut d = draft("Standup", "2026-09-03T15:30:00Z", 1);
        d.repeat = "weekly".to_string();
        let id = store.create(&d).unwrap();
        d.starts_at = at("2026-09-03T13:30:00Z");
        store.update(id, &d).unwrap();
        let week = store
            .in_range(at("2026-09-10T00:00:00Z"), at("2026-09-11T00:00:00Z"))
            .unwrap();
        assert_eq!(week[0].starts_iso(), "2026-09-10T13:30:00Z");
        assert_eq!(week[0].ends_iso(), "2026-09-10T14:30:00Z");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_survives_being_closed_and_reopened() {
        let (store, dir) = store("reopen");
        store
            .create(&draft("Kept", "2026-09-03T15:30:00Z", 1))
            .unwrap();
        drop(store);
        let again = Schedule::at(&dir, super::super::perms::Policy::default()).unwrap();
        assert_eq!(again.all().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod reminder_notice_tests {
    use super::tests::{at, draft, store};
    use super::*;

    fn reminded(title: &str, starts: &str, lead: i64) -> Draft {
        Draft {
            reminder_secs: Some(lead),
            ..draft(title, starts, 1)
        }
    }

    #[test]
    fn a_reminder_comes_due_once_and_a_closed_one_does_not_come_back() {
        let (store, dir) = store("notice-due");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 1800))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        let fires = occurrence - 1800;

        let due = store.reminders_due(fires, fires - 60).unwrap();
        assert_eq!(due.len(), 1, "the reminder did not come due: {due:?}");
        assert_eq!(due[0].event_id, id);
        assert_eq!(due[0].starts_at, occurrence);

        store.raise_notice(id, occurrence, fires).unwrap();
        store
            .close_notice(id, occurrence, NoticeState::Confirmed, fires + 5)
            .unwrap();
        assert!(
            store
                .reminders_due(fires + 600, fires - 60)
                .unwrap()
                .is_empty(),
            "a reminder the operator answered came due again"
        );

        let held = store.notice_for(id, occurrence).unwrap().expect("the notice");
        assert_eq!(held.state, NoticeState::Confirmed);
        assert_eq!(held.decided_at, Some(fires + 5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_snoozed_reminder_comes_due_again_at_the_shorter_rung_and_not_before() {
        let (store, dir) = store("notice-snooze");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", DAY))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        let fires = occurrence - DAY;

        store.raise_notice(id, occurrence, fires).unwrap();
        let shorter = shorter_lead(DAY).expect("a day steps down");
        assert_eq!(shorter, 2 * 3600, "the ladder does not step one rung");
        store
            .snooze_notice(id, occurrence, occurrence - shorter)
            .unwrap();

        assert!(
            store
                .reminders_due(occurrence - shorter - 1, fires)
                .unwrap()
                .is_empty(),
            "a snoozed reminder came due before the rung it was moved to"
        );
        let again = store.reminders_due(occurrence - shorter, fires).unwrap();
        assert_eq!(again.len(), 1, "the snoozed reminder never came back");
        assert_eq!(again[0].fires_at, occurrence - shorter);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ladder_steps_down_one_rung_and_stops_at_the_shortest() {
        assert_eq!(shorter_lead(DAY), Some(2 * 3600));
        assert_eq!(shorter_lead(2 * 3600), Some(3600));
        assert_eq!(shorter_lead(3600), Some(1800));
        assert_eq!(shorter_lead(1800), Some(900));
        assert_eq!(shorter_lead(900), Some(600));
        assert_eq!(shorter_lead(600), Some(300));
        assert_eq!(
            shorter_lead(300),
            None,
            "the shortest rung offers a shorter one, so Snooze there moves a \
             reminder to a time that is not on the ladder the control offers"
        );
        assert_eq!(
            shorter_lead(7 * DAY),
            Some(DAY),
            "a lead above the ladder \
             steps onto its top rung rather than off the end"
        );
    }

    #[test]
    fn a_state_that_does_not_close_a_notice_is_refused_rather_than_written() {
        let (store, dir) = store("notice-open");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 300))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        store
            .raise_notice(id, occurrence, occurrence - 300)
            .unwrap();

        let refused = store
            .close_notice(id, occurrence, NoticeState::Raised, occurrence)
            .expect_err("closing a notice as open is refused");
        assert!(
            format!("{refused}").contains("does not close"),
            "the refusal does not say why: {refused}"
        );
        assert_eq!(
            store.notice_for(id, occurrence).unwrap().unwrap().state,
            NoticeState::Raised
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_answered_reminder_is_not_reopened_by_the_sweep_raising_it_again() {
        let (store, dir) = store("notice-reraise");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 300))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        store
            .raise_notice(id, occurrence, occurrence - 300)
            .unwrap();
        store
            .close_notice(id, occurrence, NoticeState::Confirmed, occurrence)
            .unwrap();

        store
            .raise_notice(id, occurrence, occurrence - 300)
            .unwrap();
        let held = store.notice_for(id, occurrence).unwrap().expect("the notice");
        assert_eq!(
            held.state,
            NoticeState::Confirmed,
            "raising a notice again reopened one the operator had answered, so a \
             reminder they closed comes back"
        );
        assert_eq!(held.decided_at, Some(occurrence));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_an_event_takes_its_notices_with_it() {
        let (store, dir) = store("notice-orphan");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 300))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        store
            .raise_notice(id, occurrence, occurrence - 300)
            .unwrap();
        store.delete_event(id).unwrap();

        assert!(
            store.notice_for(id, occurrence).unwrap().is_none(),
            "the notice outlived the event it belongs to, so the store keeps a row \
             about an occurrence nothing can name"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reminder_overdue_before_the_window_still_comes_due() {
        let (store, dir) = store("notice-overdue");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 300))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        let fires = occurrence - 300;
        store.raise_notice(id, occurrence, fires).unwrap();

        let due = store
            .reminders_due(occurrence - 60, occurrence - 100)
            .unwrap();
        assert_eq!(
            due.len(),
            1,
            "a reminder nobody answered fell out of the sweep window, so it is owed \
             for ever and never shown: {due:?}"
        );
        assert_eq!(due[0].fires_at, fires);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raising_a_notice_again_leaves_a_snoozed_one_where_the_operator_moved_it() {
        let (store, dir) = store("notice-resnooze");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", DAY))
            .unwrap();
        let occurrence = at("2026-09-03T15:30:00Z");
        let fires = occurrence - DAY;
        store.raise_notice(id, occurrence, fires).unwrap();
        let moved = occurrence - shorter_lead(DAY).unwrap();
        store.snooze_notice(id, occurrence, moved).unwrap();

        store.raise_notice(id, occurrence, fires).unwrap();
        let held = store.notice_for(id, occurrence).unwrap().expect("the notice");
        assert_eq!(
            held.fires_at, moved,
            "the sweep pulled a snoozed reminder back to the time the operator \
             moved it away from"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_notice_against_a_time_the_event_never_starts_does_not_come_due() {
        let (store, dir) = store("notice-phantom");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 300))
            .unwrap();
        let phantom = at("2026-09-03T15:30:00Z") + 7;
        store.raise_notice(id, phantom, phantom - 300).unwrap();

        let due = store.reminders_due(phantom, phantom - 600).unwrap();
        assert!(
            due.iter().all(|held| held.starts_at != phantom),
            "a reminder came due for a time the event does not start: {due:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_an_event_clears_the_notice_still_open_against_it() {
        let (store, dir) = store("notice-edit");
        let id = store
            .create(&reminded("Standup", "2026-09-03T15:30:00Z", 300))
            .unwrap();
        let first = at("2026-09-03T15:30:00Z");
        let second = at("2026-09-04T15:30:00Z");
        store.raise_notice(id, first, first - 300).unwrap();
        store.raise_notice(id, second, second - 300).unwrap();
        store
            .close_notice(id, first, NoticeState::Confirmed, first)
            .unwrap();

        store
            .update(id, &reminded("Standup", "2026-09-05T15:30:00Z", 300))
            .unwrap();

        assert!(
            store.notice_for(id, second).unwrap().is_none(),
            "an open notice survived the event moving, so it fires against a time \
             the event no longer starts"
        );
        assert_eq!(
            store.notice_for(id, first).unwrap().unwrap().state,
            NoticeState::Confirmed,
            "editing an event threw away the answer the operator had already given"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_occurrence_of_a_repeating_event_carries_its_own_notice() {
        let (store, dir) = store("notice-repeat");
        let id = store
            .create(&Draft {
                repeat: "daily".to_string(),
                ..reminded("Standup", "2026-09-03T15:30:00Z", 300)
            })
            .unwrap();
        let first = at("2026-09-03T15:30:00Z");
        let second = at("2026-09-04T15:30:00Z");

        store.raise_notice(id, first, first - 300).unwrap();
        store
            .close_notice(id, first, NoticeState::Ignored, first)
            .unwrap();

        assert_eq!(
            store.notice_for(id, first).unwrap().unwrap().state,
            NoticeState::Ignored
        );
        assert!(
            store.notice_for(id, second).unwrap().is_none(),
            "answering one occurrence answered another, so a daily reminder is \
             silenced by the first time it is seen"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod durable_values {
    use super::*;
    use crate::storage::perms::Policy;

    #[test]
    fn a_deleted_event_id_is_not_given_out_after_reopening() {
        let (store, root) = tests::store("retained-event-id");
        let first = store.create(&tests::draft("First", "2026-10-05T06:00:00Z", 1)).unwrap();
        store.conn.execute_batch("DROP TRIGGER IF EXISTS events_keep_identity; DROP TABLE IF EXISTS id_sequences; ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version=2;").unwrap();
        drop(store);
        let store=Schedule::at(&root,Policy::default()).unwrap();
        assert_eq!(store.get(first).unwrap().id,first,"migration lost the existing event");
        store.delete_event(first).unwrap();
        drop(store);
        let reopened = Schedule::at(&root, Policy::default()).unwrap();
        let second = reopened.create(&tests::draft("Second", "2026-10-05T07:00:00Z", 1)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(second > first, "a restarted store reused a deleted event id");
    }

}

#[cfg(test)]
mod window_work {
    use super::*;

    fn populated_calendar(tag: &str) -> (Schedule, std::path::PathBuf, i64) {
        let (store, root) = super::tests::store(tag);
        let now = now_secs();
        store.conn.execute_batch("BEGIN").unwrap();
        store.conn.execute("WITH RECURSIVE numbered(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbered WHERE n < 50000) INSERT INTO events (title, starts_at, duration_secs, reminder_secs, created_at, updated_at, zone) SELECT 'Old appointment', ?1 + n, 600, 300, 0, 0, 'UTC' FROM numbered", [now - 10 * 366 * DAY]).unwrap();
        store.conn.execute_batch("COMMIT").unwrap();
        store.create(&Draft { title: "Due appointment".into(), starts_at: now + 10, duration_secs: 600, repeat: "never".into(), reminder_secs: Some(30), zone: "UTC".into(), ..Draft::default() }).unwrap();
        store.create(&Draft { title: "Future appointment".into(), starts_at: now + 400 * DAY, duration_secs: 600, repeat: "never".into(), reminder_secs: Some(30), zone: "UTC".into(), ..Draft::default() }).unwrap();
        (store, root, now)
    }

    #[test]
    fn a_reminder_tick_reads_only_the_window_candidates() {
        let (store, root, now) = populated_calendar("reminder-window-rows");
        ROWS_READ.with(|count| count.set(0));
        let due = store.reminders_due(now, now - 60).unwrap();
        assert_eq!(due.len(), 1);
        let read = ROWS_READ.with(|count| count.get());
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(read, 1, "a tick materialized {read} event rows instead of its one due candidate");
    }

    #[test]
    fn a_calendar_window_does_not_read_the_other_events_for_versions() {
        let (store, root, now) = populated_calendar("calendar-window-rows");
        let config = crate::config::from_str_for_test(&format!("[stores]\nschedule={}\n", serde_json::to_string(root.to_str().unwrap()).unwrap()));
        let roots = crate::storage::stores::Roots::resolve(&crate::storage::Layout::at(root.join("home")), &config);
        let args = serde_json::json!({"from": now, "to": now + DAY});
        let call = crate::daemon::stores::Call { store: crate::storage::stores::Store::Schedule, action: "between", args: args.as_object().unwrap() };
        ROWS_READ.with(|count| count.set(0));
        let held = crate::daemon::stores::dispatch(&roots, crate::storage::perms::Policy::default(), &call).unwrap();
        assert_eq!(held["occurrences"].as_array().unwrap().len(), 1);
        let read = ROWS_READ.with(|count| count.get());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        assert!(read <= 2, "a calendar window materialized {read} event rows");
    }

    #[test]
    fn a_stored_long_event_appears_in_the_window_it_overlaps() {
        let (store, root) = super::tests::store("long-calendar-overlap");
        let now = now_secs();
        let start = now - 400 * DAY;
        let duration = 2 * MAX_EVENT_DURATION;
        store.conn.execute("INSERT INTO events (title, starts_at, duration_secs, created_at, updated_at, zone) VALUES ('Extended appointment', ?1, ?2, 0, 0, 'UTC')", rusqlite::params![start, duration]).unwrap();
        let id = store.conn.last_insert_rowid();
        drop(store);
        let store = Schedule::at(&root, crate::storage::perms::Policy::default()).unwrap();
        let config = crate::config::from_str_for_test(&format!("[stores]\nschedule={}\n", serde_json::to_string(root.to_str().unwrap()).unwrap()));
        let roots = crate::storage::stores::Roots::resolve(&crate::storage::Layout::at(root.join("home")), &config);
        let mut answers = Vec::new();
        for from in [now, start + MAX_EVENT_DURATION, start + DAY] {
            let args = serde_json::json!({"from": from, "to": from + DAY});
            let call = crate::daemon::stores::Call { store: crate::storage::stores::Store::Schedule, action: "between", args: args.as_object().unwrap() };
            let answer = crate::daemon::stores::dispatch(&roots, crate::storage::perms::Policy::default(), &call).unwrap();
            answers.push(answer);
        }
        let found = store.in_range(now, now + DAY).unwrap();
        let before = store.in_range(start - 2 * DAY, start - DAY).unwrap();
        let after = store.in_range(start + duration + DAY, start + duration + 2 * DAY).unwrap();
        let retained = store.get(id).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        for answer in answers {
            assert_eq!(answer["occurrences"].as_array().unwrap().len(), 1, "between omitted or duplicated the stored long event in an overlapping calendar window");
        }
        assert_eq!(found.len(), 1, "the stored long event disappeared from an overlapping calendar window");
        assert_eq!(found[0].event_id, id);
        assert_eq!(found[0].starts_at, start);
        assert_eq!(found[0].duration_secs, duration);
        assert_eq!(retained.duration_secs, duration);
        assert!(before.is_empty() && after.is_empty(), "the long event escaped its overlap bounds");
    }

    fn assert_distant_series(repeat: &str, start: i64, now: i64) {
        let event = Event { id: 1, title: "Repeating appointment".into(), starts_at: start, duration_secs: 600, repeat: repeat.into(), zone: "UTC".into(), ..Event::default() };
        EXPANSION_STEPS.with(|count| count.set(0));
        let mut found = Vec::new();
        expand_into(&event, now, now + DAY, &mut found).unwrap();
        assert_eq!(found.len(), 1, "the distant {repeat} series lost its current occurrence");
        assert_eq!(found[0].starts_at, now);
        let steps = EXPANSION_STEPS.with(|count| count.get());
        assert!(steps <= 6, "the {repeat} series walked {steps} steps from its origin");
    }

    fn noon(year: i16, month: i8, day: i8) -> i64 {
        jiff::civil::date(year, month, day).at(12, 0, 0, 0).to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp().as_second()
    }

    #[test]
    fn a_distant_monthly_series_jumps_to_its_calendar_window() {
        let year = jiff::Zoned::now().year();
        assert_distant_series("monthly", noon(year - 600, 1, 31), noon(year + 600, 1, 31));
    }

    #[test]
    fn a_distant_yearly_series_jumps_over_non_leap_years() {
        let leap_year = jiff::Zoned::now().year().div_euclid(400) * 400;
        assert_distant_series("yearly", noon(leap_year - 400, 2, 29), noon(leap_year + 6000, 2, 29));
    }
}
