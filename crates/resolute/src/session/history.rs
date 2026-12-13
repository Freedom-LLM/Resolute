use std::io;
use std::path::Path;

use serde_json::{Map, Value};

use crate::events::Event;
use crate::events::log::sha256_hex;
use crate::storage::perms::{Class, Policy};
use crate::storage::{Layout, atomic};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteHashes {
    pub path: String,
    pub before_hash: Option<String>,
    pub after_hash: String,
}

pub fn hash_file(path: &Path) -> io::Result<Option<String>> {
    match crate::storage::atomic::read_regular(path) {
        Ok(bytes) => Ok(Some(sha256_hex(&bytes))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub fn cache_before_content(
    layout: &Layout,
    session_id: &str,
    content: &[u8],
    policy: Policy,
) -> io::Result<String> {
    if content.len() as u64 > MOST_KEPT_BEFORE_BYTES { return Err(too_large_to_keep()); }
    let hash = sha256_hex(content);
    let blob = layout.session_blob(session_id, &hash);
    if !crate::events::log::a_blob_holds(&blob, &hash, content.len() as u64) {
        let _space = crate::sandbox::disk::reserve_write(layout.root(), content.len() as u64, None)?;
        atomic::write_replace(&blob, content, policy, Class::Data)?;
    }
    Ok(hash)
}

pub fn cache_before_path(
    layout: &Layout,
    session_id: &str,
    path: &Path,
    policy: Policy,
) -> Option<io::Result<String>> {
    let source = match crate::tools::exec::open_checked_file(path) {
        Ok(source) => source,
        Err(err) if matches!(err.kind(), io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput) && path.is_dir() => return None,
        Err(err) if err.kind() == io::ErrorKind::InvalidInput => return Some(Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a regular file", path.display())))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => return Some(Err(err)),
    };
    let Ok(meta) = source.metadata() else { return None };
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MOST_KEPT_BEFORE_BYTES { return Some(Err(too_large_to_keep())); }
    Some(cache_before_file(layout, session_id, source, policy))
}

fn cache_before_file(
    layout: &Layout,
    session_id: &str,
    source: std::fs::File,
    policy: Policy,
) -> io::Result<String> {
    let pending = layout.session_blob(session_id, "pending");
    let dir = pending.parent().unwrap_or(Path::new("."));
    let mut hashing = crate::events::log::Sha256Reader::hashing(std::io::Read::take(source, MOST_KEPT_BEFORE_BYTES + 1));
    let tmp = atomic::write_temp_from(dir, &pending, &mut hashing, policy, Class::Data)?;
    let kept_bytes = match std::fs::metadata(&tmp) {
        Ok(kept) if kept.len() <= MOST_KEPT_BEFORE_BYTES => kept.len(),
        _ => {
            let _ = std::fs::remove_file(&tmp);
            return Err(too_large_to_keep());
        }
    };
    let hash = hashing.sha256_hex_so_far();
    let blob = layout.session_blob(session_id, &hash);
    if crate::events::log::a_blob_holds(&blob, &hash, kept_bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Ok(hash);
    }
    if let Err(err) = std::fs::rename(&tmp, &blob) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    std::fs::File::open(dir)?.sync_all()?;
    Ok(hash)
}

pub const BEFORE_NOT_KEPT: &str = "not-kept";

pub const MOST_KEPT_BEFORE_BYTES: u64 = 200 * 1024 * 1024;

fn too_large_to_keep() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, format!("it is larger than the {} MiB a before-content may be", MOST_KEPT_BEFORE_BYTES / 1024 / 1024))
}

#[derive(Debug)]
pub enum UndoError {
    BeforeNotKept { path: String },
    ChangedOutsideTheLog { path: String, seq: u64, when: String },
    WrittenAgainSince { path: String, seq: u64, later: u64, tool: String },
    CacheMiss { hash: String },
    BeforeTooLarge { path: String, hash: String, cached: String },
    GitBeforeNotRecorded { seq: u64, command: String },
    NotAWrite { seq: u64 },
    NoSuchEvent { seq: u64 },
    Io(io::Error),
    Partial { done: Vec<Restore>, path: String, why: Box<UndoError> },
}

impl std::fmt::Display for UndoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UndoError::ChangedOutsideTheLog { path, seq, when } => write!(
                f,
                "Cannot undo: {path} was changed after seq {seq} by something this session's \
                 log does not hold (a background job, another session, or an editor){when}, \
                 and an undo would overwrite that change with nothing to bring it back. Nothing \
                 was restored. Save what it holds now, or undo after putting it back as the \
                 session left it; `resolute undo {seq} --force` overwrites it anyway, and what it \
                 holds now is then gone."
            ),
            UndoError::WrittenAgainSince { path, seq, later, tool } => write!(
                f,
                "Cannot undo seq {seq} alone: `{tool}` at seq {later} in this session wrote {path} \
                 again since, and putting the file back as it was before seq {seq} would throw that \
                 write away too. Nothing was restored. `resolute undo {seq} --cascade` undoes both, \
                 newest first; or undo seq {later} first."
            ),
            UndoError::CacheMiss { .. } => write!(
                f,
                "Cannot undo: before-content not found in cache. The session may \
                 have been partially deleted."
            ),
            UndoError::BeforeTooLarge { path, hash, cached } => write!(
                f,
                "Cannot undo: the before-content cached for this write to {path} is larger than the {} MiB \
                 undo reads, so undo will not read it. Nothing was changed. The operator can restore \
                 it by hand, copying {cached} over {path} after checking that its sha256 is {hash}.",
                MOST_KEPT_BEFORE_BYTES / 1024 / 1024
            ),
            UndoError::GitBeforeNotRecorded { seq, command } => write!(
                f,
                "Cannot undo seq {seq}: `git {command}` is a repository write command, and Resolute records no before-state for Git. Nothing was restored. `git reflog` can locate earlier commits; inspect those and any saved stash before choosing how to recover. The reflog does not restore an unrecorded index or uncommitted or untracked files."
            ),
            UndoError::NotAWrite { seq } => {
                write!(f, "Cannot undo: the event at seq {seq} is not a write.")
            }
            UndoError::BeforeNotKept { path } => write!(
                f,
                "Cannot undo: what {path} held before this write could not be kept when it ran, \
                 so undo cannot put it back. Nothing was changed."
            ),
            UndoError::NoSuchEvent { seq } => {
                write!(f, "Cannot undo: there is no event at seq {seq}.")
            }
            UndoError::Io(err) => write!(f, "Cannot undo: {err}"),
            UndoError::Partial { done, path, why } => write!(
                f,
                "Undo stopped part way: {} restored, and {path} was not ({}). The session's log \
                 records each file that was restored; {path} is as the write left it.",
                done.iter().map(|restore| restore.path.as_str()).collect::<Vec<_>>().join(", "),
                why.to_string().trim_start_matches("Cannot undo: ").replace(" Nothing was restored.", "").replace(" Nothing was changed.", "")
            ),
        }
    }
}

impl From<io::Error> for UndoError {
    fn from(err: io::Error) -> UndoError {
        UndoError::Io(err)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restore {
    pub path: String,
    pub restored_from_seq: u64,
    pub before_hash: String,
    pub after_hash: String,
    pub cascade: bool,
}

impl Restore {
    pub fn to_payload(&self) -> Map<String, Value> {
        let mut payload = Map::new();
        payload.insert("path".into(), Value::from(self.path.clone()));
        payload.insert(
            "restored_from_seq".into(),
            Value::from(self.restored_from_seq),
        );
        payload.insert("before_hash".into(), Value::from(self.before_hash.clone()));
        payload.insert("after_hash".into(), Value::from(self.after_hash.clone()));
        payload.insert("cascade".into(), Value::from(self.cascade));
        payload
    }

    pub fn notice(&self) -> String {
        format!(
            "Undid write at seq {}. File `{}` restored to pre-write state.",
            self.restored_from_seq, crate::cli::table::cell(&self.path)
        )
    }
}

fn project_root(events: &[Event]) -> Option<std::path::PathBuf> {
    events
        .iter()
        .find(|e| e.event_type == "session_start")
        .and_then(|e| e.payload.get("project_path"))
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
}

pub fn write_hashes(events: &[Event], event: &Event) -> Option<WriteHashes> {
    if event.event_type != "tool_result" {
        return None;
    }
    let result = event.payload.get("result")?.as_object()?;
    let after_hash = result.get("after_hash")?.as_str()?.to_string();
    let path = crate::events::call_of(events, event)
        .and_then(|e| e.payload.get("args"))
        .and_then(Value::as_object)
        .and_then(|args| args.get("path"))
        .and_then(Value::as_str)?;
    let path = if std::path::Path::new(path).is_absolute() {
        path.to_string()
    } else {
        project_root(events)
            .map(|root| root.join(path).display().to_string())
            .unwrap_or_else(|| path.to_string())
    };
    Some(WriteHashes {
        path,
        before_hash: result
            .get("before_hash")
            .and_then(Value::as_str)
            .map(str::to_string),
        after_hash,
    })
}

pub const FILES_WRITTEN: &str = "files_written";

pub fn files_written(events: &[Event], event: &Event) -> Vec<WriteHashes> {
    if let Some(one) = write_hashes(events, event) {
        return vec![one];
    }
    if event.event_type != "tool_result" {
        return Vec::new();
    }
    event
        .payload
        .get("result")
        .and_then(|result| result.get(FILES_WRITTEN))
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some(WriteHashes {
                        path: row.get("path")?.as_str()?.to_string(),
                        before_hash: row
                            .get("before_hash")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        after_hash: row.get("after_hash")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn git_before_not_recorded(events: &[Event], event: &Event) -> Option<UndoError> {
    if event.payload.get("tool").and_then(Value::as_str) != Some("Git") {
        return None;
    }
    let call = match event.event_type.as_str() {
        "tool_call" => event,
        "tool_result" => crate::events::call_of(events, event)?,
        _ => return None,
    };
    if call.payload.get("tool").and_then(Value::as_str) != Some("Git") {
        return None;
    }
    let command = call.payload.get("args")?.get("command")?.as_str()?;
    if !matches!(command, "add" | "commit" | "checkout" | "merge" | "stash") {
        return None;
    }
    let result = match event.event_type.as_str() {
        "tool_result" => event,
        _ => crate::events::result_of(events, call).unwrap_or(event),
    };
    files_written(events, result).is_empty().then(|| UndoError::GitBeforeNotRecorded {
        seq: event.seq,
        command: command.to_string(),
    })
}

pub fn undo_one(
    layout: &Layout,
    session_id: &str,
    events: &[Event],
    seq: u64,
    cascade: bool,
) -> Result<Vec<Restore>, UndoError> {
    undo_one_expecting(layout, session_id, events, seq, cascade, &mut |_| None)
}

fn undo_one_expecting(
    layout: &Layout,
    session_id: &str,
    events: &[Event],
    seq: u64,
    cascade: bool,
    expected: &mut dyn FnMut(&WriteHashes) -> Option<String>,
) -> Result<Vec<Restore>, UndoError> {
    let event = events
        .iter()
        .find(|e| e.seq == seq)
        .ok_or(UndoError::NoSuchEvent { seq })?;
    let answered = (event.event_type == "tool_call")
        .then(|| crate::events::result_of(events, event))
        .flatten();
    let written = files_written(events, answered.unwrap_or(event));
    if written.is_empty() {
        return Err(git_before_not_recorded(events, event).unwrap_or(UndoError::NotAWrite { seq }));
    }
    let project = project_root(events);
    let prepared = written
        .into_iter()
        .rev()
        .map(|hashes| {
            let expected = expected(&hashes);
            prepare_one(layout, session_id, project.as_deref(), hashes, expected, seq)
        })
        .collect::<Result<Vec<Prepared>, UndoError>>()?;
    let mut restores = Vec::new();
    for one in prepared {
        let path = one.hashes.path.clone();
        match restore_one(one, seq, cascade) {
            Ok(restore) => restores.push(restore),
            Err(why) if restores.is_empty() => return Err(why),
            Err(why) => return Err(UndoError::Partial { done: restores, path, why: Box::new(why) }),
        }
    }
    Ok(restores)
}

struct Prepared {
    hashes: WriteHashes,
    root: std::path::PathBuf,
    current: String,
    restored_bytes: Option<Vec<u8>>,
    after_hash: String,
}

fn prepare_one(layout: &Layout, session_id: &str, project: Option<&Path>, hashes: WriteHashes, expected: Option<String>, seq: u64) -> Result<Prepared, UndoError> {
    let path = Path::new(&hashes.path);
    let root = beneath_what(project, path);
    let current = hash_file(path)?.unwrap_or_default();
    if expected.is_some_and(|expected| expected != current) {
        return Err(UndoError::ChangedOutsideTheLog { path: hashes.path.clone(), seq, when: last_changed(path) });
    }
    let (restored_bytes, after_hash) = match &hashes.before_hash {
        Some(hash) if hash == BEFORE_NOT_KEPT => {
            return Err(UndoError::BeforeNotKept { path: hashes.path.clone() });
        }
        Some(hash) => {
            let bytes = crate::events::log::read_blob_within(&layout.session_cache(session_id), hash, MOST_KEPT_BEFORE_BYTES).map_err(|err| {
                if err.kind() == io::ErrorKind::FileTooLarge {
                    UndoError::BeforeTooLarge { path: hashes.path.clone(), hash: hash.clone(), cached: layout.session_blob(session_id, hash).display().to_string() }
                } else if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) {
                    UndoError::CacheMiss { hash: hash.clone() }
                } else {
                    UndoError::Io(err)
                }
            })?;
            if sha256_hex(&bytes) != *hash {
                return Err(UndoError::CacheMiss { hash: hash.clone() });
            }
            (Some(bytes), hash.clone())
        }
        None => (None, String::new()),
    };
    Ok(Prepared { hashes, root, current, restored_bytes, after_hash })
}

fn beneath_what(project: Option<&Path>, path: &Path) -> std::path::PathBuf {
    let inside = |root: &Path| {
        path.starts_with(root) || root.canonicalize().is_ok_and(|canonical| path.starts_with(canonical))
    };
    match project.filter(|root| inside(root)) {
        Some(root) => root.to_path_buf(),
        None => path.parent().unwrap_or(Path::new("/")).to_path_buf(),
    }
}

fn restore_one(one: Prepared, seq: u64, cascade: bool) -> Result<Restore, UndoError> {
    let Prepared { hashes, root, current, restored_bytes, after_hash } = one;
    let path = Path::new(&hashes.path);
    match restored_bytes {
        Some(bytes) => crate::tools::beneath::write(&root, path, &bytes)?,
        None => crate::tools::beneath::remove_beneath(&root, path)?,
    }

    Ok(Restore {
        path: hashes.path,
        restored_from_seq: seq,
        before_hash: current,
        after_hash,
        cascade,
    })
}

pub fn undone_at(events: &[Event], seq: u64) -> Option<u64> {
    let named = events.iter().find(|e| e.seq == seq)?;
    let partner = match named.event_type.as_str() {
        "tool_call" => crate::events::result_of(events, named),
        "tool_result" => crate::events::call_of(events, named),
        _ => None,
    };
    let pair: Vec<u64> = std::iter::once(seq).chain(partner.map(|e| e.seq)).collect();
    events
        .iter()
        .filter(|e| e.event_type == RESTORED_EVENT)
        .find(|e| {
            e.payload
                .get("restored_from_seq")
                .and_then(Value::as_u64)
                .is_some_and(|from| pair.contains(&from))
        })
        .map(|e| e.seq)
}

fn the_file_a_path_names(path: &str) -> std::path::PathBuf {
    std::path::Path::new(path).canonicalize().unwrap_or_else(|_| {
        let mut out = std::path::PathBuf::new();
        for part in std::path::Path::new(path).components() {
            match part {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other),
            }
        }
        out
    })
}

pub(crate) fn what_the_log_last_left(events: &[Event], path: &str, from_seq: u64) -> Option<String> {
    let file = the_file_a_path_names(path);
    let mut left = None;
    for event in events.iter().filter(|event| event.seq >= from_seq) {
        if event.event_type == RESTORED_EVENT {
            if event.payload.get("path").and_then(Value::as_str).is_some_and(|restored| the_file_a_path_names(restored) == file) {
                left = event.payload.get("after_hash").and_then(Value::as_str).map(str::to_string);
            }
            continue;
        }
        if let Some(written) = files_written(events, event).into_iter().rev().find(|written| the_file_a_path_names(&written.path) == file) {
            left = Some(written.after_hash);
        }
    }
    left
}

fn written_again_since(events: &[Event], path: &str, seq: u64) -> Option<(u64, String)> {
    let file = the_file_a_path_names(path);
    events
        .iter()
        .filter(|event| event.seq > seq && undone_at(events, event.seq).is_none())
        .find(|event| files_written(events, event).iter().any(|written| the_file_a_path_names(&written.path) == file))
        .map(|event| {
            let tool = event.payload.get("tool").and_then(Value::as_str).unwrap_or("a tool").to_string();
            (event.seq, tool)
        })
}

fn last_changed(path: &Path) -> String {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| format!(", last changed at {}", crate::events::clock::iso8601(since.as_secs() as i64)))
        .unwrap_or_else(|| ", and is not there any more".to_string())
}

pub fn changed_outside_the_log(events: &[Event], targets: &[u64], cascade: bool, force: bool) -> Result<(), UndoError> {
    for &seq in targets {
        let Some(event) = events.iter().find(|event| event.seq == seq) else {
            continue;
        };
        let answered = (event.event_type == "tool_call")
            .then(|| crate::events::result_of(events, event))
            .flatten();
        if let Some(why) = git_before_not_recorded(events, event) {
            return Err(why);
        }
        for written in files_written(events, answered.unwrap_or(event)) {
            if written.before_hash.as_deref() == Some(BEFORE_NOT_KEPT) {
                return Err(UndoError::BeforeNotKept { path: written.path });
            }
            if !cascade && let Some((later, tool)) = written_again_since(events, &written.path, answered.map_or(seq, |result| result.seq)) {
                return Err(UndoError::WrittenAgainSince { path: written.path, seq, later, tool });
            }
            let expected = what_the_log_last_left(events, &written.path, seq).unwrap_or(written.after_hash);
            let now = hash_file(Path::new(&written.path))?.unwrap_or_default();
            if now != expected && !force {
                let when = last_changed(Path::new(&written.path));
                return Err(UndoError::ChangedOutsideTheLog { path: written.path, seq, when });
            }
        }
    }
    Ok(())
}

pub fn undo_targets(events: &[Event], session_id: &str, seq: u64, cascade: bool, force: bool) -> Result<Vec<u64>, String> {
    if !cascade && let Some(at) = undone_at(events, seq) {
        return Err(format!(
            "The write at seq {seq} was already undone at seq {at}, so nothing was restored \
             again. `resolute log {session_id}` shows the restore."
        ));
    }
    let targets = if cascade {
        cascade_targets(events, seq)
    } else {
        vec![seq]
    };
    if targets.is_empty() {
        let undone = events
            .iter()
            .filter(|e| e.seq >= seq && !files_written(events, e).is_empty())
            .count();
        return Err(if undone > 0 {
            format!(
                "Every write at or after seq {seq} in session {session_id} was already \
                 undone, so nothing was restored again."
            )
        } else {
            format!("No write events at or after seq {seq} in session {session_id}.")
        });
    }
    changed_outside_the_log(events, &targets, cascade, force).map_err(|err| err.to_string())?;
    Ok(targets)
}

pub fn restore_targets(
    layout: &Layout,
    session_id: &str,
    events: &[Event],
    targets: &[u64],
    cascade: bool,
    force: bool,
    record: &mut dyn FnMut(&Restore) -> Result<(), String>,
) -> Result<Vec<Restore>, String> {
    let mut restores = Vec::new();
    let mut left_by_this_undo: std::collections::HashMap<std::path::PathBuf, String> = std::collections::HashMap::new();
    for &target in targets {
        let mut expected = |hashes: &WriteHashes| -> Option<String> {
            if force {
                return None;
            }
            Some(match left_by_this_undo.get(&the_file_a_path_names(&hashes.path)) {
                Some(left) => left.clone(),
                None => what_the_log_last_left(events, &hashes.path, target).unwrap_or_else(|| hashes.after_hash.clone()),
            })
        };
        let restored = match undo_one_expecting(layout, session_id, events, target, cascade, &mut expected) {
            Ok(restored) => restored,
            Err(UndoError::Partial { done, path, why }) => {
                for restore in &done {
                    record(restore)?;
                }
                restores.extend(done);
                return Err(UndoError::Partial { done: restores, path, why }.to_string());
            }
            Err(err) if !restores.is_empty() => {
                let path = the_path_it_stopped_at(&err).unwrap_or_else(|| format!("the write at seq {target}"));
                return Err(UndoError::Partial { done: restores, path, why: Box::new(err) }.to_string());
            }
            Err(err) => return Err(err.to_string()),
        };
        for restore in restored {
            record(&restore)?;
            left_by_this_undo.insert(the_file_a_path_names(&restore.path), restore.after_hash.clone());
            restores.push(restore);
        }
    }
    Ok(restores)
}

fn the_path_it_stopped_at(err: &UndoError) -> Option<String> {
    match err {
        UndoError::BeforeNotKept { path } | UndoError::ChangedOutsideTheLog { path, .. } | UndoError::WrittenAgainSince { path, .. } | UndoError::Partial { path, .. } => Some(path.clone()),
        _ => None,
    }
}

pub fn cascade_targets(events: &[Event], seq: u64) -> Vec<u64> {
    let mut seqs: Vec<u64> = events
        .iter()
        .filter(|e| e.seq >= seq && (!files_written(events, e).is_empty()
            || (e.event_type == "tool_result" && git_before_not_recorded(events, e).is_some())))
        .filter(|e| undone_at(events, e.seq).is_none())
        .map(|e| e.seq)
        .collect();
    seqs.reverse();
    seqs
}

pub fn cascade_notice(count: usize, from_seq: u64) -> String {
    format!(
        "Undid {count} write events from seq {from_seq} to latest. Files restored \
         in reverse order."
    )
}

pub const RESTORED_EVENT: &str = "file_restored";

pub const NO_REDO_RATIONALE: &str = "There is no redo command. The undo system stores history, not future. Redo \
     would require storing after-content separately, doubling storage for no \
     common use case. To redo, re-run the original write.";

pub fn clean_question(count: usize, size: &str) -> String {
    format!(
        "Delete {count} session{} totaling {size}?",
        if count == 1 { "" } else { "s" }
    )
}

pub fn clean_confirmation(count: usize, size: &str) -> String {
    format!("{} [y/N]", clean_question(count, size))
}

pub fn clean_report(count: usize, size: &str) -> String {
    format!(
        "Deleted {count} session{}. Freed {size} of disk.",
        if count == 1 { "" } else { "s" }
    )
}

pub const NEVER_AUTO_DELETES: &str = "session_retention_days is a hint for the operator, not an auto-deletion \
     timer. The daemon never auto-deletes sessions; run `resolute sessions clean` \
     to reclaim disk.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> (Layout, String) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-history-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        std::fs::create_dir_all(layout.session_cache("s_test")).unwrap();
        std::fs::create_dir_all(root.join("work")).unwrap();
        (layout, root.join("work").to_string_lossy().into_owned())
    }

    fn write_event(seq: u64, path: &str, before: Option<&str>, after: &str) -> Vec<Event> {
        let call_id = format!("c{seq}");
        let call = Event::new(
            seq.saturating_sub(1),
            "t",
            "s_test",
            "tool_call",
            json!({
                "tool": "Write", "call_id": call_id,
                "args": {"path": path, "content": "x"},
                "budget_remaining": {"session": 1, "turn": 1}
            })
            .as_object()
            .cloned()
            .unwrap(),
        );
        let mut result = Map::new();
        if let Some(b) = before {
            result.insert("before_hash".into(), Value::from(b));
        }
        result.insert("after_hash".into(), Value::from(after));
        let outcome = Event::new(
            seq,
            "t",
            "s_test",
            "tool_result",
            json!({
                "call_id": call_id, "tool": "Write", "success": true,
                "result": result, "duration_ms": 1, "storage": "inline"
            })
            .as_object()
            .cloned()
            .unwrap(),
        );
        vec![call, outcome]
    }

    #[test]
    fn a_missing_file_has_no_hash() {
        assert_eq!(hash_file(Path::new("/nowhere/absent")).unwrap(), None);
    }

    #[test]
    fn identical_before_states_share_one_blob() {
        let (layout, _) = fixture("dedup");
        let content = b"the same content";

        let first = cache_before_content(&layout, "s_test", content, Policy::default()).unwrap();
        let second = cache_before_content(&layout, "s_test", content, Policy::default()).unwrap();
        assert_eq!(first, second);

        let blobs = std::fs::read_dir(layout.session_cache("s_test"))
            .unwrap()
            .count();
        assert_eq!(blobs, 1);
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_cache_file_that_no_longer_holds_its_content_is_written_again() {
        let (layout, work) = fixture("rewrite");
        let content = b"what the file held";
        let file = Path::new(&work).join("before.txt");
        std::fs::write(&file, content).unwrap();
        let blob = layout.session_blob("s_test", &crate::events::log::sha256_hex(content));
        let mut kept = Vec::new();
        for (road, cache) in [
            ("from bytes", &(|| cache_before_content(&layout, "s_test", content, Policy::default()).unwrap()) as &dyn Fn() -> String),
            ("from the path", &|| cache_before_path(&layout, "s_test", &file, Policy::default()).unwrap().unwrap()),
        ] {
            cache();
            std::fs::write(&blob, "planted").unwrap();
            cache();
            kept.push((road, std::fs::read(&blob).unwrap() == content));
        }
        std::fs::remove_dir_all(layout.root()).ok();
        assert!(kept.iter().all(|(_, held)| *held), "caching the same content again left a corrupt cache file in place, so every later undo or restore refuses: {kept:?}");
    }

    #[test]
    fn a_file_cached_from_its_path_is_the_blob_its_bytes_would_make() {
        let (layout, work) = fixture("frompath");
        let file = Path::new(&work).join("before.txt");
        let content = b"what the file held\r\nbefore the write\x00\xff";
        std::fs::write(&file, content).unwrap();

        let streamed = cache_before_path(&layout, "s_test", &file, Policy::default())
            .expect("a regular file has something to keep")
            .unwrap();
        let again = cache_before_path(&layout, "s_test", &file, Policy::default()).unwrap().unwrap();
        let from_bytes = cache_before_content(&layout, "s_test", content, Policy::default()).unwrap();

        assert_eq!(streamed, from_bytes);
        assert_eq!(again, from_bytes);
        assert_eq!(std::fs::read(layout.session_blob("s_test", &streamed)).unwrap(), content);
        let left: Vec<String> = std::fs::read_dir(layout.session_cache("s_test"))
            .unwrap()
            .filter_map(|entry| entry.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        assert_eq!(left, vec![streamed.clone()], "the cache holds more than the one blob");

        assert!(cache_before_path(&layout, "s_test", Path::new(&work), Policy::default()).is_none());
        assert!(cache_before_path(&layout, "s_test", &Path::new(&work).join("absent"), Policy::default()).is_none());
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_path_swapped_for_a_link_keeps_nothing_from_where_the_link_points() {
        let (layout, work) = fixture("swappedlink");
        let work = Path::new(&work).canonicalize().unwrap();
        let outside = work.join("outside.txt");
        std::fs::write(&outside, b"outside words").unwrap();
        let checked = work.join("checked.txt");
        std::fs::write(&checked, b"ordinary words").unwrap();
        let control = cache_before_path(&layout, "s_test", &checked, Policy::default()).expect("the control: a regular file has something to keep").unwrap();
        assert_eq!(std::fs::read(layout.session_blob("s_test", &control)).unwrap(), b"ordinary words", "the control: the kept copy is not the file's bytes");
        std::fs::remove_file(&checked).unwrap();
        std::os::unix::fs::symlink(&outside, &checked).unwrap();
        let kept = cache_before_path(&layout, "s_test", &checked, Policy::default());
        let outside_blob = sha256_hex(b"outside words");
        let copied = layout.session_blob("s_test", &outside_blob).exists();
        std::fs::remove_dir_all(layout.root()).ok();
        assert!(!copied && !kept.as_ref().is_some_and(|kept| kept.is_ok()), "the before-image followed a link put where the checked file was and kept what it points to: {kept:?}");
    }

    #[test]
    fn the_cache_is_the_same_directory_the_event_spill_uses() {
        let (layout, _) = fixture("shared");
        let hash = cache_before_content(&layout, "s_test", b"x", Policy::default()).unwrap();
        assert_eq!(
            layout.session_blob("s_test", &hash),
            layout.session_cache("s_test").join(&hash)
        );
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_file_changed_between_the_undo_check_and_the_write_is_not_overwritten() {
        for edited_between in [false, true] {
            let (layout, work) = fixture(if edited_between { "toctou-edited" } else { "toctou-control" });
            let path = format!("{work}/a.txt");
            let before = cache_before_content(&layout, "s_test", b"original", Policy::default()).unwrap();
            std::fs::write(&path, b"the session's write").unwrap();
            let events = write_event(5, &path, Some(&before), &sha256_hex(b"the session's write"));
            let targets = undo_targets(&events, "s_test", 5, false, false).expect("the control failed: the undo check refused an untouched file");
            if edited_between {
                std::fs::write(&path, b"the operator's edit").unwrap();
            }
            let restored = restore_targets(&layout, "s_test", &events, &targets, false, false, &mut |_| Ok(()));
            let now = std::fs::read(&path).unwrap();
            std::fs::remove_dir_all(layout.root()).ok();
            match edited_between {
                false => assert_eq!((restored.map(|done| done.len()), now), (Ok(1), b"original".to_vec()), "the control failed: an untouched file was not undone"),
                true => {
                    let why = restored.expect_err("a file changed after the undo check was overwritten");
                    assert!(why.contains("a.txt"), "{why}");
                    assert_eq!(now, b"the operator's edit".to_vec(), "the change made after the check was overwritten");
                }
            }
        }
    }

    #[test]
    fn a_cascade_over_two_writes_to_one_file_undoes_both_after_the_adjacent_check() {
        let (layout, work) = fixture("cascade-one-file");
        let path = format!("{work}/a.txt");
        let first_before = cache_before_content(&layout, "s_test", b"original", Policy::default()).unwrap();
        let second_before = cache_before_content(&layout, "s_test", b"first write", Policy::default()).unwrap();
        std::fs::write(&path, b"second write").unwrap();
        let mut events = write_event(5, &path, Some(&first_before), &sha256_hex(b"first write"));
        events.extend(write_event(7, &path, Some(&second_before), &sha256_hex(b"second write")));
        let targets = undo_targets(&events, "s_test", 5, true, false).unwrap();
        let restored = restore_targets(&layout, "s_test", &events, &targets, true, false, &mut |_| Ok(()));
        let now = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(layout.root()).ok();
        assert_eq!(restored.map(|done| done.len()), Ok(2), "a cascade over two writes to one file stopped at the second");
        assert_eq!(now, b"original".to_vec());
    }

    #[test]
    fn a_cascade_that_stops_at_a_later_write_says_what_it_already_restored() {
        let (layout, work) = fixture("cascade-stops-part-way");
        let first = format!("{work}/a.txt");
        let second = format!("{work}/b.txt");
        let a_before = cache_before_content(&layout, "s_test", b"a as it was", Policy::default()).unwrap();
        let b_before = cache_before_content(&layout, "s_test", b"b as it was", Policy::default()).unwrap();
        std::fs::write(&first, b"a as written").unwrap();
        std::fs::write(&second, b"b as written").unwrap();
        let mut events = write_event(5, &first, Some(&a_before), &sha256_hex(b"a as written"));
        events.extend(write_event(7, &second, Some(&b_before), &sha256_hex(b"b as written")));
        let targets = undo_targets(&events, "s_test", 5, true, false).unwrap();
        std::fs::write(&first, b"edited by hand since").unwrap();
        let restored = restore_targets(&layout, "s_test", &events, &targets, true, false, &mut |_| Ok(()));
        let b_now = std::fs::read(&second).unwrap();
        let a_now = std::fs::read(&first).unwrap();
        std::fs::remove_dir_all(layout.root()).ok();
        assert_eq!(b_now, b"b as it was".to_vec(), "the control failed: the newest write was not undone before the cascade stopped");
        assert_eq!(a_now, b"edited by hand since".to_vec(), "the control failed: a file changed outside the log was overwritten");
        let said = restored.expect_err("a cascade that met a file changed outside the log went through");
        assert!(said.starts_with("Undo stopped part way") && said.contains(&second) && said.contains(&first), "a cascade that had restored a file says otherwise: {said}");
        assert!(!said.contains("Nothing was restored"), "a cascade that had restored a file says nothing was restored: {said}");
    }

    #[test]
    fn undo_restores_the_pre_write_content() {
        let (layout, work) = fixture("undo");
        let path = format!("{work}/auth.py");
        let original = b"original content";

        let before = cache_before_content(&layout, "s_test", original, Policy::default()).unwrap();
        std::fs::write(&path, b"modified content").unwrap();

        let events = write_event(5, &path, Some(&before), "after");
        let restore = undo_one(&layout, "s_test", &events, 5, false)
            .unwrap()
            .remove(0);

        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(restore.restored_from_seq, 5);
        assert_eq!(restore.after_hash, before);
        assert!(!restore.cascade);
        std::fs::remove_dir_all(layout.root()).ok();
    }

    fn started_in(project: &str, mut events: Vec<Event>) -> Vec<Event> {
        let start = Event::new(
            0,
            "t",
            "s_test",
            "session_start",
            json!({"project_path": project, "model_id": "m", "config_snapshot": {}})
                .as_object()
                .cloned()
                .unwrap(),
        );
        events.insert(0, start);
        events
    }

    #[test]
    fn undo_keeps_the_permissions_the_file_has() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, work) = fixture("undo-mode");
        let path = format!("{work}/run.sh");
        let before = cache_before_content(&layout, "s_test", b"#!/bin/sh\necho before\n", Policy::default()).unwrap();
        std::fs::write(&path, b"#!/bin/sh\necho after\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let events = started_in(&work, write_event(5, &path, Some(&before), "after"));
        undo_one(&layout, "s_test", &events, 5, false).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(std::fs::read(&path).unwrap(), b"#!/bin/sh\necho before\n");
        std::fs::remove_dir_all(layout.root()).ok();
        assert_eq!(mode, 0o755, "undo left the script it restored mode {mode:o}");
    }

    #[test]
    fn undo_does_not_write_or_remove_through_a_link_that_now_leads_out_of_the_project() {
        let (layout, work) = fixture("undo-link");
        let elsewhere = layout.root().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("notes.txt"), b"the operator's own file").unwrap();
        std::fs::write(elsewhere.join("made.txt"), b"theirs too").unwrap();
        std::fs::create_dir_all(format!("{work}/sub")).unwrap();
        let written = format!("{work}/sub/notes.txt");
        let created = format!("{work}/sub/made.txt");
        let before = cache_before_content(&layout, "s_test", b"what the agent replaced", Policy::default()).unwrap();
        std::fs::remove_dir_all(format!("{work}/sub")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, format!("{work}/sub")).unwrap();

        let rewrite = started_in(&work, write_event(5, &written, Some(&before), "after"));
        let rewritten = undo_one(&layout, "s_test", &rewrite, 5, false);
        let removal = started_in(&work, write_event(7, &created, None, "after"));
        let removed = undo_one(&layout, "s_test", &removal, 7, false);
        let notes = std::fs::read(elsewhere.join("notes.txt")).unwrap();
        let made = elsewhere.join("made.txt").exists();
        std::fs::remove_dir_all(layout.root()).ok();

        assert!(rewritten.is_err(), "undo wrote through a link out of the project");
        assert_eq!(notes, b"the operator's own file");
        assert!(removed.is_err(), "undo removed a file through a link out of the project");
        assert!(made, "undo removed a file outside the project");
    }

    #[test]
    fn the_restore_before_hash_is_the_files_state_at_restore_time() {
        let (layout, work) = fixture("restore-hash");
        let path = format!("{work}/x.txt");
        let before = cache_before_content(&layout, "s_test", b"v1", Policy::default()).unwrap();
        std::fs::write(&path, b"v2-but-then-edited-again").unwrap();

        let events = write_event(3, &path, Some(&before), "whatever");
        let restore = undo_one(&layout, "s_test", &events, 3, false)
            .unwrap()
            .remove(0);
        assert_eq!(restore.before_hash, sha256_hex(b"v2-but-then-edited-again"));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_before_hash_that_names_a_place_outside_the_cache_is_never_opened() {
        let (layout, work) = fixture("outside-hash");
        let path = format!("{work}/x.txt");
        std::fs::write(&path, b"current").unwrap();
        let outside = layout.root().join("outside-of-the-cache");
        std::fs::create_dir_all(&outside).unwrap();
        let climbing = "../../../outside-of-the-cache";
        let reached = layout.session_blob("s_test", climbing).canonicalize().ok() == outside.canonicalize().ok();
        let err = undo_one(&layout, "s_test", &write_event(2, &path, Some(climbing), "after"), 2, false).expect_err("an undo through a climbing hash went ahead");
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(layout.root()).ok();
        assert!(reached, "the control failed: the climbing hash does not lead to the planted folder");
        assert_eq!(kept, b"current", "the undo touched the file");
        assert!(matches!(err, UndoError::CacheMiss { .. }), "a before_hash that is not a content hash was opened outside the session cache: {err:?}");
    }

    #[test]
    fn a_before_content_that_is_a_pipe_is_a_cache_miss_and_does_not_hang_the_undo() {
        use std::os::unix::fs::OpenOptionsExt;
        let (layout, work) = fixture("pipe-blob");
        let path = format!("{work}/x.txt");
        std::fs::write(&path, b"current").unwrap();
        let hash = sha256_hex(b"what was there before");
        let pipe = layout.session_blob("s_test", &hash);
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success(), "the control failed: no pipe was made");
        let (said, heard) = std::sync::mpsc::channel();
        let (undo_layout, events) = (layout.clone(), write_event(2, &path, Some(&hash), "after"));
        std::thread::spawn(move || { let _ = said.send(undo_one(&undo_layout, "s_test", &events, 2, false).map(|_| ())); });
        let answered = heard.recv_timeout(std::time::Duration::from_secs(5));
        if answered.is_err() { let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe); }
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(layout.root()).ok();
        assert_eq!(kept, b"current", "the undo touched the file");
        assert!(matches!(answered, Ok(Err(UndoError::CacheMiss { .. }))), "an undo whose before-content is a pipe in the session cache blocked on it or read it: {answered:?}");
    }

    #[test]
    fn a_before_content_past_the_bound_is_neither_kept_nor_read_back() {
        let written_if_the_bound_fails = 2 * (MOST_KEPT_BEFORE_BYTES + 1);
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).expect("fixture free space cannot be measured") < 10_000_000_000 + written_if_the_bound_fails {
            crate::enforcement::stood_down("bounded before-content", Some("the fixture filesystem has less than 10 GB free beyond the copy and the restore this row writes only if the bound fails; the operator must free space before measuring"), "this filtered library test after the operator frees scratch space");
            return;
        }
        let (layout, work) = fixture("bounded-before");
        let over = MOST_KEPT_BEFORE_BYTES + 1;
        let large = format!("{work}/large.bin");
        std::fs::File::create(&large).unwrap().set_len(over).unwrap();
        let small = format!("{work}/small.txt");
        std::fs::write(&small, b"small").unwrap();
        let kept_small = cache_before_path(&layout, "s_test", Path::new(&small), Policy::default());
        let kept_large = cache_before_path(&layout, "s_test", Path::new(&large), Policy::default());
        let cached: Vec<_> = std::fs::read_dir(layout.session_cache("s_test")).unwrap().flatten().filter(|entry| entry.metadata().is_ok_and(|held| held.len() > MOST_KEPT_BEFORE_BYTES)).collect();
        let hash = crate::events::log::sha256_hex_of(std::io::Read::take(std::io::repeat(0), over)).unwrap();
        std::fs::File::create(layout.session_blob("s_test", &hash)).unwrap().set_len(over).unwrap();
        let target = format!("{work}/x.txt");
        std::fs::write(&target, b"current").unwrap();
        let undone = undo_one(&layout, "s_test", &write_event(2, &target, Some(&hash), "after"), 2, false);
        let left = std::fs::metadata(&target).map(|held| held.len()).unwrap_or_default();
        let absent = crate::events::log::sha256_hex_of(&b"never cached"[..]).unwrap();
        let missing = undo_one(&layout, "s_test", &write_event(3, &target, Some(&absent), "after"), 3, false);
        std::fs::remove_dir_all(layout.root()).ok();
        assert!(matches!(missing, Err(UndoError::CacheMiss { .. })), "the control failed: a before-content missing from the cache is no longer a cache miss: {missing:?}");
        assert!(kept_small.as_ref().is_some_and(|kept| kept.is_ok()), "the control failed: a small before-content was not kept: {kept_small:?}");
        assert!(kept_large.as_ref().is_some_and(|kept| kept.is_err()) && cached.is_empty(), "a before-content past the bound was copied into the session cache: {kept_large:?}");
        assert!(matches!(undone, Err(UndoError::BeforeTooLarge { .. })) && left == 7, "undo read a cached before-content past the bound whole and wrote it back ({left} bytes left): {undone:?}");
        let said = undone.map(|_| String::new()).unwrap_or_else(|err| err.to_string());
        assert!(said.contains("larger than the 200 MiB") && said.contains(&hash) && said.contains("by hand") && said.contains(&format!("over {target}")) && !said.contains("partially deleted"), "an undo refused for the size of its before-content blamed a deleted session or named no fix: {said}");
    }

    #[test]
    fn a_cache_miss_fails_without_touching_the_file() {
        let (layout, work) = fixture("miss");
        let path = format!("{work}/x.txt");
        std::fs::write(&path, b"current").unwrap();

        let events = write_event(2, &path, Some("deadbeef"), "after");
        let err = undo_one(&layout, "s_test", &events, 2, false)
            .expect_err("should fail");

        assert!(matches!(err, UndoError::CacheMiss { .. }));
        assert_eq!(
            err.to_string(),
            "Cannot undo: before-content not found in cache. The session may have \
             been partially deleted."
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"current", "file untouched");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn undoing_a_file_creation_removes_the_file() {
        let (layout, work) = fixture("creation");
        let path = format!("{work}/new.txt");
        std::fs::write(&path, b"created").unwrap();

        let events = write_event(1, &path, None, "after");
        undo_one(&layout, "s_test", &events, 1, false).unwrap();
        assert!(!Path::new(&path).exists());
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_write_named_by_the_seq_of_its_call_is_undone() {
        let (layout, work) = fixture("by-call");
        let path = format!("{work}/named.txt");
        std::fs::write(&path, b"created").unwrap();
        let events = write_event(2, &path, None, "after");
        assert_eq!(events[0].event_type, "tool_call", "the control failed: seq 1 is not the call");
        undo_one(&layout, "s_test", &events, 1, false)
            .expect("a write named by its call was not undone");
        assert!(!Path::new(&path).exists(), "the write named by its call was not undone");

        let read = vec![
            Event::new(1, "t", "s_test", "tool_call", json!({"tool": "Read", "call_id": "r1", "args": {"path": path}, "budget_remaining": {"session": 1, "turn": 1}}).as_object().cloned().unwrap()),
            Event::new(2, "t", "s_test", "tool_result", json!({"call_id": "r1", "tool": "Read", "success": true, "result": {"content": "x"}, "duration_ms": 1, "storage": "inline"}).as_object().cloned().unwrap()),
        ];
        assert!(
            matches!(undo_one(&layout, "s_test", &read, 1, false), Err(UndoError::NotAWrite { seq: 1 })),
            "the control failed: the call of a read was undone as a write"
        );
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn undoing_a_non_write_event_is_refused() {
        let (layout, _) = fixture("not-a-write");
        let events = vec![Event::new(
            1,
            "t",
            "s_test",
            "user_msg",
            json!({"content": "hi", "storage": "inline"})
                .as_object()
                .cloned()
                .unwrap(),
        )];
        assert!(matches!(
            undo_one(&layout, "s_test", &events, 1, false),
            Err(UndoError::NotAWrite { seq: 1 })
        ));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn undoing_a_seq_that_does_not_exist_is_refused() {
        let (layout, _) = fixture("no-seq");
        assert!(matches!(
            undo_one(&layout, "s_test", &[], 99, false),
            Err(UndoError::NoSuchEvent { seq: 99 })
        ));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn cascade_undoes_latest_first() {
        let events = [
            write_event(3, "a.txt", Some("h1"), "h2"),
            write_event(5, "a.txt", Some("h2"), "h3"),
            write_event(7, "b.txt", Some("h4"), "h5"),
        ]
        .concat();
        assert_eq!(cascade_targets(&events, 3), vec![7, 5, 3]);
    }

    #[test]
    fn cascade_ignores_events_before_the_start_seq() {
        let events = [
            write_event(1, "a.txt", Some("h0"), "h1"),
            write_event(5, "a.txt", Some("h1"), "h2"),
        ]
        .concat();
        assert_eq!(cascade_targets(&events, 5), vec![5]);
    }

    #[test]
    fn cascade_skips_non_write_events() {
        let mut events = write_event(2, "a.txt", Some("h1"), "h2");
        events.push(Event::new(
            3,
            "t",
            "s_test",
            "user_msg",
            json!({"content": "hi", "storage": "inline"})
                .as_object()
                .cloned()
                .unwrap(),
        ));
        assert_eq!(cascade_targets(&events, 2), vec![2]);
    }

    #[test]
    fn a_real_cascade_restores_each_file_to_its_own_pre_write_state() {
        let (layout, work) = fixture("cascade-real");
        let path = format!("{work}/a.txt");

        let v1 = cache_before_content(&layout, "s_test", b"v1", Policy::default()).unwrap();
        let v2 = cache_before_content(&layout, "s_test", b"v2", Policy::default()).unwrap();
        std::fs::write(&path, b"v3").unwrap();

        let events = [
            write_event(3, &path, Some(&v1), &v2),
            write_event(5, &path, Some(&v2), "h3"),
        ]
        .concat();

        for seq in cascade_targets(&events, 3) {
            undo_one(&layout, "s_test", &events, seq, true).unwrap();
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"v1");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_later_write_to_the_same_file_under_another_form_of_its_path_is_seen() {
        let (layout, _) = fixture("same-file-forms");
        let dir = layout.root().join("work");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let file = dir.join("src").join("a.rs");
        std::fs::write(&file, "later").unwrap();
        let wrote = |seq: u64, path: String, before: &str, after: &str| {
            Event::new(
                seq,
                "t",
                "s_test",
                "tool_result",
                json!({
                    "call_id": format!("c{seq}"), "tool": "Bash", "success": true,
                    "result": {FILES_WRITTEN: [{"path": path, "before_hash": sha256_hex(before.as_bytes()), "after_hash": sha256_hex(after.as_bytes())}]}
                })
                .as_object()
                .cloned()
                .unwrap(),
            )
        };
        let events = vec![
            wrote(3, file.display().to_string(), "first", "earlier"),
            wrote(5, dir.join(".").join("src").join("..").join("src").join("a.rs").display().to_string(), "earlier", "later"),
        ];
        let refused = changed_outside_the_log(&events, &[3], false, false);
        std::fs::remove_dir_all(layout.root()).ok();
        assert!(
            matches!(refused, Err(UndoError::WrittenAgainSince { later: 5, .. })),
            "a later write recorded under another form of the same path was not seen, so the undo would throw it away: {refused:?}"
        );
    }

    #[test]
    fn a_call_that_wrote_several_files_is_undone_file_by_file() {
        let (layout, _) = fixture("several");
        let dir = layout.root().join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("a.txt");
        let second = dir.join("b.txt");
        let old_a = cache_before_content(&layout, "s_test", b"old a", Policy::default()).unwrap();
        std::fs::write(&first, "new a").unwrap();
        std::fs::write(&second, "created").unwrap();
        let result = Event::new(
            7,
            "t",
            "s_test",
            "tool_result",
            json!({
                "call_id": "c7", "tool": "Bash", "success": true,
                "result": {FILES_WRITTEN: [
                    {"path": first.display().to_string(), "before_hash": old_a, "after_hash": sha256_hex(b"new a")},
                    {"path": second.display().to_string(), "before_hash": null, "after_hash": sha256_hex(b"created")}
                ]}
            })
            .as_object()
            .cloned()
            .unwrap(),
        );
        let events = vec![result];
        assert_eq!(cascade_targets(&events, 1), vec![7]);
        let restored = undo_one(&layout, "s_test", &events, 7, false).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(std::fs::read(&first).unwrap(), b"old a");
        assert!(!second.exists(), "a file the call created survived its undo");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_write_that_fails_part_way_names_the_files_already_restored() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, _) = fixture("several-write-fails");
        let dir = layout.root().join("work");
        let locked = dir.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        let first = dir.join("a.txt");
        let second = locked.join("b.txt");
        let old_a = cache_before_content(&layout, "s_test", b"old a", Policy::default()).unwrap();
        let old_b = cache_before_content(&layout, "s_test", b"old b", Policy::default()).unwrap();
        std::fs::write(&first, "new a").unwrap();
        std::fs::write(&second, "new b").unwrap();
        std::fs::set_permissions(&second, std::fs::Permissions::from_mode(0o444)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = Event::new(
            7,
            "t",
            "s_test",
            "tool_result",
            json!({
                "call_id": "c7", "tool": "Bash", "success": true,
                "result": {FILES_WRITTEN: [
                    {"path": second.display().to_string(), "before_hash": old_b, "after_hash": sha256_hex(b"new b")},
                    {"path": first.display().to_string(), "before_hash": old_a, "after_hash": sha256_hex(b"new a")}
                ]}
            })
            .as_object()
            .cloned()
            .unwrap(),
        );
        let answered = undo_one(&layout, "s_test", &[result], 7, false);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let a_now = std::fs::read(&first).unwrap();
        std::fs::remove_dir_all(layout.root()).ok();
        assert_eq!(a_now, b"old a", "the control failed: the first file was not restored before the second failed");
        match answered {
            Err(UndoError::Partial { done, path, .. }) => {
                assert_eq!(done.iter().map(|r| r.path.clone()).collect::<Vec<_>>(), vec![first.display().to_string()]);
                assert_eq!(path, second.display().to_string());
            }
            other => panic!("a restore that stopped part way did not name what it had already restored: {other:?}"),
        }
    }

    #[test]
    fn a_call_whose_second_file_cannot_be_restored_changes_no_file() {
        let (layout, _) = fixture("several-one-missing");
        let dir = layout.root().join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("a.txt");
        let present = dir.join("b.txt");
        let tampered = dir.join("c.txt");
        let old_b = cache_before_content(&layout, "s_test", b"old b", Policy::default()).unwrap();
        let claimed_c = sha256_hex(b"old c");
        std::fs::write(layout.session_blob("s_test", &claimed_c), b"not old c").unwrap();
        std::fs::write(&missing, "new a").unwrap();
        std::fs::write(&present, "new b").unwrap();
        std::fs::write(&tampered, "new c").unwrap();
        let entry = |path: &std::path::Path, before: &str, after: &[u8]| {
            json!({"path": path.display().to_string(), "before_hash": before, "after_hash": sha256_hex(after)})
        };
        let call = |seq: u64, files: Vec<Value>| {
            vec![Event::new(
                seq,
                "t",
                "s_test",
                "tool_result",
                json!({"call_id": format!("c{seq}"), "tool": "Bash", "success": true, "result": {FILES_WRITTEN: files}})
                    .as_object()
                    .cloned()
                    .unwrap(),
            )]
        };

        let events = call(7, vec![entry(&missing, "deadbeef", b"new a"), entry(&present, &old_b, b"new b")]);
        let err = undo_one(&layout, "s_test", &events, 7, false).expect_err("a missing blob must refuse the undo");
        assert!(matches!(err, UndoError::CacheMiss { .. }));
        assert_eq!(std::fs::read(&present).unwrap(), b"new b", "a file was restored by an undo that failed");
        assert_eq!(std::fs::read(&missing).unwrap(), b"new a");

        let events = call(8, vec![entry(&tampered, &claimed_c, b"new c")]);
        let err = undo_one(&layout, "s_test", &events, 8, false).expect_err("a blob that is not its hash must refuse the undo");
        assert!(matches!(err, UndoError::CacheMiss { .. }));
        assert_eq!(std::fs::read(&tampered).unwrap(), b"new c", "a blob whose bytes are not its name was written back");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn the_restore_payload_validates_against_the_event_schema() {
        let restore = Restore {
            path: "src/auth.py".into(),
            restored_from_seq: 5,
            before_hash: "aaa".into(),
            after_hash: "bbb".into(),
            cascade: true,
        };
        let event = Event::new(9, "t", "s_test", RESTORED_EVENT, restore.to_payload());
        assert_eq!(crate::events::validate(&event), Ok(()));
        assert_eq!(event.payload["cascade"], true);
    }

    #[test]
    fn the_notices_are_the_declared_sentences() {
        let restore = Restore {
            path: "src/auth.py".into(),
            restored_from_seq: 5,
            before_hash: "a".into(),
            after_hash: "b".into(),
            cascade: false,
        };
        assert_eq!(
            restore.notice(),
            "Undid write at seq 5. File `src/auth.py` restored to pre-write state."
        );
        assert_eq!(
            cascade_notice(3, 5),
            "Undid 3 write events from seq 5 to latest. Files restored in reverse order."
        );
    }

    #[test]
    fn restores_are_never_cached_so_there_can_be_no_redo() {
        assert!(NO_REDO_RATIONALE.contains("no redo command"));
        assert!(NO_REDO_RATIONALE.contains("re-run the original write"));
    }

    #[test]
    fn undoing_does_not_add_a_blob_to_the_cache() {
        let (layout, work) = fixture("no-redo-blob");
        let path = format!("{work}/x.txt");
        let before = cache_before_content(&layout, "s_test", b"v1", Policy::default()).unwrap();
        std::fs::write(&path, b"v2").unwrap();
        let blobs_before = std::fs::read_dir(layout.session_cache("s_test"))
            .unwrap()
            .count();

        let events = write_event(1, &path, Some(&before), "h");
        undo_one(&layout, "s_test", &events, 1, false).unwrap();

        let blobs_after = std::fs::read_dir(layout.session_cache("s_test"))
            .unwrap()
            .count();
        assert_eq!(blobs_after, blobs_before, "a restore must not be cached");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn the_clean_command_confirms_before_deleting() {
        assert_eq!(
            clean_confirmation(4, "1.2GB"),
            "Delete 4 sessions totaling 1.2GB? [y/N]"
        );
        assert!(
            clean_confirmation(1, "5MB").ends_with("[y/N]"),
            "deny by default"
        );
    }

    #[test]
    fn the_daemon_never_auto_deletes() {
        assert!(NEVER_AUTO_DELETES.contains("never auto-deletes"));
        assert!(NEVER_AUTO_DELETES.contains("resolute sessions clean"));
        assert_eq!(
            clean_report(4, "1.2GB"),
            "Deleted 4 sessions. Freed 1.2GB of disk."
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn file_hashes_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"saved bytes", |path| {
            assert_eq!(hash_file(path).map_err(|why| why.to_string())?, Some(sha256_hex(b"saved bytes")));
            Ok(())
        });
    }

    #[test]
    fn before_content_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"saved bytes", |path| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            let result = cache_before_path(&layout, "sample", path, Policy::default()).expect("an existing path");
            assert_eq!(result.map_err(|why| why.to_string())?, sha256_hex(b"saved bytes"));
            Ok(())
        });
    }
}
