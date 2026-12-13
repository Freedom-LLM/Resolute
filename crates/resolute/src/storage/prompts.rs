use rusqlite::Connection;

pub const FILE: &str = super::stores::PROMPTS_FILE;

pub const SCHEMA_VERSION: i64 = 2;

pub const NAME_CAP: usize = 24;
pub const DESCRIPTION_CAP: usize = 120;
pub const FAVORITE_CAP: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    pub id: i64,
    pub name: String,
    pub category: String,
    pub description: String,
    pub icon: String,
    pub body: String,
    pub color: String,
    pub favorite: bool,
    pub uses: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub category: String,
    pub description: String,
    pub icon: String,
    pub body: String,
    pub color: String,
    pub favorite: bool,
}

impl Draft {
    fn write_bytes(&self) -> usize {
        [&self.name, &self.category, &self.description, &self.icon, &self.body, &self.color]
            .into_iter().fold(0usize, |bytes, text| bytes.saturating_add(text.len()))
    }

    pub fn bare(name: &str, category: &str, body: &str) -> Draft {
        Draft {
            name: name.to_string(),
            category: category.to_string(),
            body: body.to_string(),
            ..Draft::default()
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Sqlite(String),
    SchemaTooNew { found: i64 },
    NotFound { id: i64 },
    ChangedSinceRead { name: String },
    Invalid(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sqlite(err) => write!(f, "prompt library: {err}"),
            Error::SchemaTooNew { found } => write!(
                f,
                "{}",
                crate::update::compat::Store::PromptLibrary
                    .too_new_message(*found as u32, SCHEMA_VERSION as u32)
            ),
            Error::NotFound { id } => write!(f, "No prompt with id {id}."),
            Error::ChangedSinceRead { name } => write!(f, "The prompt `{name}` was changed somewhere else after it was read here, so saving would replace that change. Nothing was saved. Read it again to see the other change, then make yours."),
            Error::Invalid(why) => write!(f, "{why}"),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Error {
        Error::Sqlite(err.to_string())
    }
}

pub struct Library {
    conn: Connection,
    path: std::path::PathBuf,
    redactor: std::cell::OnceCell<crate::sandbox::redaction::Redactor>,
}

impl Library {
    pub fn open(
        layout: &crate::storage::Layout,
        policy: crate::storage::perms::Policy,
    ) -> Result<Library, Error> {
        let path = layout.prompts_db();
        refuse_misplaced(&layout.prompts_db_at_home_root(), &path)?;
        Library::open_at(&path, policy)
    }

    pub fn check_library_location(layout: &crate::storage::Layout, kept_at: &std::path::Path) -> Result<(), Error> {
        if kept_at.join(FILE) != layout.prompts_db() {
            return Ok(());
        }
        refuse_misplaced(&layout.prompts_db_at_home_root(), &layout.prompts_db())
    }

    pub fn open_where_kept(
        layout: &crate::storage::Layout,
        config: &crate::config::Config,
        policy: crate::storage::perms::Policy,
    ) -> Result<Library, Error> {
        let kept = crate::storage::stores::Roots::resolve(layout, config)
            .get(crate::storage::stores::Store::Prompts)
            .join(FILE);
        let mut library = if kept == layout.prompts_db() {
            Library::open(layout, policy)?
        } else {
            Library::open_at(&kept, policy)?
        };
        library.redactor = std::cell::OnceCell::from(crate::sandbox::redaction::from_config(Some(config)));
        Ok(library)
    }

    pub fn open_at(
        path: &std::path::Path,
        policy: crate::storage::perms::Policy,
    ) -> Result<Library, Error> {
        let disk_path = std::path::absolute(path).map_err(|error| Error::Sqlite(format!("The prompt library path cannot be resolved: {error}. The operator must restore the working directory and retry.")))?;
        let _reserve = crate::sandbox::disk::reserve_write(&disk_path, 64 * 1024, None).map_err(|err| Error::Sqlite(err.to_string()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::Sqlite(e.to_string()))?;
        }
        crate::storage::perms::prepare_database(path, policy)
            .map_err(|err| Error::Sqlite(err.to_string()))?;
        let _initialization = super::stores::initialization_lock(path)?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        admit_recorded_schema(&conn, path)?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        conn.execute_batch("BEGIN IMMEDIATE")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS prompts (
                 id          INTEGER PRIMARY KEY,
                 name        TEXT NOT NULL,
                 category    TEXT NOT NULL,
                 body        TEXT NOT NULL,
                 created_at  INTEGER NOT NULL,
                 updated_at  INTEGER NOT NULL,
                 description TEXT NOT NULL DEFAULT '',
                 icon        TEXT NOT NULL DEFAULT '',
                 color       TEXT NOT NULL DEFAULT '',
                 favorite    INTEGER NOT NULL DEFAULT 0,
                 uses        INTEGER NOT NULL DEFAULT 0
             );",
        )?;
        for (column, definition) in [("description", "TEXT NOT NULL DEFAULT ''"), ("icon", "TEXT NOT NULL DEFAULT ''"), ("color", "TEXT NOT NULL DEFAULT ''"), ("favorite", "INTEGER NOT NULL DEFAULT 0"), ("uses", "INTEGER NOT NULL DEFAULT 0")] {
            let columns = conn.prepare("PRAGMA table_info(prompts)")?.query_map([], |row| row.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if !columns.iter().any(|name| name == column) { conn.execute_batch(&format!("ALTER TABLE prompts ADD COLUMN {column} {definition}"))?; }
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS id_sequences (name TEXT PRIMARY KEY, last INTEGER NOT NULL CHECK(last >= 0));
             INSERT INTO id_sequences (name, last) VALUES ('prompts', (SELECT COALESCE(MAX(id), 0) FROM prompts))
                 ON CONFLICT(name) DO UPDATE SET last = MAX(last, excluded.last);
             CREATE TRIGGER IF NOT EXISTS prompts_keep_identity AFTER INSERT ON prompts
                 BEGIN UPDATE id_sequences SET last = MAX(last, NEW.id) WHERE name = 'prompts'; END;",
        )?;
        super::stores::record_schema_compatibility(&conn, SCHEMA_VERSION, 2)?;
        conn.execute_batch("COMMIT")?;
        Ok(Library { conn, path: disk_path, redactor: std::cell::OnceCell::new() })
    }

    pub fn list_categories(&self) -> Result<Vec<String>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT category FROM prompts WHERE category <> '' ORDER BY category",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn category_counts(&self) -> Result<Vec<(String, i64)>, Error> {
        let mut stmt = self.conn.prepare(
            "SELECT category, COUNT(*) FROM prompts WHERE category <> '' \
             GROUP BY category ORDER BY category",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_prompts(&self, category: &str) -> Result<Vec<Prompt>, Error> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SELECT} WHERE category = ?1 ORDER BY name"))?;
        let rows = stmt.query_map([category], row_to_prompt)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_prompt(&self, id: i64) -> Result<Prompt, Error> {
        self.conn
            .query_row(&format!("{SELECT} WHERE id = ?1"), [id], row_to_prompt)
            .map_err(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Error::NotFound { id },
                other => Error::Sqlite(other.to_string()),
            })
    }

    pub fn create_prompt(&self, name: &str, category: &str, body: &str) -> Result<i64, Error> {
        self.create(&Draft::bare(name, category, body))
    }

    fn reserve_write(&self, bytes: usize) -> Result<crate::sandbox::disk::WriteLease, Error> {
        crate::sandbox::disk::reserve_write(&self.path, (bytes as u64).saturating_add(64 * 1024), None)
            .map_err(|err| Error::Sqlite(err.to_string()))
    }

    fn in_one_prompt_write<T>(&self, bytes: usize, work: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        let _reserve = self.reserve_write(bytes)?;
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
        self.in_one_prompt_write(draft.write_bytes(), || self.create_prompt_checked(draft))
    }

    fn create_prompt_checked(&self, draft: &Draft) -> Result<i64, Error> {
        let clean = self.check_draft(draft, None)?;
        let now = now_secs();
        self.conn.execute(
            "INSERT INTO prompts
             (id, name, category, body, description, icon, color, favorite, uses, created_at, updated_at)
             VALUES ((SELECT last + 1 FROM id_sequences WHERE name = 'prompts'), ?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?8)",
            rusqlite::params![
                clean.name,
                clean.category,
                clean.body,
                clean.description,
                clean.icon,
                clean.color,
                i64::from(clean.favorite),
                now,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_prompt_since(
        &self,
        id: i64,
        updated_at: i64,
        name: Option<&str>,
        body: Option<&str>,
    ) -> Result<Prompt, Error> {
        self.update_prompt_from_read(id, updated_at, name, body)
    }

    fn update_prompt_from_read(
        &self,
        id: i64,
        updated_at: i64,
        name: Option<&str>,
        body: Option<&str>,
    ) -> Result<Prompt, Error> {
        self.in_one_prompt_write(name.map_or(0, str::len).saturating_add(body.map_or(0, str::len)), || {
            let existing = self.get_prompt(id)?;
            if updated_at != existing.updated_at {
                return Err(Error::ChangedSinceRead { name: existing.name });
            }
            let draft = Draft {
                name: name.unwrap_or(&existing.name).to_string(),
                body: body.unwrap_or(&existing.body).to_string(),
                category: existing.category.clone(),
                description: existing.description.clone(),
                icon: existing.icon.clone(),
                color: existing.color.clone(),
                favorite: existing.favorite,
            };
            self.update_prompt_checked(id, &draft)
        })
    }

    pub fn update(&self, id: i64, draft: &Draft) -> Result<Prompt, Error> {
        self.in_one_prompt_write(draft.write_bytes(), || self.update_prompt_checked(id, draft))
    }

    fn update_prompt_checked(&self, id: i64, draft: &Draft) -> Result<Prompt, Error> {
        self.get_prompt(id)?;
        let clean = self.check_draft(draft, Some(id))?;
        self.conn.execute(
            "UPDATE prompts SET name = ?2, category = ?3, body = ?4, description = ?5, \
             icon = ?6, color = ?7, favorite = ?8, updated_at = max(?9, updated_at + 1) WHERE id = ?1",
            rusqlite::params![
                id,
                clean.name,
                clean.category,
                clean.body,
                clean.description,
                clean.icon,
                clean.color,
                i64::from(clean.favorite),
                now_secs(),
            ],
        )?;
        self.get_prompt(id)
    }

    pub fn set_favorite(&self, id: i64, favorite: bool) -> Result<Prompt, Error> {
        let _reserve = self.reserve_write(0)?;
        self.get_prompt(id)?;
        self.conn.execute(
            "UPDATE prompts SET favorite = ?2, updated_at = max(?3, updated_at + 1) WHERE id = ?1",
            rusqlite::params![id, i64::from(favorite), now_secs()],
        )?;
        self.get_prompt(id)
    }

    pub fn record_use(&self, id: i64) -> Result<Prompt, Error> {
        let _reserve = self.reserve_write(0)?;
        self.get_prompt(id)?;
        self.conn
            .execute("UPDATE prompts SET uses = uses + 1 WHERE id = ?1", [id])?;
        self.get_prompt(id)
    }

    pub fn delete_prompt_since(&self, id: i64, updated_at: i64) -> Result<(), Error> {
        self.in_one_prompt_write(0, || {
            let now = self.get_prompt(id)?;
            if now.updated_at != updated_at {
                return Err(Error::Invalid(format!("The prompt `{}` was changed after it was read here. Nothing was deleted. Read it again to see what is there now.", now.name)));
            }
            self.delete_prompt(id)
        })
    }

    pub fn delete_prompt(&self, id: i64) -> Result<(), Error> {
        let _reserve = self.reserve_write(0)?;
        let removed = self
            .conn
            .execute("DELETE FROM prompts WHERE id = ?1", [id])?;
        if removed == 0 {
            return Err(Error::NotFound { id });
        }
        Ok(())
    }

    pub fn all(&self) -> Result<Vec<Prompt>, Error> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SELECT} ORDER BY category, name"))?;
        let rows = stmt.query_map([], row_to_prompt)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn search(&self, needle: &str) -> Result<Vec<Prompt>, Error> {
        let trimmed = needle.trim();
        if trimmed.is_empty() {
            return self.all();
        }
        use unicode_normalization::UnicodeNormalization;
        let needle: String = trimmed.nfc().collect::<String>().to_lowercase();
        let holds = |text: &str| text.nfc().collect::<String>().to_lowercase().contains(&needle);
        Ok(self
            .all()?
            .into_iter()
            .filter(|prompt| {
                holds(&prompt.name)
                    || holds(&prompt.description)
                    || holds(&prompt.body)
                    || holds(&prompt.category)
            })
            .collect())
    }

    pub fn favorites(&self) -> Result<Vec<Prompt>, Error> {
        let mut stmt = self.conn.prepare(&format!(
            "{SELECT} WHERE favorite = 1 OR uses > 0 \
             ORDER BY favorite DESC, uses DESC, name LIMIT ?1"
        ))?;
        let rows = stmt.query_map([FAVORITE_CAP as i64], row_to_prompt)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn rename_category(&self, from: &str, to: &str) -> Result<usize, Error> {
        let _reserve = self.reserve_write(to.len())?;
        let from = check_label(from, "category")?;
        let to = check_label(to, "category")?;
        if from == to {
            return Ok(0);
        }
        let colliding: Vec<String> = self
            .list_prompts(&to)?
            .into_iter()
            .map(|p| p.name)
            .collect();
        for prompt in self.list_prompts(&from)? {
            if colliding.contains(&prompt.name) {
                return Err(Error::Invalid(format!(
                    "Merging `{from}` into `{to}` would leave two prompts named \
                     `{}` in `{to}`. Rename one of them first.",
                    prompt.name
                )));
            }
        }
        let moved = self.conn.execute(
            "UPDATE prompts SET category = ?2, updated_at = max(?3, updated_at + 1) WHERE category = ?1",
            rusqlite::params![from, to, now_secs()],
        )?;
        Ok(moved)
    }

    pub fn would_merge(&self, from: &str, to: &str) -> Result<bool, Error> {
        if from.trim() == to.trim() {
            return Ok(false);
        }
        Ok(!self.list_prompts(to.trim())?.is_empty())
    }

    pub fn delete_category(&self, name: &str) -> Result<usize, Error> {
        let _reserve = self.reserve_write(0)?;
        let name = check_label(name, "category")?;
        let uncategorized: Vec<String> = self
            .all()?
            .into_iter()
            .filter(|p| p.category.is_empty())
            .map(|p| p.name)
            .collect();
        if let Some(clash) = self
            .list_prompts(&name)?
            .into_iter()
            .find(|prompt| uncategorized.contains(&prompt.name))
        {
            return Err(Error::Invalid(format!(
                "Deleting `{name}` would leave two prompts named `{}` outside every category, \
                 and neither could then be edited. Rename one of them first.",
                clash.name
            )));
        }
        let cleared = self.conn.execute(
            "UPDATE prompts SET category = '', updated_at = max(?2, updated_at + 1) WHERE category = ?1",
            rusqlite::params![name, now_secs()],
        )?;
        Ok(cleared)
    }

    fn check_draft(&self, draft: &Draft, updating: Option<i64>) -> Result<Draft, Error> {
        let name = check_capped(&draft.name, "name", NAME_CAP)?;
        let category = if draft.category.trim().is_empty() {
            String::new()
        } else {
            check_label(&draft.category, "category")?
        };
        let description =
            check_capped_or_empty(&draft.description, "description", DESCRIPTION_CAP)?;
        let icon = check_icon(&draft.icon)?;
        let color = check_color(&draft.color)?;

        let clash = self
            .list_prompts(&category)?
            .into_iter()
            .find(|p| p.name == name && Some(p.id) != updating);
        if clash.is_some() {
            return Err(Error::Invalid(if category.is_empty() {
                format!("A prompt named `{name}` already exists outside every category.")
            } else {
                format!("A prompt named `{name}` already exists in `{category}`.")
            }));
        }

        let redactor = self.redactor.get_or_init(|| {
            let config = std::env::current_dir().ok().and_then(|cwd| crate::config::held::for_the_session(&cwd).ok());
            crate::sandbox::redaction::from_config(config.as_ref())
        });
        let body = redactor.redact(&draft.body).0;
        if let Some(kind) = redactor.survives(&body) {
            return Err(Error::Invalid(format!("The prompt body still holds {kind} after redaction, so it was not saved. Remove the secret and try again.")));
        }
        Ok(Draft {
            name,
            category,
            description,
            icon,
            color,
            body,
            favorite: draft.favorite,
        })
    }
}

const SELECT: &str = "SELECT id, name, category, body, created_at, updated_at, \
                      description, icon, color, favorite, uses FROM prompts";

pub fn normalize_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.is_empty() {
        return Some(String::new());
    }
    if !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let expanded = match trimmed.len() {
        3 => trimmed
            .chars()
            .flat_map(|c| std::iter::repeat_n(c, 2))
            .collect::<String>(),
        6 => trimmed.to_string(),
        _ => return None,
    };
    Some(format!("#{}", expanded.to_ascii_uppercase()))
}

fn check_color(raw: &str) -> Result<String, Error> {
    normalize_color(raw).ok_or_else(|| {
        Error::Invalid(format!(
            "`{raw}` is not a color. Give three or six hexadecimal digits, \
             with or without a leading `#`, or leave it empty."
        ))
    })
}

fn check_icon(raw: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 48
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(Error::Invalid(format!(
            "`{raw}` is not an icon id. An icon id is a short name from the \
             built-in set, not a path."
        )));
    }
    Ok(trimmed.to_string())
}

fn check_capped(raw: &str, what: &str, cap: usize) -> Result<String, Error> {
    let label = check_label(raw, what)?;
    if label.chars().count() > cap {
        return Err(Error::Invalid(format!(
            "A prompt {what} is at most {cap} characters."
        )));
    }
    Ok(label)
}

fn check_capped_or_empty(raw: &str, what: &str, cap: usize) -> Result<String, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    check_capped(trimmed, what, cap)
}

pub(crate) fn would_open(path: &std::path::Path) -> bool {
    match path.try_exists() {
        Ok(false) => return true,
        Ok(true) => {}
        Err(_) => return false,
    }
    let mut journal = path.as_os_str().to_owned();
    journal.push("-wal");
    match std::fs::metadata(&journal) {
        Ok(found) if found.len() > 0 => return false,
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return false,
    }
    let location = {
        use std::os::unix::ffi::OsStrExt;
        let mut location = String::from("file:");
        for byte in path.as_os_str().as_bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => location.push(*byte as char),
                _ => location.push_str(&format!("%{byte:02X}")),
            }
        }
        location + "?mode=ro&immutable=1"
    };
    let Ok(conn) = Connection::open_with_flags(location, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI) else { return false };
    admit_recorded_schema(&conn, path).is_ok()
}

fn admit_recorded_schema(conn: &Connection, path: &std::path::Path) -> Result<(), Error> {
    let found = super::stores::recorded_schema_version(conn)?;
    if let Some(version) = found {
        if version >= 1 {
            let oldest = super::stores::schema_min_reader(conn, version)?;
            if oldest > SCHEMA_VERSION { return Err(Error::SchemaTooNew { found: version }); }
        }
        if version < 1 {
            return Err(Error::Invalid(crate::update::compat::Store::PromptLibrary.unsupported_message(version as u32, SCHEMA_VERSION as u32)));
        }
    }
    if found.is_some_and(|version| version >= SCHEMA_VERSION) {
        conn.prepare("SELECT description, icon, color, favorite, uses FROM prompts LIMIT 0").map_err(|err| Error::Invalid(format!("Prompt store at {} has an unsupported schema: {err}. Back up the file and move it aside to create a new store.", path.display())))?;
    }
    if found == Some(1) {
        conn.prepare("SELECT id, name, category, body, created_at, updated_at FROM prompts LIMIT 0").map_err(|err| Error::Invalid(format!("Prompt store at {} has an unsupported schema: {err}. Back up the file and move it aside to create a new store.", path.display())))?;
    }
    Ok(())
}

fn refuse_misplaced(at_home_root: &std::path::Path, current: &std::path::Path) -> Result<(), Error> {
    if at_home_root.try_exists().map_err(|err| Error::Invalid(format!("Cannot inspect {}: {err}. Fix its permissions and retry.", at_home_root.display())))? {
        return Err(Error::Invalid(format!("{} is not the configured prompt library location. Back it up, then move it and its SQLite journal files to {} after stopping Resolute, or move it outside the data directory to start fresh. Nothing was moved.", at_home_root.display(), current.display())));
    }
    Ok(())
}

fn row_to_prompt(row: &rusqlite::Row<'_>) -> rusqlite::Result<Prompt> {
    Ok(Prompt {
        id: row.get(0)?,
        name: row.get(1)?,
        category: row.get(2)?,
        body: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        description: row.get(6)?,
        icon: row.get(7)?,
        color: row.get(8)?,
        favorite: row.get::<_, i64>(9)? != 0,
        uses: row.get(10)?,
    })
}

fn check_label(raw: &str, what: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Invalid(format!("A prompt {what} cannot be empty.")));
    }
    if trimmed.contains('\n') {
        return Err(Error::Invalid(format!(
            "A prompt {what} must be a single line."
        )));
    }
    Ok(trimmed.to_string())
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
    fn prompt_writes_keep_the_free_disk_reserve() {
        let started = std::time::Instant::now();
        let scratch = crate::storage::scratch::root();
        let here = std::env::current_dir().unwrap();
        if [&scratch, &here].into_iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR) {
            crate::enforcement::stood_down("prompt reserve writes", Some("the scratch disk has less than the test write floor free"), "this filtered library test after the operator frees scratch space");
            return;
        }
        let relative = std::path::PathBuf::from(format!(".prompts-relative-{}", crate::session::live::new_id()));
        let relative_write = (|| {
            let store = Library::open_at(&relative.join(FILE), crate::storage::perms::Policy::default())?;
            store.create_prompt("Plan", "", "relative control").map(|_| ())
        })();
        if relative.exists() { std::fs::remove_dir_all(&relative).unwrap(); }
        assert!(relative_write.is_ok(), "the control failed: a relative store path could not write: {relative_write:?}");
        let (store, root) = library("disk-reserve");
        let _config = crate::config::held::hold_for_this_session(&root, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=64\nfree_disk_reserve_inodes=0\n"));
        let roomy = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024 * 1024));
        let id = store.create_prompt("Plan", "Work", "before").expect("the control failed: a prompt with room was not created");
        store.update(id, &Draft::bare("Plan", "Work", "retained")).expect("the control failed: a prompt with room was not updated");
        store.set_favorite(id, true).unwrap();
        store.record_use(id).unwrap();
        store.rename_category("Work", "Plans").unwrap();
        let kept = store.get_prompt(id).unwrap();
        store.update_prompt_since(id, kept.updated_at, None, Some("retained")).unwrap();
        store.delete_category("Plans").unwrap();
        store.update(id, &Draft::bare("Plan", "Plans", "retained")).unwrap();
        let kept = store.get_prompt(id).unwrap();
        let removed = store.create_prompt("Temporary", "", "temporary").unwrap();
        store.delete_prompt_since(removed, store.get_prompt(removed).unwrap().updated_at).unwrap();
        drop(roomy);
        let tight = crate::sandbox::disk::free_space_for_this_thread(|_| Some(64 * 1024 * 1024 + 1));
        let initialization = Library::open_at(&root.join("fresh").join(FILE), crate::storage::perms::Policy::default()).err().map(|err| err.to_string());
        let initialized = root.join("fresh").join(FILE).exists();
        let results = [
            store.create_prompt("Next", "", "new body").map(|_| ()),
            store.update(id, &Draft::bare("Plan", "Plans", "replacement")).map(|_| ()),
            store.update_prompt_since(id, kept.updated_at, None, Some("replacement")).map(|_| ()),
            store.set_favorite(id, false).map(|_| ()),
            store.record_use(id).map(|_| ()),
            store.rename_category("Plans", "Other").map(|_| ()),
            store.delete_category("Plans").map(|_| ()),
            store.delete_prompt_since(id, kept.updated_at),
            store.delete_prompt(id),
        ];
        let after = store.get_prompt(id);
        let count = store.all().unwrap().len();
        drop(tight);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        let said = initialization.expect("database initialization spent the free-disk reserve");
        assert!(said.contains("free_disk_reserve_mb") && said.contains("operator"), "the initialization refusal does not name the reserve and remedy: {said}");
        assert!(!initialized, "refused initialization left a database");
        for result in results {
            let said = result.expect_err("a prompt write spent the free-disk reserve").to_string();
            assert!(said.contains("free_disk_reserve_mb") && said.contains("operator"), "the refusal does not name the reserve and remedy: {said}");
        }
        assert_eq!(after.unwrap(), kept);
        assert_eq!(count, 1);
        println!("measured nine prompt writer paths with roomy controls and an injected reserve boundary in {:?}", started.elapsed());
    }


    #[test]
    fn an_invalid_oldest_reader_refuses_without_changing_rows() {
        for oldest in [0, SCHEMA_VERSION + 1] {
            let (store, dir) = library("invalid-reader-floor");
            store.create_prompt("Retained", "", "retained body").unwrap();
            store.conn.execute("UPDATE schema_version SET min_reader = ?1", [oldest]).unwrap();
            let before: i64 = store.conn.query_row("SELECT COUNT(*) FROM prompts", [], |row| row.get(0)).unwrap();
            drop(store);
            let result = Library::open_at(&dir.join(FILE), super::super::perms::Policy::default());
            let refused = result.err().map(|why| why.to_string());
            let conn = Connection::open(dir.join(FILE)).unwrap();
            let after: i64 = conn.query_row("SELECT COUNT(*) FROM prompts", [], |row| row.get(0)).unwrap();
            drop(conn);
            std::fs::remove_dir_all(dir).unwrap();
            assert!(refused.is_some_and(|why| why.contains("oldest schema reader is invalid")), "an invalid reader floor opened");
            assert_eq!(after, before);
        }
    }


    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-person-kept-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn versions_in(path: &std::path::Path) -> Vec<String> {
        let conn = Connection::open(path).unwrap();
        let mut stmt = conn.prepare("SELECT CAST(version AS TEXT) FROM schema_version").unwrap();
        stmt.query_map([], |row| row.get::<_, String>(0)).unwrap().map(|row| row.unwrap()).collect()
    }

    #[test]
    fn an_old_prompt_library_adds_default_columns_without_losing_rows() {
        let (store, dir) = library("default-columns");
        let id = store.create_prompt("Retained", "", "original body").unwrap();
        store.conn.execute_batch("ALTER TABLE prompts DROP COLUMN description; ALTER TABLE prompts DROP COLUMN icon; ALTER TABLE prompts DROP COLUMN color; ALTER TABLE prompts DROP COLUMN favorite; ALTER TABLE prompts DROP COLUMN uses; ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version = 1;").unwrap();
        drop(store);
        let reopened = Library::open_at(&dir.join(FILE), super::super::perms::Policy::default()).expect("the additive prompt migration was refused");
        let row = reopened.get_prompt(id).unwrap();
        assert_eq!(row.body, "original body");
        assert_eq!(row.description, "");
        assert_eq!(row.uses, 0);
        assert!(!row.favorite);
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_incompatible_reader_floor_reports_the_actual_writer_version() {
        let (store, dir) = library("writer-version-refusal");
        store.conn.execute("UPDATE schema_version SET version = 99, min_reader = ?1", [SCHEMA_VERSION + 1]).unwrap();
        drop(store);
        let why = Library::open_at(&dir.join(FILE), crate::storage::perms::Policy::default()).err().expect("an incompatible floor opened").to_string();
        assert!(why.contains("schema v99 is newer"), "the refusal called a reader floor the writer schema: {why}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_newer_writer_with_a_known_reader_floor_opens_without_downgrading() {
        let (store, dir) = library("reader-floor");
        let id = store.create_prompt("Retained", "", "body").unwrap();
        if store.conn.prepare("SELECT min_reader FROM schema_version").is_err() { store.conn.execute_batch("ALTER TABLE schema_version ADD COLUMN min_reader INTEGER").unwrap(); }
        store.conn.execute("UPDATE schema_version SET version = ?1, min_reader = ?2", rusqlite::params![SCHEMA_VERSION + 1, SCHEMA_VERSION]).unwrap();
        drop(store);
        let reopened = Library::open_at(&dir.join(FILE), super::super::perms::Policy::default()).expect("a compatible additive schema was refused");
        assert!(reopened.get_prompt(id).is_ok());
        assert_eq!(reopened.conn.query_row("SELECT version FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION + 1, "opening downgraded the newer writer's version");
        assert_eq!(reopened.conn.query_row("SELECT min_reader FROM schema_version", [], |row| row.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_read_only_look_agrees_with_the_opener_and_leaves_the_file_alone() {
        let cases: [(&str, &str, bool); 3] = [
            ("look-compatible-newer", "UPDATE schema_version SET version = 3, min_reader = 2", true),
            ("look-first-format", "ALTER TABLE prompts DROP COLUMN description; ALTER TABLE prompts DROP COLUMN icon; ALTER TABLE prompts DROP COLUMN color; ALTER TABLE prompts DROP COLUMN favorite; ALTER TABLE prompts DROP COLUMN uses; ALTER TABLE schema_version DROP COLUMN min_reader; UPDATE schema_version SET version = 1;", true),
            ("look-floor-too-new", "UPDATE schema_version SET version = 3, min_reader = 3", false),
        ];
        let mut disagreements = Vec::new();
        for (tag, change, opens) in cases {
            let (store, dir) = library(tag);
            store.create_prompt("Retained", "", "body").unwrap();
            store.conn.execute_batch(change).unwrap();
            drop(store);
            let path = dir.join(FILE);
            let names = || { let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name()).collect(); names.sort(); names };
            let (before, listed_before) = (std::fs::read(&path).unwrap(), names());
            let said = would_open(&path);
            let (after, listed_after) = (std::fs::read(&path).unwrap(), names());
            let opened = Library::open_at(&path, crate::storage::perms::Policy::default()).is_ok();
            std::fs::remove_dir_all(dir).unwrap();
            assert_eq!(opened, opens, "{tag}: the opener itself disagreed with the case");
            assert!(before == after, "{tag}: the read-only look changed the library's bytes");
            assert_eq!(listed_before, listed_after, "{tag}: the read-only look left files beside the library");
            if said != opens { disagreements.push(format!("{tag}: the read-only look said {said} where the opener says {opens}")); }
        }
        assert!(disagreements.is_empty(), "{disagreements:?}");
    }

    #[test]
    fn a_library_left_with_unmerged_changes_is_not_said_to_open_and_is_left_alone() {
        let (store, dir) = library("look-unmerged");
        store.create_prompt("Retained", "", "body").unwrap();
        let left = dir.join("left");
        std::fs::create_dir_all(&left).unwrap();
        let journal = format!("{FILE}-wal");
        std::fs::copy(dir.join(FILE), left.join(FILE)).unwrap();
        std::fs::copy(dir.join(&journal), left.join(&journal)).unwrap();
        drop(store);
        let names = || { let mut names: Vec<_> = std::fs::read_dir(&left).unwrap().map(|entry| entry.unwrap().file_name()).collect(); names.sort(); names };
        let unmerged = std::fs::metadata(left.join(&journal)).unwrap().len();
        let (before, listed_before) = (std::fs::read(left.join(&journal)).unwrap(), names());
        let said = would_open(&left.join(FILE));
        let (after, listed_after) = (std::fs::read(left.join(&journal)).unwrap(), names());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(unmerged > 0, "the control failed: the copied library had no unmerged changes");
        assert!(!said, "a library whose last changes were never merged was said to open");
        assert!(before == after, "the read-only look changed the unmerged changes");
        assert_eq!(listed_before, listed_after, "the read-only look left files beside the library");
    }

    #[test]
    fn an_unknown_reader_floor_is_refused_with_the_existing_sentence() {
        let (store, dir) = library("reader-floor");
        if store.conn.prepare("SELECT min_reader FROM schema_version").is_err() { store.conn.execute_batch("ALTER TABLE schema_version ADD COLUMN min_reader INTEGER").unwrap(); }
        store.conn.execute("UPDATE schema_version SET version = ?1, min_reader = ?1", [SCHEMA_VERSION + 1]).unwrap();
        drop(store);
        let why = Library::open_at(&dir.join(FILE), super::super::perms::Policy::default()).err().expect("an incompatible schema was accepted").to_string();
        assert!(why.contains("newer than this binary") && why.contains("update Resolute"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_version_record_that_cannot_be_read_is_not_written_over_in_any_store() {
        let policy = crate::storage::perms::Policy::default();
        let dir = scratch_dir("version");
        let control = dir.join("control");
        std::fs::create_dir_all(&control).unwrap();
        Library::open_at(&control.join(FILE), policy).expect("the control failed: a new library");
        crate::storage::automations::Automations::at(control.join("automations"), policy).expect("the control failed: new automations");
        crate::storage::schedule::Schedule::at(control.join("schedule"), policy).expect("the control failed: a new schedule");
        assert_eq!(versions_in(&control.join(FILE)).len(), 1, "the control failed");

        let library = dir.join(FILE);
        let automations = dir.join("automations");
        let schedule = dir.join("schedule");
        std::fs::create_dir_all(&automations).unwrap();
        std::fs::create_dir_all(&schedule).unwrap();
        let databases = [
            library.clone(),
            automations.join(crate::storage::stores::AUTOMATIONS_FILE),
            schedule.join(crate::storage::stores::SCHEDULE_FILE),
        ];
        for db in &databases {
            let conn = Connection::open(db).unwrap();
            conn.execute_batch("CREATE TABLE schema_version (version); INSERT INTO schema_version (version) VALUES ('two');").unwrap();
        }
        let opened = [
            Library::open_at(&library, policy).map(|_| ()).map_err(|e| e.to_string()),
            crate::storage::automations::Automations::at(&automations, policy).map(|_| ()).map_err(|e| e.to_string()),
            crate::storage::schedule::Schedule::at(&schedule, policy).map(|_| ()).map_err(|e| e.to_string()),
        ];
        let after: Vec<Vec<String>> = databases.iter().map(|db| versions_in(db)).collect();
        let _ = std::fs::remove_dir_all(&dir);
        for ((db, opened), versions) in databases.iter().zip(&opened).zip(&after) {
            assert!(opened.is_err(), "{} opened over a version record it could not read", db.display());
            assert_eq!(versions, &vec!["two".to_string()], "{} had its version record written over", db.display());
        }
    }

    #[test]
    fn a_row_that_cannot_be_read_fails_the_list_rather_than_leaving_it_out() {
        let policy = crate::storage::perms::Policy::default();
        let dir = scratch_dir("rows");
        let library = Library::open_at(&dir.join(FILE), policy).unwrap();
        library.create(&draft("kept", "Work")).unwrap();
        library.create(&draft("bent", "Work")).unwrap();
        assert_eq!(library.list_prompts("Work").unwrap().len(), 2, "the control failed");
        let conn = Connection::open(dir.join(FILE)).unwrap();
        conn.execute("UPDATE prompts SET favorite = 'sometimes' WHERE name = 'bent'", []).unwrap();
        let listed = library.list_prompts("Work").map(|all| all.len()).map_err(|e| e.to_string());
        let everything = library.all().map(|all| all.len()).map_err(|e| e.to_string());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(listed.is_err(), "a prompt row that could not be read was left out of the list: {listed:?}");
        assert!(everything.is_err(), "a prompt row that could not be read was left out of all(): {everything:?}");
    }

    fn draft(name: &str, category: &str) -> Draft {
        Draft {
            name: name.to_string(),
            category: category.to_string(),
            ..Draft::default()
        }
    }

    fn library(tag: &str) -> (Library, std::path::PathBuf) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-prompts-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let lib = Library::open_at(&path, crate::storage::perms::Policy::default()).unwrap();
        (lib, dir)
    }

    #[test]
    fn an_unsupported_schema_is_refused() {
        let (lib, dir) = library("oldschema");
        drop(lib);
        let path = dir.join(FILE);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute("DELETE FROM schema_version", []).unwrap();
            conn.execute("INSERT INTO schema_version (version) VALUES (0)", [])
                .unwrap();
        }

        let err = Library::open_at(&path, crate::storage::perms::Policy::default())
            .err()
            .expect("an unmigratable schema was accepted");
        let message = err.to_string();
        assert!(
            message.contains("Prompt library format v0 is unsupported"),
            "the refusal is not the declared sentence: {message}"
        );
        assert!(
            message.contains("Back up the file"),
            "the operator was not told what to do first: {message}"
        );
        assert!(
            message.contains("v0"),
            "the refusal does not name the version it could not migrate: {message}"
        );

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute("DELETE FROM schema_version", []).unwrap();
            conn.execute(
                "INSERT INTO schema_version (version) VALUES (?1)",
                [SCHEMA_VERSION],
            )
            .unwrap();
        }
        assert!(
            Library::open_at(&path, crate::storage::perms::Policy::default()).is_ok(),
            "a library at the current schema would not open"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_round_trips_verbatim() {
        let (lib, dir) = library("roundtrip");
        let body = "  Summarize this paper.\n\nUse {braces} and $VARS literally.\n  ";
        let id = lib
            .create_prompt("Summarize arXiv paper", "Research", body)
            .unwrap();
        let got = lib.get_prompt(id).unwrap();
        assert_eq!(got.body, body, "the body was not stored verbatim");
        assert_eq!(got.name, "Summarize arXiv paper");
        assert_eq!(got.category, "Research");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_is_found_by_any_case_of_the_words_it_holds() {
        let (lib, dir) = library("search-case");
        lib.create_prompt("Égalité", "Über", "Straße und ÖL").unwrap();
        lib.create_prompt("100% done_ok", "Plain", "nothing").unwrap();
        let found = |needle: &str| lib.search(needle).unwrap().into_iter().map(|p| p.name).collect::<Vec<_>>();
        let results = [found("égal"), found("ÉGAL"), found("über"), found("öl"), found("% done_")];
        let missed = found("%");
        let _ = std::fs::remove_dir_all(&dir);
        for (needle, hits) in ["égal", "ÉGAL", "über", "öl"].iter().zip(&results) {
            assert_eq!(hits, &vec!["Égalité".to_string()], "`{needle}` did not find the prompt that holds it");
        }
        assert_eq!(results[4], vec!["100% done_ok".to_string()], "`%` and `_` are not taken literally");
        assert_eq!(missed, vec!["100% done_ok".to_string()]);
    }

    #[test]
    fn a_category_exists_because_a_prompt_references_it() {
        let (lib, dir) = library("categories");
        assert!(lib.list_categories().unwrap().is_empty());
        lib.create_prompt("a", "Research", "x").unwrap();
        lib.create_prompt("b", "Marketing", "y").unwrap();
        lib.create_prompt("c", "Research", "z").unwrap();
        assert_eq!(
            lib.list_categories().unwrap(),
            vec!["Marketing", "Research"]
        );
        assert_eq!(lib.list_prompts("Research").unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_the_last_prompt_in_a_category_removes_the_category() {
        let (lib, dir) = library("empty-cat");
        let id = lib.create_prompt("only", "Solo", "x").unwrap();
        assert_eq!(lib.list_categories().unwrap(), vec!["Solo"]);
        lib.delete_prompt(id).unwrap();
        assert!(lib.list_categories().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_update_changes_the_timestamp_and_keeps_the_creation_one() {
        let (lib, dir) = library("update");
        let id = lib.create_prompt("draft", "Code Review", "old").unwrap();
        let before = lib.get_prompt(id).unwrap();
        let after = lib.update_prompt_since(id, lib.get_prompt(id).unwrap().updated_at, Some("final"), Some("new")).unwrap();
        assert_eq!(after.name, "final");
        assert_eq!(after.body, "new");
        assert_eq!(after.created_at, before.created_at, "creation time moved");
        assert!(after.updated_at >= before.updated_at);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn updating_only_the_body_keeps_the_name() {
        let (lib, dir) = library("body-only");
        let id = lib.create_prompt("keep", "C", "old").unwrap();
        let after = lib.update_prompt_since(id, lib.get_prompt(id).unwrap().updated_at, None, Some("new")).unwrap();
        assert_eq!(after.name, "keep");
        assert_eq!(after.body, "new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_duplicate_name_in_one_category_is_refused_and_allowed_in_another() {
        let (lib, dir) = library("dupe");
        lib.create_prompt("triage", "Code Review", "x").unwrap();
        assert!(lib.create_prompt("triage", "Code Review", "y").is_err());
        assert!(lib.create_prompt("triage", "Research", "y").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_or_multiline_name_is_refused() {
        let (lib, dir) = library("labels");
        assert!(lib.create_prompt("   ", "C", "x").is_err());
        assert!(lib.create_prompt("a\nb", "C", "x").is_err());
        assert!(lib.create_prompt("ok", "a\nb", "x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_with_no_category_is_the_state_that_deleting_a_category_leaves() {
        let (lib, dir) = library("uncategorized");
        let id = lib.create_prompt("stranded", "Research", "x").unwrap();
        assert_eq!(lib.delete_category("Research").unwrap(), 1);
        assert_eq!(lib.get_prompt(id).unwrap().category, "");
        assert!(
            lib.list_categories().unwrap().is_empty(),
            "an emptied category still exists"
        );
        assert_eq!(
            lib.all().unwrap().len(),
            1,
            "deleting a category deleted the prompt"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renaming_a_category_rewrites_every_prompt_carrying_it() {
        let (lib, dir) = library("rename");
        lib.create_prompt("a", "Reserach", "x").unwrap();
        lib.create_prompt("b", "Reserach", "y").unwrap();
        assert_eq!(lib.rename_category("Reserach", "Research").unwrap(), 2);
        assert_eq!(lib.list_categories().unwrap(), vec!["Research"]);
        assert_eq!(lib.list_prompts("Research").unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renaming_onto_an_existing_category_merges_and_says_so_first() {
        let (lib, dir) = library("merge");
        lib.create_prompt("a", "Draft", "x").unwrap();
        lib.create_prompt("b", "Research", "y").unwrap();
        assert!(
            lib.would_merge("Draft", "Research").unwrap(),
            "the merge was not reported before it happened"
        );
        assert!(!lib.would_merge("Draft", "Fresh").unwrap());
        assert_eq!(lib.rename_category("Draft", "Research").unwrap(), 1);
        assert_eq!(lib.list_prompts("Research").unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_merge_that_would_collide_on_a_name_is_refused_rather_than_losing_one() {
        let (lib, dir) = library("collide");
        lib.create_prompt("triage", "Draft", "x").unwrap();
        lib.create_prompt("triage", "Research", "y").unwrap();
        let err = lib
            .rename_category("Draft", "Research")
            .expect_err("the merge silently dropped a prompt");
        assert!(err.to_string().contains("triage"), "{err}");
        assert_eq!(lib.all().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_reaches_the_body_not_only_the_name_and_description() {
        let (lib, dir) = library("search");
        let mut triage = draft("Triage", "Code Review");
        triage.description = "First pass over a diff".to_string();
        triage.body = "Look for an off-by-one in every loop bound.".to_string();
        lib.create(&triage).unwrap();
        lib.create_prompt("Unrelated", "Research", "nothing here")
            .unwrap();

        assert_eq!(lib.search("off-by-one").unwrap().len(), 1);
        assert_eq!(lib.search("first pass").unwrap().len(), 1);
        assert_eq!(lib.search("TRIAGE").unwrap().len(), 1);
        assert_eq!(lib.search("code review").unwrap().len(), 1);
        assert_eq!(lib.search("   ").unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_search_needle_of_wildcards_matches_literally_rather_than_everything() {
        let (lib, dir) = library("wildcard");
        lib.create_prompt("percent", "C", "a 50% margin").unwrap();
        lib.create_prompt("plain", "C", "no sign").unwrap();
        assert_eq!(lib.search("50%").unwrap().len(), 1);
        assert_eq!(lib.search("%").unwrap().len(), 1);
        assert_eq!(lib.search("_").unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn favorites_are_starred_first_then_the_most_used() {
        let (lib, dir) = library("favorites");
        let starred = lib.create_prompt("starred", "C", "x").unwrap();
        let used = lib.create_prompt("used", "C", "y").unwrap();
        let cold = lib.create_prompt("cold", "C", "z").unwrap();
        lib.set_favorite(starred, true).unwrap();
        lib.record_use(used).unwrap();
        lib.record_use(used).unwrap();

        let ranked: Vec<i64> = lib.favorites().unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(ranked, vec![starred, used]);
        assert!(!ranked.contains(&cold), "an unused prompt is a favorite");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_favorites_list_is_capped() {
        let (lib, dir) = library("cap");
        for n in 0..FAVORITE_CAP + 5 {
            let id = lib.create_prompt(&format!("p{n}"), "C", "x").unwrap();
            lib.set_favorite(id, true).unwrap();
        }
        assert_eq!(lib.favorites().unwrap().len(), FAVORITE_CAP);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_use_count_rises_and_the_body_is_untouched() {
        let (lib, dir) = library("uses");
        let id = lib.create_prompt("p", "C", "the body").unwrap();
        assert_eq!(lib.get_prompt(id).unwrap().uses, 0);
        let after = lib.record_use(id).unwrap();
        assert_eq!(after.uses, 1);
        assert_eq!(after.body, "the body");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_color_is_normalized_and_a_bad_one_is_refused() {
        assert_eq!(normalize_color("#abc"), Some("#AABBCC".to_string()));
        assert_eq!(normalize_color("aabbcc"), Some("#AABBCC".to_string()));
        assert_eq!(normalize_color("  "), Some(String::new()));
        assert_eq!(normalize_color("#abcd"), None);
        assert_eq!(normalize_color("red"), None);
        assert_eq!(normalize_color("#12345g"), None);

        let (lib, dir) = library("color");
        let mut tinted = draft("tinted", "C");
        tinted.color = "#abc".to_string();
        let id = lib.create(&tinted).unwrap();
        assert_eq!(lib.get_prompt(id).unwrap().color, "#AABBCC");

        let mut bad = draft("bad", "C");
        bad.color = "chartreuse".to_string();
        assert!(lib.create(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_icon_is_an_id_and_never_a_path() {
        let (lib, dir) = library("icon");
        let mut pathy = draft("pathy", "C");
        pathy.icon = "../../etc/passwd".to_string();
        assert!(lib.create(&pathy).is_err());

        let mut fine = draft("fine", "C");
        fine.icon = "write-quill".to_string();
        let id = lib.create(&fine).unwrap();
        assert_eq!(lib.get_prompt(id).unwrap().icon, "write-quill");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_name_and_description_caps_are_enforced_where_they_are_declared() {
        let (lib, dir) = library("caps");
        let long_name = "n".repeat(NAME_CAP + 1);
        assert!(lib.create_prompt(&long_name, "C", "x").is_err());
        assert!(lib.create_prompt(&"n".repeat(NAME_CAP), "C", "x").is_ok());
        let mut described = draft("described", "C");
        described.description = "d".repeat(DESCRIPTION_CAP + 1);
        assert!(lib.create(&described).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_category_refuses_to_leave_two_prompts_of_one_name_uncategorized() {
        let (lib, dir) = library("delete-category-clash");
        lib.create_prompt("X", "A", "from a").unwrap();
        lib.create(&Draft { name: "X".into(), category: String::new(), body: "loose".into(), ..Draft::default() })
            .unwrap();
        lib.create_prompt("Y", "B", "from b").unwrap();
        let refused = lib.delete_category("A");
        let still = lib.list_prompts("A").unwrap().len();
        let cleared = lib.delete_category("B");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(&refused, Err(Error::Invalid(said)) if said.contains("`X`")), "{refused:?}");
        assert_eq!(still, 1, "the refused delete moved the prompt anyway");
        assert_eq!(cleared.unwrap(), 1, "the control: a delete with no clash goes through");
    }

    #[test]
    fn a_search_finds_text_written_in_the_other_unicode_form() {
        let (lib, dir) = library("search-nfd");
        lib.create_prompt("Cafe\u{301} notes", "Food", "a body").unwrap();
        let found = lib.search("caf\u{e9}").unwrap();
        let control = lib.search("tea").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.len(), 1, "a name stored decomposed was not found by the composed spelling");
        assert!(control.is_empty(), "the control: an absent word found something");
    }

    #[test]
    fn a_missing_prompt_is_named_rather_than_silently_ignored() {
        let (lib, dir) = library("missing");
        assert!(matches!(
            lib.get_prompt(404),
            Err(Error::NotFound { id: 404 })
        ));
        assert!(matches!(
            lib.delete_prompt(404),
            Err(Error::NotFound { id: 404 })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_library_survives_being_closed_and_reopened() {
        let (lib, dir) = library("reopen");
        let path = dir.join(FILE);
        lib.create_prompt("kept", "Research", "the body").unwrap();
        drop(lib);
        let again = Library::open_at(&path, crate::storage::perms::Policy::default()).unwrap();
        let prompts = again.list_prompts("Research").unwrap();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].body, "the body");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wal_is_on_because_crash_consistency_requires_it() {
        let (lib, dir) = library("wal");
        let mode: String = lib
            .conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_is_0600_because_it_is_user_authored_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let (lib, dir) = library("perms");
        lib.create_prompt("a", "b", "c").unwrap();
        let mode = std::fs::metadata(dir.join(FILE))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_schema_is_refused_with_the_declared_sentence() {
        let (lib, dir) = library("schema");
        let path = dir.join(FILE);
        lib.conn
            .execute("UPDATE schema_version SET version = 3, min_reader = 3", [])
            .unwrap();
        drop(lib);
        let text = match Library::open_at(&path, crate::storage::perms::Policy::default()) {
            Err(err) => err.to_string(),
            Ok(_) => panic!("a newer schema was opened rather than refused"),
        };
        assert!(text.contains("schema v3 is newer"), "{text}");
        assert!(text.contains("The operator must update Resolute."), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_verb_the_library_offers_is_reachable() {
        let (lib, dir) = library("six");
        let id = lib.create_prompt("n", "c", "b").unwrap();
        assert!(!lib.list_categories().unwrap().is_empty());
        assert!(!lib.list_prompts("c").unwrap().is_empty());
        assert_eq!(lib.get_prompt(id).unwrap().id, id);
        assert!(lib.update_prompt_since(id, lib.get_prompt(id).unwrap().updated_at, Some("n2"), None).is_ok());
        assert!(lib.delete_prompt(id).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod durable_ids {
    use super::*;

    fn library_at(tag: &str) -> (std::path::PathBuf, Library) {
        let dir = crate::storage::scratch::root().join(format!("resolute-prompt-ids-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let library = Library::open_at(&path, crate::storage::perms::Policy::default()).unwrap();
        (dir, library)
    }

    #[test]
    fn a_deleted_prompt_id_is_not_given_to_the_next_prompt() {
        let (dir, library) = library_at("deleted-newest");
        let kept = library.create_prompt("Kept", "", "kept body").unwrap();
        let newest = library.create_prompt("Newest", "", "newest body").unwrap();
        library.delete_prompt(newest).unwrap();
        let next = library.create_prompt("Next", "", "next body").unwrap();
        drop(library);

        let path = dir.join(FILE);
        let earlier = Connection::open(&path).unwrap();
        earlier.execute_batch("DROP TRIGGER IF EXISTS prompts_keep_identity; DROP TABLE IF EXISTS id_sequences;").unwrap();
        drop(earlier);
        let reopened = Library::open_at(&path, crate::storage::perms::Policy::default()).unwrap();
        let still = reopened.get_prompt(kept).ok().map(|prompt| prompt.name);
        reopened.delete_prompt(next).unwrap();
        drop(reopened);
        let again = Library::open_at(&path, crate::storage::perms::Policy::default()).unwrap();
        let after_reopening = again.create_prompt("After", "", "after body").unwrap();
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);

        assert_ne!(next, newest, "the id of the prompt just deleted was given to the next prompt created");
        assert_eq!(still.as_deref(), Some("Kept"), "a library kept before ids were remembered lost a prompt when it was opened");
        assert!(after_reopening > next, "a library kept before ids were remembered gave a deleted prompt's id out again after it was reopened: {after_reopening} after {next}");
    }
}
