#[cfg(test)]
std::thread_local! { static ALLOCATED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
struct AllocationMeter;

#[cfg(test)]
unsafe impl std::alloc::GlobalAlloc for AllocationMeter {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let pointer = unsafe { std::alloc::GlobalAlloc::alloc(&std::alloc::System, layout) };
        if !pointer.is_null() { let _ = ALLOCATED_BYTES.try_with(|bytes| bytes.set(bytes.get().saturating_add(layout.size()))); }
        pointer
    }
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let pointer = unsafe { std::alloc::GlobalAlloc::alloc_zeroed(&std::alloc::System, layout) };
        if !pointer.is_null() { let _ = ALLOCATED_BYTES.try_with(|bytes| bytes.set(bytes.get().saturating_add(layout.size()))); }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::GlobalAlloc::dealloc(&std::alloc::System, pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        let pointer = unsafe { std::alloc::GlobalAlloc::realloc(&std::alloc::System, pointer, layout, size) };
        if !pointer.is_null() { let _ = ALLOCATED_BYTES.try_with(|bytes| bytes.set(bytes.get().saturating_add(size))); }
        pointer
    }
}

#[cfg(test)]
#[global_allocator]
static ALLOCATION_METER: AllocationMeter = AllocationMeter;

#[cfg(test)]
pub(crate) fn allocated_bytes_for_test() -> usize { ALLOCATED_BYTES.with(std::cell::Cell::get) }

#[cfg(test)]
std::thread_local! { static WHOLE_HISTORY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
pub(crate) fn whole_history_reads_for_test() -> usize { WHOLE_HISTORY_READS.with(std::cell::Cell::get) }

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Event, ParseError, ValidationError, validate};
use crate::storage::perms::{Class, Policy};
use crate::storage::{Layout, atomic};

pub const DEFAULT_INLINE_THRESHOLD_BYTES: usize = 4096;

pub fn threshold_from_config(config: &crate::config::Config) -> usize {
    config
        .get("event_payload_inline_threshold_bytes")
        .and_then(|entry| entry.node.as_integer())
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(DEFAULT_INLINE_THRESHOLD_BYTES)
}

fn file_bytes(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn highest_seq(events_path: &Path) -> u64 {
    atomic::read_lines(events_path)
        .map(|result| {
            result
                .lines
                .iter()
                .filter_map(|line| super::chain::seq_of(line))
                .map(|seq| seq + 1)
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

fn content_field(event_type: &str) -> Option<&'static str> {
    match event_type {
        "user_msg" | "model_turn" | "stub_retrieved" => Some("content"),
        "tool_result" => Some("result"),
        _ => None,
    }
}

fn content_bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::String(text) => text.as_bytes().to_vec(),
        other => other.to_string().into_bytes(),
    }
}

pub const SPILLED_BYTES: &str = "spilled_bytes";

fn emptied(value: &Value, bytes: usize) -> Value {
    match value {
        Value::String(_) => Value::from(""),
        Value::Array(_) => Value::Array(Vec::new()),
        _ => {
            let mut placeholder = serde_json::Map::new();
            placeholder.insert(SPILLED_BYTES.into(), Value::from(bytes));
            Value::Object(placeholder)
        }
    }
}

#[derive(Debug)]
pub enum LogError {
    Validation(ValidationError),
    Parse { line: usize, source: ParseError },
    Io(io::Error),
    MissingBlob { hash: String },
    CorruptBlob { hash: String, actual: String },
    RedactionFailure { kind: String, message: String },
    UnreachableState { from: String, to: String },
}

impl std::fmt::Display for LogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LogError::Validation(err) => write!(f, "{err}"),
            LogError::Parse { line, source } => {
                write!(f, "event log line {line}: {source}")
            }
            LogError::Io(err) => write!(f, "{err}"),
            LogError::MissingBlob { hash } => write!(
                f,
                "event payload spilled to blob {hash}, which is not in the session cache"
            ),
            LogError::CorruptBlob { hash, actual } => write!(
                f,
                "blob {hash} hashes to {actual}: the content does not match its name"
            ),
            LogError::RedactionFailure { kind, message } => write!(
                f,
                "{message} (survived: {kind})"
            ),
            LogError::UnreachableState { from, to } => write!(
                f,
                "a session in `{from}` does not reach `{to}`, so ending it there would \
                 record a state it never entered"
            ),
        }
    }
}

pub const UNCLASSIFIED_RECORD_REPAIR: &str = "The operator preserves the session record and checks the named failure, filesystem access and free byte/inode reserves. Repair only the cause the diagnostic establishes. If unclear, report it to the Resolute maintainer before continuing.";

impl LogError {
    pub fn remedy(&self) -> &'static str {
        match self {
            Self::Io(error) if matches!(error.raw_os_error(), Some(libc::ENOSPC) | Some(libc::EDQUOT)) => "The operator frees disk space or quota on the session log's filesystem outside this session before continuing.",
            Self::Io(error) if error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(libc::EROFS) => "The operator restores the daemon account's access to the session log and a writable filesystem before continuing.",
            Self::Parse { .. } | Self::MissingBlob { .. } | Self::CorruptBlob { .. } => "The operator must preserve and review the session record and its cache before restoring history from a trusted backup. If the cause is unclear, report the diagnostic to the Resolute maintainer; do not append around damaged history.",
            Self::Io(_) => "Stop this session. The operator checks the diagnostic, log filesystem access, free byte and inode reserves, and session history. If the cause remains unclear, preserve the record and report the diagnostic to the Resolute maintainer before continuing.",
            _ => "Stop this session. The operator preserves the diagnostic and reports this recording fault to the Resolute maintainer. Do not bypass validation, redaction or session state checks.",
        }
    }
}
impl std::error::Error for LogError {}

impl From<io::Error> for LogError {
    fn from(err: io::Error) -> LogError {
        LogError::Io(err)
    }
}

impl From<ValidationError> for LogError {
    fn from(err: ValidationError) -> LogError {
        LogError::Validation(err)
    }
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    digest_in_hex(sha256(bytes))
}

fn digest_in_hex(digest: [u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
std::thread_local! { static HASHED_FOR_TEST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

pub struct Sha256Reader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: io::Read> Sha256Reader<R> {
    pub fn hashing(inner: R) -> Sha256Reader<R> {
        Sha256Reader { inner, hasher: Sha256::new() }
    }

    pub fn sha256_hex_so_far(self) -> String {
        digest_in_hex(self.hasher.finalize().into())
    }
}

impl<R: io::Read> io::Read for Sha256Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        #[cfg(test)]
        HASHED_FOR_TEST.with(|count| count.set(count.get() + read as u64));
        self.hasher.update(&buf[..read]);
        Ok(read)
    }
}

pub fn sha256_hex_of(source: impl io::Read) -> io::Result<String> {
    let mut hashing = Sha256Reader::hashing(source);
    io::copy(&mut hashing, &mut io::sink())?;
    Ok(hashing.sha256_hex_so_far())
}

#[cfg(test)]
thread_local! {
    static PARSED_ON_THIS_THREAD: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn lines_parsed_on_this_thread() -> u64 {
    PARSED_ON_THIS_THREAD.with(std::cell::Cell::get)
}

pub struct EventLog {
    session_id: String,
    events_path: PathBuf,
    cache_dir: PathBuf,
    policy: Policy,
    threshold: usize,
    next_seq: u64,
    history_floor: std::sync::atomic::AtomicU64,
    redactor: crate::sandbox::redaction::Redactor,
    starts_a_chain: bool,
    cabinet: Option<(crate::context::cabinet::Cabinet, Layout)>,
    chain: super::chain::Chain,
    write_fault: Option<String>,
    log_bytes: u64,
    parsed: std::sync::Mutex<Parsed>,
}

#[derive(Default)]
struct Parsed {
    file: Option<(u64, u64, Option<std::time::SystemTime>)>,
    bytes: u64,
    last_line: Vec<u8>,
    unreadable: usize,
    invalid: bool,
    events: Vec<Event>,
    digests: Vec<super::chain::LineDigest>,
    torn_tail: bool,
    argument_blobs: std::collections::BTreeMap<String, (u64, u64, u64, i64, i64)>,
}

fn argument_blob_stamp(path: &Path) -> io::Result<(u64, u64, u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() { return Err(io::Error::other("The argument blob is not a regular file. The operator must restore the trusted session cache before continuing.")); }
    Ok((meta.dev(), meta.ino(), meta.len(), meta.ctime(), meta.ctime_nsec()))
}

fn argument_blob_names(event: &Event) -> Vec<&str> {
    let mut names = Vec::new();
    if event.event_type == "tool_call" && let Some(hash) = event.payload.get("args_blob_hash").and_then(Value::as_str) { names.push(hash); }
    if event.event_type == "model_turn" {
        if let Some(hash) = event.payload.get("provider_content_blob_hash").and_then(Value::as_str) { names.push(hash); }
        if let Some(calls) = event.payload.get("tool_calls").and_then(Value::as_array) {
            for call in calls { if let Some(hash) = call.get("args_blob_hash").and_then(Value::as_str) { names.push(hash); } }
        }
    }
    names
}

impl EventLog {
    pub fn open(
        layout: &Layout,
        session_id: &str,
        policy: Policy,
        threshold: usize,
    ) -> Result<EventLog, LogError> {
        let events_path = layout.session_events(session_id);
        let cache_dir = layout.session_cache(session_id);
        if !events_path.exists() { crate::sandbox::disk::require_write(layout.root(), 4096, None)?; }
        std::fs::create_dir_all(&cache_dir)?;

        let next_seq = match atomic::read_lines(&events_path) {
            Ok(result) => result
                .lines
                .iter()
                .filter_map(|line| Event::from_json(line).ok())
                .map(|event| event.seq + 1)
                .max()
                .unwrap_or(0),
            Err(err) if err.kind() == io::ErrorKind::NotFound => 0,
            Err(err) => return Err(LogError::Io(err)),
        };

        let chain = super::chain::Chain::beside(&events_path);
        let events_path_for_size = events_path.clone();
        Ok(EventLog {
            session_id: session_id.to_string(),
            events_path,
            cache_dir,
            policy,
            threshold,
            next_seq,
            history_floor: std::sync::atomic::AtomicU64::new(next_seq),
            redactor: crate::sandbox::redaction::Redactor::new(),
            starts_a_chain: true,
            cabinet: None,
            chain,
            write_fault: None,
            log_bytes: file_bytes(&events_path_for_size),
            parsed: std::sync::Mutex::new(Parsed::default()),
        })
    }

    pub fn leave_an_unchained_log_unchained(&mut self) {
        self.starts_a_chain = false;
    }

    pub fn set_redactor(&mut self, redactor: crate::sandbox::redaction::Redactor) {
        self.redactor = redactor;
    }

    pub fn set_cabinet(&mut self, cabinet: crate::context::cabinet::Cabinet, layout: Layout) {
        self.cabinet = Some((cabinet, layout));
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn path(&self) -> &Path {
        &self.events_path
    }

    pub fn take_write_fault(&mut self) -> Option<String> {
        self.write_fault.take()
    }

    pub fn append(&mut self, mut event: Event) -> Result<Event, LogError> {
        if matches!(event.event_type.as_str(), "tool_call" | "model_turn") {
            self.with_events(|_| ())?;
        }
        let guard = crate::storage::lock::exclusive(&self.events_path);
        let unlocked = !guard.was_taken();
        if file_bytes(&self.events_path) != self.log_bytes {
            self.next_seq = self.next_seq.max(highest_seq(&self.events_path));
        }
        event.seq = self.next_seq;
        crate::sandbox::redaction::redact_event(&self.redactor, &mut event);
        let composed = event.to_json();
        if let Err(message) = crate::sandbox::redaction::verify_line(&self.redactor, &composed) {
            let kind = self
                .redactor
                .survives(&composed)
                .unwrap_or_else(|| "unknown".to_string());
            return Err(LogError::RedactionFailure { kind, message });
        }
        if self.starts_a_chain || self.chain.has_a_file() {
            self.chain.prepare_append(&self.events_path).map_err(|why| io::Error::new(why.kind(), format!("{why} Repair or review the session record before continuing. Manual: Imported session history.")))?;
        }
        self.spill_if_oversized(&mut event)?;
        validate(&event)?;
        self.spill_arguments(&mut event)?;
        validate(&event)?;

        let line = event.to_json();
        let _reserve = crate::sandbox::disk::reserve_write(&self.events_path, line.len() as u64 + 1, None).map_err(|why| io::Error::other(format!("THIS session cannot continue recording below the free-disk reserve: {why}. The operator must free data-root space outside this session in their own shell, then resume THIS session; in-session tool calls require an audit append and cannot repair this refusal; the operator may adjust limits.free_disk_reserve_mb or limits.free_disk_reserve_inodes in user configuration.")))?;
        if let Err(source) = Event::from_json(&line) {
            return Err(LogError::Parse {
                line: file_lines(&self.events_path) + 1,
                source,
            });
        }
        if !unlocked {
            match atomic::cut_a_torn_tail(&self.events_path)? {
                atomic::TornTail::None => {}
                atomic::TornTail::Cut { bytes, not_kept: None } => {
                    self.write_fault = Some(format!(
                        "The last line of {} was cut short by an interrupted write and never read as an event; its {bytes} bytes were removed before the next record and kept in {}.",
                        self.events_path.display(),
                        atomic::torn_tail_path(&self.events_path).display()
                    ));
                }
                atomic::TornTail::Cut { bytes, not_kept: Some(why) } => {
                    self.write_fault = Some(format!(
                        "The last line of {} was cut short by an interrupted write and never read as an event; its {bytes} bytes were removed before the next record and could not be kept: {why}",
                        self.events_path.display()
                    ));
                }
            }
        }
        let pending_fault = if unlocked {
            None
        } else {
            match self.chain.hold_append(&self.events_path, &event, &line, self.policy) {
                Ok(_) => None,
                Err(why) => Some(format!("The pre-append receipt beside {} could not be stored ({why}). The event is still written and chained, but an interrupted chain write cannot be repaired automatically without that receipt.", self.events_path.display())),
            }
        };
        atomic::append_line(&self.events_path, &line, self.policy)?;
        self.next_seq += 1;
        self.history_floor.fetch_max(self.next_seq, std::sync::atomic::Ordering::Relaxed);
        self.log_bytes = file_bytes(&self.events_path);
        let extended = if self.starts_a_chain || self.chain.has_a_file() {
            self.chain
                .extend(&self.events_path, event.seq, &line, self.policy)
                .err()
        } else {
            None
        };
        drop(guard);
        let mut faults: Vec<String> = Vec::new();
        if unlocked {
            faults.push(format!(
                "the lock beside {} could not be opened or claimed while event {} was \
                 appended, so nothing held another writer off. The event is written rather \
                 than dropped, because losing it is worse than the fork it would have \
                 prevented. `resolute sessions verify {}` reads whether the log still \
                 holds together.",
                self.events_path.display(),
                event.seq,
                self.session_id
            ));
        }
        faults.extend(pending_fault);
        faults.extend(extended.map(|err| err.to_string()));
        if !faults.is_empty() {
            let said = faults.join(" ");
            self.write_fault = Some(match self.write_fault.take() {
                Some(earlier) => format!("{earlier} {said}"),
                None => said,
            });
        }
        hydrate_arguments_in(&self.cache_dir, &mut event)?;
        Ok(event)
    }

    fn spill_arguments(&self, event: &mut Event) -> Result<(), LogError> {
        fn store(log: &EventLog, call: &mut serde_json::Map<String, Value>, field: &str, reference: &str) -> Result<(), LogError> {
            let Some(args) = call.get(field) else { return Ok(()); };
            let bytes = serde_json::to_vec(args).map_err(io::Error::other)?;
            if bytes.len() as u64 > MOST_BLOB_BYTES {
                return Err(io::Error::other("Call arguments exceed the bounded cache reader. The operator must reduce the call payload before retrying.").into());
            }
            if bytes.len() < log.threshold { call.remove(reference); return Ok(()); }
            if !args.is_object() { return Err(io::Error::other("Call arguments must be an object. The operator preserves this record and reports the invalid call to the maintainer.").into()); }
            let hash = sha256_hex(&bytes);
            let blob = log.cache_dir.join(&hash);
            if !a_blob_holds(&blob, &hash, bytes.len() as u64) {
                let _reserve = crate::sandbox::disk::reserve_write(&blob, bytes.len() as u64, None)?;
                atomic::write_replace(&blob, &bytes, log.policy, Class::Data)?;
            }
            call.insert(field.into(), serde_json::json!({}));
            call.insert(reference.into(), Value::String(hash));
            Ok(())
        }
        if event.event_type == "tool_call" { store(self, &mut event.payload, "args", "args_blob_hash")?; }
        if event.event_type == "model_turn" {
            store(self, &mut event.payload, "provider_content", "provider_content_blob_hash")?;
            if let Some(calls) = event.payload.get_mut("tool_calls").and_then(Value::as_array_mut) {
                for call in calls { if let Some(call) = call.as_object_mut() { store(self, call, "args", "args_blob_hash")?; } }
            }
        }
        Ok(())
    }

    pub(crate) fn with_events<R>(&self, read: impl FnOnce(&[Event]) -> R) -> Result<R, LogError> {
        let held = self.parsed_after_scan()?;
        if (held.events.len() as u64) < self.history_floor.load(std::sync::atomic::Ordering::Relaxed) || held.unreadable != 0 || held.invalid || held.torn_tail || held.digests.len() != held.events.len() || held.events.iter().enumerate().any(|(at, event)| event.seq != at as u64 || event.session != self.session_id) {
            return Err(io::Error::other("Session history is incomplete. The operator must preserve and restore the session record from a trusted backup before continuing.").into());
        }
        Ok(read(&held.events))
    }

    fn spill_if_oversized(&self, event: &mut Event) -> Result<(), LogError> {
        let Some(field) = content_field(&event.event_type) else {
            return Ok(());
        };
        let Some(content) = event.payload.get(field).cloned() else {
            return Ok(());
        };

        let bytes = content_bytes(&content);
        if bytes.len() < self.threshold {
            event
                .payload
                .insert("storage".into(), Value::from("inline"));
            return Ok(());
        }

        let hash = sha256_hex(&bytes);
        let blob = self.cache_dir.join(&hash);
        let already_stored = a_blob_holds(&blob, &hash, bytes.len() as u64);
        let space = if already_stored { None } else { Some(crate::sandbox::disk::reserve_write(&self.cache_dir, bytes.len() as u64, None)) };
        let reserve_failed = space.as_ref().is_some_and(|space| space.is_err());
        let stored = if reserve_failed { Err(io::Error::other("The data-root disk reserve prevents caching this result; the operator must free space.")) } else { match &self.cabinet {
            Some((cabinet, layout)) => cabinet.file(layout, &self.session_id, &bytes).map(|_| ()),
            None => {
                if already_stored {
                    Ok(())
                } else {
                    atomic::write_replace(&blob, &bytes, self.policy, Class::Data)
                }
            }
        }};

        if let Err(err) = stored {
            if !reserve_failed && !crate::context::cabinet::out_of_space(&err) {
                return Err(LogError::Io(err));
            }
            let stub = crate::context::stubs::unstored_stub(
                event.seq,
                event.payload.get("tool").and_then(Value::as_str).unwrap_or(&event.event_type),
                bytes.len(),
            );
            let placeholder = if content.is_object() {
                serde_json::json!({"content": stub})
            } else {
                Value::from(stub)
            };
            event.payload.insert(field.into(), placeholder);
            event
                .payload
                .insert("storage".into(), Value::from("inline"));
            event.payload.insert("not_stored".into(), Value::Bool(true));
            return Ok(());
        }

        event
            .payload
            .insert(field.into(), emptied(&content, bytes.len()));
        event
            .payload
            .insert("storage".into(), Value::from("spilled"));
        event.payload.insert("blob_hash".into(), Value::from(hash));
        Ok(())
    }

    pub fn read_all(&self) -> Result<Vec<Event>, LogError> {
        #[cfg(test)]
        WHOLE_HISTORY_READS.with(|count| count.set(count.get() + 1));
        Ok(self.parsed_after_scan()?.events.clone())
    }

    pub(crate) fn read_with_index(&self) -> Result<(Vec<Event>, super::chain::LogIndex), LogError> {
        let held = self.parsed_after_scan()?;
        Ok((held.events.clone(), super::chain::LogIndex { digests:held.digests.clone(), torn_tail:held.torn_tail }))
    }

    fn parsed_after_scan(&self) -> Result<std::sync::MutexGuard<'_, Parsed>, LogError> {
        use std::io::{Read, Seek};
        use std::os::unix::fs::MetadataExt;
        let mut file = match crate::storage::atomic::open_regular_file(&self.events_path, false) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut held = self.parsed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                *held = Parsed::default();
                return Ok(held);
            }
            Err(err) => return Err(LogError::Io(err)),
        };
        let meta = file.metadata()?;
        let identity = (meta.dev(), meta.ino(), meta.modified().ok());
        let mut held = self.parsed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if held.argument_blobs.iter().any(|(hash, stamp)| argument_blob_stamp(&self.cache_dir.join(hash)).as_ref().map_or(true, |now| now != stamp)) {
            *held = Parsed::default();
        }
        let same_file = held
            .file
            .is_some_and(|(dev, ino, _)| (dev, ino) == (identity.0, identity.1));
        let rewritten_in_place =
            meta.len() == held.bytes && held.file.is_some_and(|(_, _, modified)| modified != identity.2);
        if !same_file || meta.len() < held.bytes || rewritten_in_place {
            *held = Parsed::default();
        }
        held.file = Some(identity);
        if meta.len() == held.bytes {
            held.torn_tail = false;
            return Ok(held);
        }
        let kept = held.last_line.len() as u64;
        file.seek(io::SeekFrom::Start(held.bytes - kept))?;
        let mut fresh = Vec::new();
        file.read_to_end(&mut fresh)?;
        if !fresh.starts_with(&held.last_line) {
            *held = Parsed {
                file: Some(identity),
                ..Parsed::default()
            };
            file.seek(io::SeekFrom::Start(0))?;
            fresh.clear();
            file.read_to_end(&mut fresh)?;
        } else {
            fresh.drain(..held.last_line.len());
        }
        let Some(last_newline) = fresh.iter().rposition(|byte| *byte == b'\n') else {
            held.torn_tail = !fresh.is_empty();
            return Ok(held);
        };
        let mut appended = Vec::new();
        for raw in fresh[..last_newline].split(|byte| *byte == b'\n') {
            #[cfg(test)]
            PARSED_ON_THIS_THREAD.with(|parsed| parsed.set(parsed.get() + 1));
            let line = String::from_utf8_lossy(raw);
            held.digests.push(super::chain::LogIndex::digest(&line));
            if let Some(event) = crate::session::reading::read_line(&line, &mut held.unreadable) {
                let mut event = event;
                if validate(&event).is_err() { held.invalid = true; }
                let verified = (|| -> Result<_, LogError> {
                    let mut stamps = Vec::new();
                    for hash in argument_blob_names(&event) {
                        if !is_sha256_hex(hash) {
                            return Err(io::Error::other("Invalid call argument reference. The operator must restore trusted session history before continuing.").into());
                        }
                        stamps.push((hash.to_string(), argument_blob_stamp(&self.cache_dir.join(hash))?));
                    }
                    hydrate_arguments_in(&self.cache_dir, &mut event)?;
                    for (hash, stamp) in &stamps {
                        if argument_blob_stamp(&self.cache_dir.join(hash))? != *stamp {
                            return Err(io::Error::other("The argument blob changed while being verified. The operator must restore the trusted session cache before continuing.").into());
                        }
                    }
                    Ok(stamps)
                })();
                match verified {
                    Ok(stamps) => held.argument_blobs.extend(stamps),
                    Err(why) => { *held = Parsed::default(); return Err(why); }
                }
                appended.push(event);
            }
        }
        held.events.extend(appended);
        held.bytes += last_newline as u64 + 1;
        let line_starts = fresh[..last_newline]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        held.last_line = fresh[line_starts..=last_newline].to_vec();
        held.torn_tail = last_newline + 1 < fresh.len();
        self.history_floor.fetch_max(held.events.last().map_or(0, |event| event.seq.saturating_add(1)), std::sync::atomic::Ordering::Relaxed);
        Ok(held)
    }

    pub fn reading_notice(&self, id: &str) -> Option<String> {
        let held = self.parsed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::session::reading::faults_notice(id, &crate::session::reading::Reading {
            unreadable: held.unreadable,
            ..Default::default()
        })
    }

    pub fn content(&self, event: &Event) -> Result<Option<String>, LogError> {
        content_in(&self.cache_dir, event)
    }

    pub fn restored(&self, event: &Event) -> Event {
        restored_in(&self.cache_dir, event)
    }
}

const MOST_BLOB_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn a_blob_holds(blob: &Path, hash: &str, expected_bytes: u64) -> bool {
    use std::io::Read;
    let verified = || -> io::Result<bool> {
        if blob.file_name() != Some(std::ffi::OsStr::new(hash)) { return Ok(false); }
        let directory = blob.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let (file, actual_bytes) = open_blob_within(directory, hash, expected_bytes)?;
        if actual_bytes != expected_bytes { return Ok(false); }
        let mut bounded = file.take(expected_bytes.saturating_add(1));
        let actual = sha256_hex_of(&mut bounded)?;
        Ok(bounded.limit() == 1 && actual == hash)
    };
    verified().unwrap_or(false)
}

fn open_blob_within(cache_dir: &Path, hash: &str, most: u64) -> io::Result<(std::fs::File, u64)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_string());
    if !is_sha256_hex(hash) {
        return Err(invalid("The cached blob name is not a lowercase SHA-256 digest."));
    }
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK).open(cache_dir)?;
    let held = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(hash);
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(held)?;
    let metadata = file.metadata()?;
    let too_large = || io::Error::new(io::ErrorKind::FileTooLarge, format!("The cached blob exceeds {} MiB, so it was not loaded; the operator can read it by hand from the session's cache folder.", most / 1024 / 1024));
    if !metadata.is_file() { return Err(invalid("The cached blob is not a regular file.")); }
    if metadata.len() > most { return Err(too_large()); }
    Ok((file, metadata.len()))
}

pub(crate) fn read_blob_within(cache_dir: &Path, hash: &str, most: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let (file, _) = open_blob_within(cache_dir, hash, most)?;
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("The cached blob exceeds {} MiB, so it was not loaded; the operator can read it by hand from the session's cache folder.", most / 1024 / 1024)));
    }
    Ok(bytes)
}

pub fn content_in(cache_dir: &Path, event: &Event) -> Result<Option<String>, LogError> {
    let Some(field) = content_field(&event.event_type) else {
        return Ok(None);
    };

    match event.payload.get("storage").and_then(Value::as_str) {
        Some("spilled") => {
            let Some(hash) = event.payload.get("blob_hash").and_then(Value::as_str) else {
                return Ok(None);
            };
            let bytes = read_blob_within(cache_dir, hash, MOST_BLOB_BYTES).map_err(|err| {
                if err.kind() == io::ErrorKind::NotFound {
                    LogError::MissingBlob {
                        hash: hash.to_string(),
                    }
                } else {
                    LogError::Io(io::Error::new(err.kind(), format!("{}. Manual: Reading a session log by hand.", err.to_string().trim_end_matches('.'))))
                }
            })?;

            let actual = sha256_hex(&bytes);
            if actual != hash {
                return Err(LogError::CorruptBlob {
                    hash: hash.to_string(),
                    actual,
                });
            }
            Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
        }
        _ => Ok(event.payload.get(field).map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })),
    }
}

pub(crate) fn hydrate_arguments_in(cache: &Path, event: &mut Event) -> Result<(), LogError> {
    fn hydrate(cache: &Path, call: &mut serde_json::Map<String, Value>, field: &str, reference: &str) -> Result<(), LogError> {
        let Some(reference) = call.get(reference) else { return Ok(()); };
        let hash = reference.as_str().filter(|hash| is_sha256_hex(hash)).ok_or_else(|| io::Error::other("Invalid call argument reference. The operator must restore trusted session history before continuing."))?;
        let bytes = read_blob_within(cache, hash, MOST_BLOB_BYTES)?;
        let actual = sha256_hex(&bytes);
        if actual != hash { return Err(LogError::CorruptBlob { hash: hash.into(), actual }); }
        let args: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if !args.is_object() { return Err(io::Error::other("Cached call arguments are not an object. The operator must restore trusted session history before continuing.").into()); }
        call.insert(field.into(), args);
        Ok(())
    }
    if event.event_type == "tool_call" { hydrate(cache, &mut event.payload, "args", "args_blob_hash")?; }
    if event.event_type == "model_turn" {
        hydrate(cache, &mut event.payload, "provider_content", "provider_content_blob_hash")?;
        if let Some(calls) = event.payload.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls { if let Some(call) = call.as_object_mut() { hydrate(cache, call, "args", "args_blob_hash")?; } }
        }
    }
    Ok(())
}

pub(crate) fn hydrate_arguments_for_display_in(cache: &Path, event: &mut Event) {
    if let Err(why) = hydrate_arguments_in(cache, event) {
        let note = format!("arguments unavailable: {why}. {} If arguments are missing or corrupt, the operator restores them from a trusted backup.", why.remedy());
        for (field, reference) in [("args", "args_blob_hash"), ("provider_content", "provider_content_blob_hash")] {
            if event.payload.contains_key(reference) { event.payload.insert(field.into(), Value::String(note.clone())); }
        }
        if let Some(calls) = event.payload.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls.iter_mut().filter_map(Value::as_object_mut) {
                if call.contains_key("args_blob_hash") { call.insert("args".into(), Value::String(note.clone())); }
            }
        }
    }
}

pub fn restored_in(cache_dir: &Path, event: &Event) -> Event {
    let Some(field) = content_field(&event.event_type) else {
        return event.clone();
    };
    if event.payload.get("storage").and_then(Value::as_str) != Some("spilled") {
        return event.clone();
    }
    let mut whole = event.clone();
    let held = match content_in(cache_dir, event) {
        Ok(Some(text)) => text,
        Ok(None) => format!(
            "This {} was written to a file beside the log and the log kept no name \
                 for it, so its text cannot be read back.",
            event.event_type
        ),
        Err(err) => format!(
            "This {} was written to a file beside the log and that file cannot be \
                 read: {err}",
            event.event_type
        ),
    };
    whole.payload.insert(field.into(), Value::from(held));
    whole
}


fn file_lines(path: &Path) -> usize {
    crate::storage::atomic::read_regular(path).map_or(0, |bytes| bytes.iter().filter(|byte| **byte == b'\n').count())
}
#[cfg(test)]
mod chain_pairing_tests {
    use super::*;

    fn scratch(tag: &str) -> Layout {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-log-chain-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Layout::at(dir)
    }

    fn event(text: &str) -> crate::events::Event {
        let payload = serde_json::json!({"content": text})
            .as_object()
            .cloned()
            .unwrap();
        crate::events::Event::new(0, crate::events::clock::iso8601(17_071_403), "s_pairing", "user_msg", payload)
    }

    #[test]
    fn an_event_the_log_could_not_read_back_is_refused_rather_than_written() {
        let layout = scratch("too-deep");
        let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        log.append(event("before")).unwrap();
        let mut args = serde_json::json!("leaf");
        for _ in 0..126 {
            args = serde_json::json!({ "n": args });
        }
        let payload = serde_json::json!({"tool": "Bash", "call_id": "c1", "args": args, "budget_remaining": {}})
            .as_object()
            .cloned()
            .unwrap();
        assert!(serde_json::from_str::<Value>(&serde_json::to_string(&payload["args"]).unwrap()).is_ok(), "the fixture's arguments do not parse on their own");
        let deep = crate::events::Event::new(0, crate::events::clock::iso8601(17_071_403), "s_pairing", "tool_call", payload);
        let appended = log.append(deep);
        let read = log.read_all().map(|events| events.len()).map_err(|err| err.to_string());
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(appended.is_err(), "a line the log cannot parse was written");
        assert_eq!(read, Ok(1), "the session's log no longer reads back");
    }

    #[test]
    fn a_line_torn_by_a_crash_does_not_make_the_log_unreadable_after_the_next_write() {
        let layout = scratch("torn-then-written");
        let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        log.append(event("before the crash")).unwrap();
        {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(layout.session_events("s_pairing")).unwrap().write_all(b"{\"seq\":1,\"type\":\"tool_ca").unwrap();
        }
        let mut reopened = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        reopened.append(event("after the crash")).unwrap();
        let fault = reopened.take_write_fault().unwrap_or_default();
        let kept = std::fs::read(crate::storage::atomic::torn_tail_path(&layout.session_events("s_pairing"))).unwrap_or_default();
        let read = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap().read_all().map(|events| events.len()).map_err(|err| err.to_string());
        let _ = std::fs::remove_dir_all(layout.root());
        assert_eq!(read, Ok(2), "a line a crash tore, followed by one more write, left the log unreadable, so the session can never be resumed");
        assert!(kept.starts_with(b"{\"seq\":1,\"type\":\"tool_ca"), "the bytes cut from the log were not kept beside it, so the repair destroyed its own evidence: {:?}", String::from_utf8_lossy(&kept));
        assert!(fault.contains(".torn"), "the write fault does not say where the cut bytes are kept: {fault}");
    }

    #[test]
    fn a_torn_tail_whose_bytes_cannot_be_kept_is_still_cut_and_the_fault_says_so() {
        let layout = scratch("torn-unkept");
        let events = layout.session_events("s_pairing");
        let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        log.append(event("before the crash")).unwrap();
        let half_written = b"{\"seq\":1,\"type\":\"tool_ca";
        {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&events).unwrap().write_all(half_written).unwrap();
        }
        std::fs::create_dir(crate::storage::atomic::torn_tail_path(&events)).unwrap();
        let mut reopened = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        let written = reopened.append(event("after the crash"));
        let fault = reopened.take_write_fault().unwrap_or_default();
        let bytes = std::fs::read(&events).unwrap();
        let read = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap().read_all().map(|events| events.len()).map_err(|err| err.to_string());
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(written.is_ok(), "a torn tail whose bytes could not be kept stopped the session from logging: {written:?}");
        assert!(!bytes.windows(half_written.len()).any(|window| window == half_written), "the torn tail was left in the log, which no longer reads whole");
        assert!(fault.contains("could not be kept") && fault.contains(".torn"), "the fault does not say the bytes were not kept and where they would have gone: {fault}");
        assert_eq!(read, Ok(2), "the log no longer reads after the cut");
    }

    fn check_unkept_fragment(length: usize) {
        use base64::Engine;
        {
            let layout = scratch(&format!("unkept-fragment-{length}"));
            let events = layout.session_events("s_pairing");
            let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
            log.append(event("before")).unwrap();
            let fragment = vec![0xff; length];
            {
                use std::io::Write;
                std::fs::OpenOptions::new().append(true).open(&events).unwrap().write_all(&fragment).unwrap();
            }
            std::fs::create_dir(crate::storage::atomic::torn_tail_path(&events)).unwrap();
            log.append(event("after")).unwrap();
            let fault = log.take_write_fault().unwrap();
            let encoded = fault.split("fragment base64: ").nth(1).expect("the fault lost the fragment encoding");
            let (payload, marker) = encoded.split_once("; ").unwrap();
            let decoded = base64::engine::general_purpose::STANDARD.decode(payload).unwrap();
            assert!(encoded.len() <= 64 * 1024, "encoded fragment exceeded the text bound");
            if length == 37 {
                assert_eq!(decoded, fragment);
                assert_eq!(marker, "complete");
            } else {
                assert!(!decoded.is_empty() && decoded.len() < fragment.len());
                assert!(decoded.iter().all(|byte| *byte == 0xff));
                assert!(marker.starts_with("truncated; omitted "), "{marker}");
            }
            log.append(event("again")).unwrap();
            assert_eq!(log.read_all().unwrap().len(), 3);
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
    }

    #[test]
    fn an_unkept_small_fragment_is_encoded_whole() {
        check_unkept_fragment(37);
    }

    #[test]
    fn an_unkept_large_fragment_is_explicitly_bounded() {
        check_unkept_fragment(80 * 1024);
    }

    #[test]
    fn a_torn_tail_is_left_alone_by_a_writer_that_could_not_take_the_lock() {
        let layout = scratch("torn-unlocked");
        let events = layout.session_events("s_pairing");
        let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        log.append(event("before the crash")).unwrap();
        let half_written = b"{\"seq\":1,\"type\":\"tool_ca";
        {
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(&events).unwrap().write_all(half_written).unwrap();
        }
        let blocked = events.with_file_name(format!("{}.lock", events.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_file(&blocked);
        std::fs::create_dir(&blocked).unwrap();
        assert!(!crate::storage::lock::exclusive(&events).was_taken(), "the lock was still taken, so this test measures nothing");
        let mut unlocked = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        unlocked.append(event("written without the lock")).unwrap();
        let fault = unlocked.take_write_fault();
        let bytes = std::fs::read(&events).unwrap();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(
            bytes.windows(half_written.len()).any(|window| window == half_written),
            "a writer that could not take the lock cut the tail of the log, which may be another writer's record still being written"
        );
        assert!(
            !fault.as_deref().unwrap_or_default().contains("cut short by an interrupted write"),
            "a writer that could not take the lock claimed to have repaired the log: {fault:?}"
        );
    }

    #[test]
    fn two_logs_open_on_one_session_do_not_hand_out_the_same_sequence_number() {
        let layout = scratch("two-writers");
        let mut first = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        let mut second = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();

        let a = first.append(event("one")).unwrap();
        let b = second.append(event("two")).unwrap();
        let c = first.append(event("three")).unwrap();

        assert_ne!(a.seq, b.seq, "two writers allocated one sequence number");
        assert_ne!(b.seq, c.seq);
        assert!(
            crate::events::chain::verify(&layout.session_events("s_pairing")).holds(),
            "{}",
            crate::events::chain::verify(&layout.session_events("s_pairing")).sentence()
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn an_event_is_written_when_the_lock_cannot_be_held_and_the_write_says_so() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-log-unlocked-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();
        let session = "s_unlocked01";
        let events = layout.session_events(session);
        std::fs::create_dir_all(events.parent().expect("a session directory")).unwrap();

        let blocked = events.with_file_name(format!(
            "{}.lock",
            events.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&events).was_taken(),
            "a directory standing where the lock file goes did not stop the lock being \
             taken, so this test measures nothing"
        );

        let mut log = EventLog::open(&layout, session, policy, DEFAULT_INLINE_THRESHOLD_BYTES)
            .expect("the log opens");
        let written = log
            .append(Event::new(
                0,
                crate::events::clock::iso8601(21_204_000),
                session,
                "user_msg",
                serde_json::json!({"content": "do it", "storage": "inline"})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ))
            .expect("an event that cannot be locked is still written");

        let lines = crate::storage::atomic::read_lines(&events).unwrap().lines;
        assert_eq!(
            lines.len(),
            1,
            "the event was dropped rather than written, which loses the record to \
             prevent a fork that may not have happened"
        );
        assert!(lines[0].contains("do it"));

        let fault = log
            .take_write_fault()
            .expect("an append made without the lock said nothing about it");
        assert!(fault.contains("could not be opened or claimed"), "{fault}");
        assert!(
            fault.contains(&written.seq.to_string()),
            "the fault does not say which event it is about: {fault}"
        );
        assert!(
            fault.contains(&format!("sessions verify {session}")),
            "the fault does not say how to find out whether the log still holds: {fault}"
        );
        assert!(
            log.take_write_fault().is_none(),
            "the fault is reported more than once"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_fault_is_reported_once_and_clears_when_the_chain_accepts_again() {
        let layout = scratch("fault-clears");
        let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        log.append(event("one")).unwrap();
        assert!(log.take_write_fault().is_none());

        let chain_path = layout
            .session_events("s_pairing")
            .with_file_name(crate::events::chain::FILE);
        let good = std::fs::read_to_string(&chain_path).unwrap();
        std::fs::write(&chain_path, good.replace("start 0", "start 0\nbroken")).unwrap();

        let refused = log.append(event("two")).expect_err("a corrupted authentication chain accepted an event");
        let fault = refused.to_string();
        assert!(fault.contains("cannot be read as a chain"), "{fault}");
        assert!(
            log.take_write_fault().is_none(),
            "the same fault was reported twice"
        );

        std::fs::write(&chain_path, &good).unwrap();
        log.append(event("three")).unwrap();
        assert!(
            log.take_write_fault().is_none(),
            "a chain accepting again still reported the refusal before it"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }
    #[test]
    fn the_cached_chain_index_follows_appends_partial_lines_and_rewrites() {
        use std::io::Write;
        let layout = scratch("indexed-reader");
        let mut log = EventLog::open(&layout, "s_pairing", Policy::default(), 4096).unwrap();
        log.append(event("first")).unwrap();
        PARSED_ON_THIS_THREAD.with(|count| count.set(0));
        let check = |log: &EventLog| {
            let (events, got) = log.read_with_index().unwrap();
            let expected = crate::events::chain::LogIndex::of(log.path()).unwrap();
            assert_eq!(got.torn_tail, expected.torn_tail);
            let values = |index: &crate::events::chain::LogIndex| index.digests.iter().map(|row| (row.seq, row.hash)).collect::<Vec<_>>();
            assert_eq!(values(&got), values(&expected), "the retained index differs from the actual record");
            (events.len(), got.torn_tail)
        };
        assert_eq!(check(&log), (1, false));
        assert_eq!(log.read_all().unwrap().len(), 1);
        assert_eq!(PARSED_ON_THIS_THREAD.with(|count| count.get()), 1);
        log.append(event("second")).unwrap();
        assert_eq!(check(&log), (2, false));
        assert_eq!(PARSED_ON_THIS_THREAD.with(|count| count.get()), 2);
        let mut third = event("third");
        third.seq = 2;
        let third = third.to_json();
        let split = third.len() / 2;
        let mut file = std::fs::OpenOptions::new().append(true).open(log.path()).unwrap();
        file.write_all(&third.as_bytes()[..split]).unwrap();
        assert_eq!(check(&log), (2, true));
        assert_eq!(PARSED_ON_THIS_THREAD.with(|count| count.get()), 2);
        file.write_all(&third.as_bytes()[split..]).unwrap();
        file.write_all(b"\n").unwrap();
        drop(file);
        assert_eq!(check(&log), (3, false));
        assert_eq!(PARSED_ON_THIS_THREAD.with(|count| count.get()), 3);
        let rewritten = format!("  {}\n", event("reviewed").to_json());
        std::fs::write(log.path(), rewritten).unwrap();
        assert_eq!(check(&log), (1, false));
        assert_eq!(PARSED_ON_THIS_THREAD.with(|count| count.get()), 4);
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn room_for_blob_verification() -> bool {
        if let Some(why) = crate::enforcement::scratch_short_of(2 * 1024 * 1024) {
            crate::enforcement::stood_down("regular bounded cached blob verification", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh with at least 10.5 GiB free scratch space");
            return false;
        }
        true
    }

    #[test]
    fn cached_blob_verification_repairs_linked_content_without_rewriting_healthy_content() {
        use std::os::unix::fs::MetadataExt;
        if !room_for_blob_verification() { return; }
        let layout = temp("blob-verification-link");
        let mut log = log(&layout);
        let big = "x".repeat(6000);
        let hash = sha256_hex(big.as_bytes());
        let blob = log.cache_dir.join(&hash);
        log.append(user_msg(&big)).unwrap();
        let original = std::fs::metadata(&blob).unwrap().ino();
        log.append(user_msg(&big)).unwrap();
        assert_eq!(std::fs::metadata(&blob).unwrap().ino(), original, "the healthy content was rewritten");
        let outside = layout.root().join("outside-blob");
        std::fs::write(&outside, &big).unwrap();
        std::fs::remove_file(&blob).unwrap();
        std::os::unix::fs::symlink(&outside, &blob).unwrap();
        let linked = log.append(user_msg(&big)).unwrap();
        let regular = std::fs::symlink_metadata(&blob).unwrap().is_file();
        let retained = log.content(&linked);
        let outside_kept = std::fs::read_to_string(&outside).unwrap();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(regular, "cached content was accepted through a symlink");
        assert_eq!(retained.unwrap().as_deref(), Some(big.as_str()));
        assert_eq!(outside_kept, big);
    }

    #[test]
    fn cached_blob_verification_repairs_links_for_both_history_writers() {
        if !room_for_blob_verification() { return; }
        let layout = temp("blob-verification-history");
        let _log = log(&layout);
        let big = "x".repeat(6000);
        let hash = sha256_hex(big.as_bytes());
        let blob = layout.session_blob("s_test", &hash);
        let outside = layout.root().join("history-source");
        std::fs::write(&outside, &big).unwrap();
        std::os::unix::fs::symlink(&outside, &blob).unwrap();
        let from_content = crate::session::history::cache_before_content(&layout, "s_test", big.as_bytes(), Policy::default());
        let content_regular = std::fs::symlink_metadata(&blob).unwrap().is_file();
        std::fs::remove_file(&blob).unwrap();
        std::os::unix::fs::symlink(&outside, &blob).unwrap();
        let from_path = crate::session::history::cache_before_path(&layout, "s_test", &outside, Policy::default());
        let path_regular = std::fs::symlink_metadata(&blob).unwrap().is_file();
        let outside_kept = std::fs::read_to_string(&outside).unwrap();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_eq!(from_content.unwrap(), hash);
        assert_eq!(from_path.unwrap().unwrap(), hash);
        assert!(content_regular && path_regular, "a history writer reused a linked blob: content={content_regular}, path={path_regular}");
        assert_eq!(outside_kept, big);
    }

    #[test]
    fn cached_blob_verification_does_not_hash_more_than_the_expected_content() {
        if !room_for_blob_verification() { return; }
        let layout = temp("blob-verification-size");
        let mut log = log(&layout);
        let big = "x".repeat(6000);
        let hash = sha256_hex(big.as_bytes());
        let blob = log.cache_dir.join(&hash);
        std::fs::File::create(&blob).unwrap().set_len(1024 * 1024).unwrap();
        let before = HASHED_FOR_TEST.with(std::cell::Cell::get);
        let written = log.append(user_msg(&big)).unwrap();
        let hashed = HASHED_FOR_TEST.with(std::cell::Cell::get) - before;
        let restored = log.content(&written).unwrap();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(hashed <= big.len() as u64, "cache verification hashed {hashed} bytes for {} bytes of expected content", big.len());
        assert_eq!(restored.as_deref(), Some(big.as_str()));
    }

    #[test]
    fn cached_blob_verification_rejects_a_pipe_without_waiting_for_a_writer() {
        use std::os::unix::fs::OpenOptionsExt;
        if !room_for_blob_verification() { return; }
        let layout = temp("blob-verification-pipe");
        let mut log = log(&layout);
        let big = "x".repeat(6000);
        let hash = sha256_hex(big.as_bytes());
        let blob = log.cache_dir.join(hash);
        let fifo = std::ffi::CString::new(blob.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the terminated path lives across mkfifo and the mode is valid.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (sent, heard) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || { let _ = sent.send(log.append(user_msg(&big))); });
        let early = heard.recv_timeout(std::time::Duration::from_secs(2));
        let prompt = early.is_ok();
        let outcome = match early {
            Ok(outcome) => outcome,
            Err(_) => {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&blob);
                    if let Ok(outcome) = heard.try_recv() { break outcome; }
                    assert!(std::time::Instant::now() < deadline, "the pipe reader did not finish after its writers closed");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        };
        worker.join().unwrap();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(prompt, "cache verification waited for a pipe writer");
        assert!(outcome.is_ok(), "the pipe was not repaired: {outcome:?}");
    }

    #[test]
    fn does_the_session_log_guard_use_reserve_without_a_fixed_size_cap() {
        let layout = temp("reserve-log");
        let cwd = layout.root().to_path_buf();
        std::fs::create_dir_all(&cwd).unwrap();
        let held = crate::config::held::hold_for_this_session(&cwd, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=1\n"));
        let mut logged = EventLog::open(&layout, "s_test", Policy::default(), 32*1024*1024).unwrap();
        let first = logged.append(user_msg(&"x".repeat(16*1024*1024 + 1)));
        let beyond = file_bytes(logged.path()) > 16*1024*1024;
        let next = logged.append(user_msg("healthy continuation"));
        drop(held);
        let held = crate::config::held::hold_for_this_session(&cwd, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=9223372036854775807\n"));
        let refused = logged.append(user_msg("below reserve"));
        drop(held);
        drop(logged);
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(first.is_ok() && beyond && next.is_ok());
        let why = refused.unwrap_err().to_string();
        assert!(why.contains("THIS session cannot continue") && why.contains("free_disk_reserve_mb"), "{why}");
        assert!(why.contains("outside this session") && !why.contains("Bash rm"), "{why}");
    }

    #[test]
    fn a_restore_has_no_content_field_so_it_cannot_spill() {
        assert_eq!(content_field("file_restored"), None);
        for (event, field) in [
            ("user_msg", "content"),
            ("model_turn", "content"),
            ("stub_retrieved", "content"),
            ("tool_result", "result"),
        ] {
            assert_eq!(content_field(event), Some(field), "{event}");
        }
    }

    fn temp(name: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-eventlog-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        Layout::at(root)
    }

    fn log(layout: &Layout) -> EventLog {
        EventLog::open(
            layout,
            "s_test",
            Policy::default(),
            DEFAULT_INLINE_THRESHOLD_BYTES,
        )
        .unwrap()
    }

    fn payload(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn user_msg(text: &str) -> Event {
        Event::new(
            0,
            crate::events::clock::iso8601(17_071_403),
            "s_test",
            "user_msg",
            payload(json!({"content": text})),
        )
    }

    #[test]
    fn a_held_reading_sees_what_another_writer_appended_and_what_a_rewrite_replaced() {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-log-held-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        let mut ours = log(&layout);
        let mut theirs = log(&layout);
        ours.append(user_msg("first")).unwrap();
        let read_once = ours.read_all().unwrap().len();
        theirs.append(user_msg("from another writer")).unwrap();
        let after_theirs: Vec<String> = ours
            .read_all()
            .unwrap()
            .iter()
            .map(|event| event.payload["content"].as_str().unwrap_or_default().to_string())
            .collect();
        let path = layout.session_events("s_test");
        let body = std::fs::read_to_string(&path).unwrap();
        let rewritten = body.replace("from another writer", "from another writer, rewritten longer in place");
        std::fs::write(&path, rewritten).unwrap();
        let after_rewrite: Vec<String> = ours
            .read_all()
            .unwrap()
            .iter()
            .map(|event| event.payload["content"].as_str().unwrap_or_default().to_string())
            .collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(read_once, 1);
        assert_eq!(after_theirs, vec!["first".to_string(), "from another writer".to_string()], "another writer's event was not seen");
        assert_eq!(
            after_rewrite,
            vec!["first".to_string(), "from another writer, rewritten longer in place".to_string()],
            "a log rewritten in place was read from a stale offset"
        );
    }

    #[test]
    fn a_full_disk_costs_the_document_and_not_the_record_of_what_happened() {
        let layout = temp("full-disk");
        let mut logged = log(&layout);
        let mut cabinet = crate::context::cabinet::Cabinet::open(
            &layout,
            crate::context::cabinet::Which::General,
            Policy::default(),
        )
        .unwrap();
        cabinet.reserve = u64::MAX / 2;
        logged.set_cabinet(cabinet, layout.clone());

        let document = "z".repeat(9000);
        let written = logged
            .append(user_msg(&document))
            .expect("a full disk took the event with it");

        let text = written.to_json();
        assert!(text.contains("NOT STORED"), "{text}");
        assert!(text.contains("not enough room"), "{text}");
        assert!(text.contains("/context review"), "{text}");
        assert!(
            !text.contains(&"z".repeat(100)),
            "the document went into the window whole"
        );
        assert!(text.len() < 2000, "the stub is {} bytes", text.len());
        assert_eq!(written.payload.get("storage").unwrap(), "inline");
        assert!(written.payload.get("blob_hash").is_none());

        let mut roomy = EventLog::open(
            &layout,
            "s_test",
            Policy::default(),
            DEFAULT_INLINE_THRESHOLD_BYTES,
        )
        .unwrap();
        roomy.set_cabinet(
            crate::context::cabinet::Cabinet::open(
                &layout,
                crate::context::cabinet::Which::General,
                Policy::default(),
            )
            .unwrap(),
            layout.clone(),
        );
        let stored = roomy.append(user_msg(&document)).unwrap();
        assert_eq!(stored.payload.get("storage").unwrap(), "spilled");
        assert_eq!(
            roomy.content(&stored).unwrap().as_deref(),
            Some(document.as_str())
        );
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn seq_starts_at_zero_and_increments() {
        let layout = temp("seq");
        let mut log = log(&layout);
        for expected in 0..5 {
            assert_eq!(log.append(user_msg("hi")).unwrap().seq, expected);
        }
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn seq_resumes_across_a_reopen_and_never_reuses() {
        let layout = temp("resume");
        let mut first = log(&layout);
        first.append(user_msg("one")).unwrap();
        first.append(user_msg("two")).unwrap();
        drop(first);

        let mut second = log(&layout);
        assert_eq!(second.next_seq(), 2);
        assert_eq!(second.append(user_msg("three")).unwrap().seq, 2);

        let seqs: Vec<u64> = second.read_all().unwrap().iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![0, 1, 2]);
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_fresh_log_reads_as_empty_rather_than_failing() {
        let layout = temp("fresh");
        assert!(log(&layout).read_all().unwrap().is_empty());
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn the_log_is_one_event_per_line() {
        let layout = temp("jsonl");
        let mut log = log(&layout);
        log.append(user_msg("first")).unwrap();
        log.append(user_msg("second\nwith a newline")).unwrap();

        let raw = std::fs::read_to_string(log.path()).unwrap();
        assert_eq!(raw.lines().count(), 2, "raw log:\n{raw}");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn small_content_stays_inline() {
        let layout = temp("inline");
        let mut log = log(&layout);
        let event = log.append(user_msg("short")).unwrap();

        assert_eq!(event.payload["storage"], "inline");
        assert!(!event.payload.contains_key("blob_hash"));
        assert_eq!(event.payload["content"], "short");
        assert!(
            std::fs::read_dir(layout.session_cache("s_test"))
                .unwrap()
                .next()
                .is_none()
        );
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_secret_in_what_an_event_carries_is_redacted_rather_than_losing_the_event() {
        const SECRET: &str = "alpenglow-cistern-6614";
        let layout = temp("blobredacted");
        let mut log = log(&layout);
        log.set_redactor(
            crate::sandbox::redaction::Redactor::new().with_known("secrets.service_token", SECRET),
        );

        let written = log
            .append(user_msg(&format!("the rookery value is {SECRET}")))
            .expect("an event carrying a secret is written with the secret taken out");
        let line = written.to_json();
        assert!(
            !line.contains(SECRET),
            "the secret reached the written line: {line}"
        );
        assert!(
            line.contains("[REDACTED:secrets.service_token]"),
            "the secret was dropped without saying what was taken out: {line}"
        );
    }

    #[test]
    fn a_refused_event_leaves_no_sidecar_blob_on_disk() {
        let secret = crate::events::clock::iso8601(17_071_403);
        let layout = temp("blobrefusal");
        let mut log = log(&layout);
        log.set_redactor(
            crate::sandbox::redaction::Redactor::new().with_known("secrets.service_token", &secret),
        );

        let big = format!(
            "{} the rookery value is here",
            "x".repeat(DEFAULT_INLINE_THRESHOLD_BYTES)
        );
        let refused = log.append(user_msg(&big));
        assert!(
            refused.is_err(),
            "a secret whose text is also what an event is stamped with was written, \
             so the check over the line refuses nothing and the pass that takes \
             secrets out is the only thing standing"
        );

        let cache = layout.session_cache("s_test");
        let left_behind: Vec<_> = std::fs::read_dir(&cache)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        for path in &left_behind {
            let bytes = std::fs::read(path).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(&secret),
                "a refused event left a blob holding its secret at {}",
                path.display()
            );
        }
        assert!(
            left_behind.is_empty(),
            "a refused event left {} file(s) in the blob directory",
            left_behind.len()
        );

        let ordinary = "y".repeat(DEFAULT_INLINE_THRESHOLD_BYTES + 100);
        let written = log
            .append(Event::new(
                0,
                crate::events::clock::iso8601(17_140_500),
                "s_test",
                "user_msg",
                payload(json!({ "content": ordinary })),
            ))
            .expect("an ordinary payload");
        assert_eq!(written.payload["storage"], "spilled");
        let hash = written.payload["blob_hash"].as_str().unwrap();
        assert!(
            layout.session_blob("s_test", hash).is_file(),
            "the control payload did not produce a blob, so the emptiness above \
             proves nothing about spilling"
        );
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn oversized_content_spills_to_a_content_addressed_blob() {
        let layout = temp("spill");
        let mut log = log(&layout);
        let big = "x".repeat(DEFAULT_INLINE_THRESHOLD_BYTES + 100);
        let event = log.append(user_msg(&big)).unwrap();

        assert_eq!(event.payload["storage"], "spilled");
        let hash = event.payload["blob_hash"].as_str().unwrap();
        assert_eq!(hash, sha256_hex(big.as_bytes()));
        assert!(layout.session_blob("s_test", hash).is_file());

        let raw = std::fs::read_to_string(log.path()).unwrap();
        assert!(raw.len() < 1000, "the JSONL line still holds the payload");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn the_threshold_boundary_is_at_or_above() {
        let layout = temp("boundary");
        let mut log = log(&layout);

        let under = log
            .append(user_msg(&"a".repeat(DEFAULT_INLINE_THRESHOLD_BYTES - 1)))
            .unwrap();
        assert_eq!(under.payload["storage"], "inline");

        let at = log
            .append(user_msg(&"b".repeat(DEFAULT_INLINE_THRESHOLD_BYTES)))
            .unwrap();
        assert_eq!(at.payload["storage"], "spilled");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn spilled_content_reads_back_identically() {
        let layout = temp("readback");
        let mut log = log(&layout);
        let big = "hello world ".repeat(1000);

        let event = log.append(user_msg(&big)).unwrap();
        assert_eq!(log.content(&event).unwrap(), Some(big.clone()));

        let small = log.append(user_msg("tiny")).unwrap();
        assert_eq!(log.content(&small).unwrap(), Some("tiny".to_string()));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_blob_that_no_longer_holds_its_content_is_written_again() {
        let layout = temp("rewritten-blob");
        let mut log = log(&layout);
        let big = "y".repeat(DEFAULT_INLINE_THRESHOLD_BYTES + 1);
        let first = log.append(user_msg(&big)).unwrap();
        let blob = layout.session_cache("s_test").join(first.payload["blob_hash"].as_str().unwrap());
        std::fs::write(&blob, "planted").unwrap();
        let second = log.append(user_msg(&big)).unwrap();
        let read_back = content_in(&layout.session_cache("s_test"), &second);
        std::fs::remove_dir_all(layout.root()).ok();
        assert!(read_back.as_ref().is_ok_and(|content| content.as_deref().is_some_and(|content| content.contains(&big))), "logging the same content again left a corrupt blob in place: {read_back:?}");
    }

    #[test]
    fn identical_content_shares_one_blob() {
        let layout = temp("dedup");
        let mut log = log(&layout);
        let big = "y".repeat(DEFAULT_INLINE_THRESHOLD_BYTES + 1);

        let first = log.append(user_msg(&big)).unwrap();
        let second = log.append(user_msg(&big)).unwrap();
        assert_eq!(first.payload["blob_hash"], second.payload["blob_hash"]);

        let blobs = std::fs::read_dir(layout.session_cache("s_test"))
            .unwrap()
            .count();
        assert_eq!(blobs, 1);
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_missing_blob_is_reported_rather_than_returning_empty_content() {
        let layout = temp("missing-blob");
        let mut log = log(&layout);
        let event = log.append(user_msg(&"z".repeat(5000))).unwrap();
        let hash = event.payload["blob_hash"].as_str().unwrap().to_string();
        std::fs::remove_file(layout.session_blob("s_test", &hash)).unwrap();

        match log.content(&event) {
            Err(LogError::MissingBlob { hash: reported }) => assert_eq!(reported, hash),
            other => panic!("expected MissingBlob, got {other:?}"),
        }
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_blob_that_does_not_match_its_hash_is_refused() {
        let layout = temp("corrupt-blob");
        let mut log = log(&layout);
        let event = log.append(user_msg(&"q".repeat(5000))).unwrap();
        let hash = event.payload["blob_hash"].as_str().unwrap().to_string();
        std::fs::write(layout.session_blob("s_test", &hash), b"tampered").unwrap();

        assert!(matches!(
            log.content(&event),
            Err(LogError::CorruptBlob { .. })
        ));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn blobs_live_in_the_session_cache_beside_the_file_history() {
        let layout = temp("cache-dir");
        let mut log = log(&layout);
        let event = log.append(user_msg(&"w".repeat(5000))).unwrap();
        let hash = event.payload["blob_hash"].as_str().unwrap();

        let expected = layout.session("s_test").join("cache").join(hash);
        assert!(expected.is_file());
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn an_invalid_event_is_never_written() {
        let layout = temp("rejected");
        let mut log = log(&layout);
        let mut bad = user_msg("hi");
        bad.payload.insert("not_a_field".into(), json!(1));

        assert!(log.append(bad).is_err());
        assert!(log.read_all().unwrap().is_empty());
        assert_eq!(log.next_seq(), 0, "a rejected event must not consume a seq");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_spilled_event_still_validates_against_its_schema() {
        let layout = temp("spill-valid");
        let mut log = log(&layout);
        let event = log.append(user_msg(&"v".repeat(9000))).unwrap();
        assert_eq!(super::super::validate(&event), Ok(()));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_refused_spill_preserves_a_valid_tool_result_record() {
        let layout = temp("refused-result-spill");
        let mut log = log(&layout);
        let mut cabinet = crate::context::cabinet::Cabinet::open(&layout, crate::context::cabinet::Which::General, Policy::default()).unwrap();
        cabinet.reserve = u64::MAX / 2;
        log.set_cabinet(cabinet, layout.clone());
        let message = log.append(user_msg(&"m".repeat(9000))).unwrap();
        assert!(message.to_json().contains("NOT STORED"));
        let event = |content: &str| Event::new(0, "t", "s_test", "tool_result", payload(json!({
            "call_id": "read", "tool": "Read", "success": true,
            "result": {"content": content}, "duration_ms": 1
        })));
        log.append(event("small control")).unwrap();
        let written = log.append(event(&"r".repeat(9000))).expect("a refused spill must keep a correctly typed result record");
        assert!(written.payload["result"].is_object());
        assert!(written.payload["result"].to_string().contains("NOT STORED"));
        assert!(written.to_json().len() < 2000);
        assert_eq!(written.payload["storage"], "inline");
        assert!(written.payload.get("blob_hash").is_none());
        assert_eq!(super::super::validate(&written), Ok(()));
        assert_eq!(log.read_all().unwrap().len(), 3);
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn bulk_tool_arguments_stay_out_of_the_inline_call_record() {
        if let Some(why) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("bounded tool argument record", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh with at least 10.5 GiB free scratch space");
            return;
        }
        let layout = temp("bulk-tool-arguments");
        let mut recorded = log(&layout);
        let args = json!({"file_path": "generated.txt", "content": "bounded-content".repeat(32768)});
        let event = Event::new(0, "t", "s_test", "tool_call", payload(json!({"call_id": "bulk-write", "tool": "Write", "args": args, "budget_remaining": {"session": -1, "turn": -1}})));
        let before = file_bytes(recorded.path());
        let written = recorded.append(event).unwrap();
        let inline_bytes = file_bytes(recorded.path()) - before;
        let restored = recorded.restored(&written);
        let read_control_before = whole_history_reads_for_test();
        let read_control = recorded.read_all().unwrap();
        let read_control_after = whole_history_reads_for_test();
        drop(recorded);
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_eq!(read_control.len(), 1);
        assert_eq!(read_control_after - read_control_before, 1);
        assert_eq!(restored.payload["args"], args, "restoring the record lost the typed original tool arguments");
        eprintln!("bulk argument bytes={}, inline record bytes={inline_bytes}, whole-history observation={}", args.to_string().len(), read_control_after - read_control_before);
        assert!(inline_bytes < 16 * 1024, "bulk tool arguments remained in the inline call record: {inline_bytes} bytes");
    }

    #[test]
    fn bulk_arguments_in_both_event_shapes_have_bounded_inline_records() {
        if let Some(why) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("bounded duplicate argument records", Some(&why), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let layout = temp("bulk-argument-duplicates");
        let mut recorded = log(&layout);
        let args = json!({"file_path": "generated.txt", "content": "bounded-content".repeat(32768)});
        let turn = Event::new(0, "t", "s_test", "model_turn", payload(json!({
            "turn": 1, "tool_calls": [{"call_id": "bulk-write", "tool": "Write", "args": args}],
            "finish_reason": "tool_calls", "storage": "inline", "latency_ms": 1
        })));
        let call = Event::new(0, "t", "s_test", "tool_call", payload(json!({
            "call_id": "bulk-write", "tool": "Write", "args": args,
            "budget_remaining": {"session": -1, "turn": -1}
        })));
        let before = file_bytes(recorded.path());
        let turn = recorded.append(turn).unwrap();
        let call = recorded.append(call).unwrap();
        let inline_bytes = file_bytes(recorded.path()) - before;
        let restored_turn = recorded.restored(&turn);
        let restored_call = recorded.restored(&call);
        let reads_before = whole_history_reads_for_test();
        let history = recorded.read_all().unwrap();
        let reads = whole_history_reads_for_test() - reads_before;
        let returned_argument_bytes: usize = history.iter().map(|event| {
            match event.event_type.as_str() {
                "model_turn" => event.payload["tool_calls"][0]["args"].to_string().len(),
                "tool_call" => event.payload["args"].to_string().len(),
                _ => 0,
            }
        }).sum();
        drop(recorded);
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(reads, 1);
        assert_eq!(restored_turn.payload["tool_calls"][0]["args"], args);
        assert_eq!(restored_call.payload["args"], args);
        eprintln!("duplicate argument bytes={}, inline bytes={inline_bytes}, returned argument bytes={returned_argument_bytes}, history reads={reads}", 2 * args.to_string().len());
        assert!(inline_bytes < 32 * 1024, "both argument copies must leave the inline log: {inline_bytes}");
    }

    #[test]
    fn typed_argument_blobs_reopen_and_refuse_damage() {
        if let Some(why) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("bounded typed argument blobs", Some(&why), "this filtered library gate after the operator frees scratch space"); return;
        }
        for tool in ["Write", "Edit", "Bash", "Process", "unknown"] {
            let layout = temp(&format!("typed-arguments-{tool}"));
            let mut recorded = log(&layout);
            let args = json!({"path":"generated", "command":"printf ready", "action":"submit", "session_id":"shell", "data":"printf ready\n", "content":"bounded-content".repeat(4096)});
            let event = Event::new(0,"t","s_test","tool_call",payload(json!({"call_id":"typed","tool":tool,"args":args,"budget_remaining":{"session":-1,"turn":-1}})));
            let written = recorded.append(event).unwrap();
            assert_eq!(written.payload["args"],args);
            let hash = written.payload["args_blob_hash"].as_str().unwrap().to_string();
            drop(recorded);
            let reopened = log(&layout);
            let (events,index) = reopened.read_with_index().unwrap();
            assert_eq!(events[0].payload["args"],args);
            let raw = std::fs::read_to_string(layout.session_events("s_test")).unwrap();
            assert_eq!(index.digests.len(),1);
            assert_eq!(index.digests[0].hash, super::super::chain::LogIndex::digest(raw.trim_end_matches('\n')).hash);
            assert!(raw.len() < 4096);
            drop(reopened);
            let blob = layout.session_cache("s_test").join(&hash);
            std::fs::write(&blob,"corrupt").unwrap();
            let reader_refusal = crate::session::reading::of_session(&layout, "s_test").err().expect("the raw session reader accepted corrupt arguments").to_string();
            assert!(reader_refusal.contains("operator") && reader_refusal.contains("preserve"));
            assert!(log(&layout).read_all().is_err());
            std::fs::remove_file(&blob).unwrap();
            assert!(log(&layout).read_all().is_err());
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
    }

    #[test]
    fn argument_storage_failure_does_not_record_a_placeholder() {
        if let Some(why) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("bounded argument reserve refusal", Some(&why), "this filtered library gate after the operator frees scratch space"); return;
        }
        let layout = temp("argument-reserve");
        let mut recorded = log(&layout);
        let args = json!({"command":"printf ready", "content":"bounded-content".repeat(4096)});
        let event = Event::new(0,"t","s_test","tool_call",payload(json!({"call_id":"typed","tool":"Bash","args":args,"budget_remaining":{"session":-1,"turn":-1}})));
        let measured = layout.root().to_path_buf();
        let free = crate::sandbox::disk::free_space_for_this_thread(move |path| path.starts_with(&measured).then_some(0));
        let refusal = recorded.append(event.clone());
        drop(free);
        assert!(refusal.is_err());
        assert_eq!(file_bytes(recorded.path()),0);
        assert_eq!(recorded.next_seq(),0);
        assert_eq!(recorded.append(event).unwrap().payload["args"],args);
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn argument_history_is_verified_before_callbacks() {
        if let Some(why) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("bounded argument completeness",Some(&why),"this filtered library gate after the operator frees scratch space"); return;
        }
        for damage in ["unreadable","torn","gap","foreign","array","invalid-json","missing","corrupt"] {
            let layout=temp(&format!("argument-completeness-{damage}"));
            let recorded=log(&layout);
            let content=if damage=="array" { b"[]".as_slice() } else if damage=="invalid-json" { b"{".as_slice() } else { b"{\"command\":\"printf ready\"}".as_slice() };
            let hash=sha256_hex(content);
            let blob=layout.session_cache("s_test").join(&hash);
            std::fs::write(&blob,content).unwrap();
            let mut event=Event::new(if damage=="gap" { 1 } else { 0 },"t",if damage=="foreign" { "s_other" } else { "s_test" },"tool_call",payload(json!({"call_id":"typed","tool":"Bash","args":{},"args_blob_hash":hash,"budget_remaining":{"session":-1,"turn":-1}})));
            if damage=="unreadable" { event.payload.remove("budget_remaining"); }
            let mut raw=event.to_json();
            raw.push('\n');
            if damage=="torn" { raw.push('{'); }
            std::fs::write(recorded.path(),raw).unwrap();
            if damage=="missing" { std::fs::remove_file(&blob).unwrap(); }
            if damage=="corrupt" { std::fs::write(&blob,"corrupt").unwrap(); }
            let called=std::cell::Cell::new(false);
            let result=recorded.with_events(|_| called.set(true));
            assert!(result.is_err(),"damaged history reached its callback: {damage}");
            assert!(!called.get(),"the callback ran before refusal: {damage}");
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
    }

    #[test]
    fn a_known_history_cannot_turn_into_an_empty_callback() {
        if let Some(why)=crate::enforcement::scratch_short_of(4*1024*1024) {
            crate::enforcement::stood_down("bounded known history identity",Some(&why),"this filtered library gate after the operator frees scratch space"); return;
        }
        let mut wrong=Vec::new();
        for truncate in [false,true] {
            let layout=temp(if truncate { "known-history-truncated" } else { "known-history-removed" });
            let observer=log(&layout);
            let empty=std::cell::Cell::new(false);
            observer.with_events(|events| { assert!(events.is_empty()); empty.set(true); }).unwrap();
            assert!(empty.get(),"a genuinely new empty log was refused");
            let mut writer=log(&layout);
            writer.append(user_msg("known history control")).unwrap();
            assert_eq!(observer.read_all().unwrap().len(),1);
            if truncate { std::fs::File::create(observer.path()).unwrap(); } else { std::fs::remove_file(observer.path()).unwrap(); }
            let called=std::cell::Cell::new(false);
            let result=observer.with_events(|_| called.set(true));
            if result.is_ok() || called.get() { wrong.push(truncate); }
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
        eprintln!("known-history empty callbacks accepted after removed/truncated file: {wrong:?}");
        assert!(wrong.is_empty(),"a known recorded history became a complete empty callback");
    }

    #[test]
    fn malformed_argument_references_are_rejected_before_metadata() {
        if let Some(why)=crate::enforcement::scratch_short_of(4*1024*1024) {
            crate::enforcement::stood_down("bounded argument reference order",Some(&why),"this filtered library gate after the operator frees scratch space"); return;
        }
        fn event_for(shape:usize,reference:&str)->Event {
            let value=match shape {
                0=>json!({"call_id":"typed","tool":"Write","args":{},"args_blob_hash":reference,"budget_remaining":{"session":-1,"turn":-1}}),
                1=>json!({"turn":1,"tool_calls":[{"call_id":"typed","tool":"Write","args":{},"args_blob_hash":reference}],"finish_reason":"tool_calls","storage":"inline","latency_ms":1}),
                _=>json!({"turn":1,"provider_content":{},"provider_content_blob_hash":reference,"finish_reason":"stop","storage":"inline","latency_ms":1}),
            };
            Event::new(0,"t","s_test",if shape==0 { "tool_call" } else { "model_turn" },payload(value))
        }
        fn read(layout:&Layout,event:&Event)->(Result<Value,LogError>,bool) {
            std::fs::write(layout.session_events("s_test"),format!("{}\n",event.to_json())).unwrap();
            let recorded=log(layout);
            let called=std::cell::Cell::new(false);
            let result=recorded.with_events(|events| { called.set(true); Value::Object(events[0].payload.clone()) });
            (result,called.get())
        }
        let mut wrong=Vec::new();
        for shape in 0..3 {
            let layout=temp(&format!("reference-order-{shape}"));
            let recorded=log(&layout);
            drop(recorded);
            let object=json!({"data":"typed control"});
            let bytes=serde_json::to_vec(&object).unwrap();
            let hash=sha256_hex(&bytes);
            std::fs::write(layout.session_cache("s_test").join(&hash),bytes).unwrap();
            let (valid,called)=read(&layout,&event_for(shape,&hash));
            assert!(called,"valid in-cache reference did not reach its callback: {shape}");
            let value=valid.unwrap();
            let restored=match shape { 0=>&value["args"],1=>&value["tool_calls"][0]["args"],_=>&value["provider_content"] };
            assert_eq!(restored,&object);
            let (missing,called)=read(&layout,&event_for(shape,&"0".repeat(64)));
            assert!(!called);
            assert!(matches!(missing,Err(LogError::Io(ref why)) if why.kind()==io::ErrorKind::NotFound),"valid-format missing control did not reach bounded blob metadata: {shape}: {missing:?}");
            let outside=layout.session("s_test").join("outside");
            for reference in ["../outside".to_string(),outside.to_string_lossy().into_owned()] {
                let mut diagnostics=Vec::new();
                for present in [false,true] {
                    if present { std::fs::write(&outside,b"tiny outside control").unwrap(); }
                    let (result,called)=read(&layout,&event_for(shape,&reference));
                    assert!(!called,"invalid reference reached callback");
                    let diagnostic=result.unwrap_err().to_string();
                    if !diagnostic.starts_with("Invalid call argument reference.") { wrong.push((shape,present,diagnostic.clone())); }
                    diagnostics.push(diagnostic);
                    if present { std::fs::remove_file(&outside).unwrap(); }
                }
                if diagnostics[0]!=diagnostics[1] { wrong.push((shape,false,"outside presence changed rejection".into())); }
            }
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
        eprintln!("malformed reference validation-order differences across3fields/2paths/2presence states: {wrong:?}");
        assert!(wrong.is_empty(),"malformed reference touched metadata before validation");
    }

    #[test]
    fn a_tool_result_spills_on_its_own_content_field() {
        let layout = temp("tool-result");
        let mut log = log(&layout);
        let big = "r".repeat(6000);
        let result = json!({"content": big, "total_lines": 87});
        let event = Event::new(
            0,
            "t",
            "s_test",
            "tool_result",
            payload(json!({
                "call_id": "c1", "tool": "Read", "success": true,
                "result": result, "duration_ms": 5
            })),
        );

        let written = log.append(event).unwrap();
        assert_eq!(written.payload["storage"], "spilled");
        assert!(
            written.payload["result"].is_object(),
            "the placeholder must stay an object"
        );
        assert_eq!(written.payload["result"].as_object().unwrap().len(), 1);
        assert_eq!(
            written.payload["result"][SPILLED_BYTES].as_u64(),
            Some(result.to_string().len() as u64),
            "the spilled size must survive in the placeholder"
        );
        assert_eq!(log.content(&written).unwrap(), Some(result.to_string()));
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn an_event_type_with_no_content_field_is_left_alone() {
        let layout = temp("no-content");
        let mut log = log(&layout);
        let event = Event::new(
            0,
            "t",
            "s_test",
            "session_state_change",
            payload(json!({"from_state": "running", "to_state": "completed",
                           "reason": "task_complete"})),
        );

        let written = log.append(event).unwrap();
        assert!(!written.payload.contains_key("storage"));
        assert_eq!(log.content(&written).unwrap(), None);
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn a_custom_threshold_is_honored() {
        let layout = temp("threshold");
        let mut log = EventLog::open(&layout, "s_test", Policy::default(), 16).unwrap();
        let event = log
            .append(user_msg("this is definitely longer than sixteen bytes"))
            .unwrap();
        assert_eq!(event.payload["storage"], "spilled");
        std::fs::remove_dir_all(layout.root()).ok();
    }

    #[test]
    fn the_threshold_comes_from_config_and_falls_back_to_the_declared_default() {
        let table = crate::config::validate::defaults();
        let value = table
            .get("event_payload_inline_threshold_bytes")
            .and_then(|e| e.node.as_integer())
            .expect("the key should have a built-in default");
        assert_eq!(value as usize, DEFAULT_INLINE_THRESHOLD_BYTES);
    }

    #[test]
    fn sha256_matches_the_known_empty_hash() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_bad_middle_line_costs_one_record_and_keeps_the_cached_suffix() {
        let layout = temp("bad-middle");
        let mut log = log(&layout);
        log.append(user_msg("one")).unwrap();
        log.append(user_msg("two")).unwrap();
        let raw = std::fs::read_to_string(log.path()).unwrap();
        let (first, second) = raw.split_once('\n').unwrap();
        std::fs::write(log.path(), format!("{first}\nnot json\n{second}")).unwrap();
        let events = log.read_all().expect("one bad line must not take the log");
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].payload["content"], "two");
        assert_eq!(log.read_all().unwrap().len(), 2);
        assert!(log.reading_notice("s_test").unwrap().contains("1 line(s) could not be read"));
        log.append(user_msg("three")).unwrap();
        assert_eq!(log.read_all().unwrap().len(), 3);
        let reading = crate::session::reading::of_session(&layout, "s_test").unwrap();
        assert_eq!(reading.unreadable, 1);
        assert!(crate::session::reading::faults_notice("s_test", &reading).unwrap().contains("1 line(s) could not be read"));
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn a_corruption_count_belongs_to_the_file_that_was_read() {
        let layout = temp("bad-line-replaced");
        let log = log(&layout);
        std::fs::write(log.path(), "not json\n").unwrap();
        assert!(log.read_all().unwrap().is_empty());
        assert!(log.reading_notice("s_test").is_some());
        std::fs::remove_file(log.path()).unwrap();
        assert!(log.read_all().unwrap().is_empty());
        assert!(log.reading_notice("s_test").is_none(), "a missing file kept an old file's corruption count");
        std::fs::write(log.path(), "\n  \n").unwrap();
        assert!(log.read_all().unwrap().is_empty());
        assert!(log.reading_notice("s_test").is_none(), "blank lines became corrupt records");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn a_torn_trailing_line_does_not_lose_the_events_before_it() {
        let layout = temp("torn");
        let mut log = log(&layout);
        log.append(user_msg("one")).unwrap();
        log.append(user_msg("two")).unwrap();

        let mut raw = std::fs::read_to_string(log.path()).unwrap();
        raw.push_str("{\"seq\":2,\"ts\":\"t\",\"sess");
        std::fs::write(log.path(), raw).unwrap();

        let events = log.read_all().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].payload["content"], "two");
        std::fs::remove_dir_all(layout.root()).ok();
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn cached_event_reads_refuse_a_fifo() {
        check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap());
            let log = EventLog::open(&layout, "example", Policy::default(), 16).map_err(|why| why.to_string())?;
            relocated(path, &layout.session_events("example"), || log.read_all().map(|events| assert!(events.is_empty())).map_err(|why| why.to_string()))
        });
    }

}


#[cfg(test)]
mod unstored_message_explanation {
    use super::*;

    #[test]
    fn a_not_stored_message_does_not_claim_it_entered_whole() {
        let root = crate::storage::scratch::root().join(format!("why-not-stored-{}", std::process::id()));
        let layout = Layout::at(&root);
        let mut log = EventLog::open(&layout, "s_whyfull", Policy::default(), 4096).unwrap();
        let mut cabinet = crate::context::cabinet::Cabinet::open(
            &layout,
            crate::context::cabinet::Which::General,
            Policy::default(),
        ).unwrap();
        cabinet.reserve = u64::MAX / 2;
        log.set_cabinet(cabinet, layout.clone());
        let message = |content: String| Event::new(
            0,
            crate::events::clock::now_iso8601(),
            "s_whyfull",
            "user_msg",
            serde_json::json!({"content": content, "storage": "inline"}).as_object().unwrap().clone(),
        );
        let small = log.append(message("small control".into())).unwrap();
        let control = crate::chronicle::why::why(std::slice::from_ref(&small), small.seq).unwrap();
        assert_eq!(control.subject, "nothing was held back");
        let quoted = log.append(message(crate::context::stubs::unstored_stub(99, "user_msg", 9000))).unwrap();
        let quoted_why = crate::chronicle::why::why(std::slice::from_ref(&quoted), quoted.seq).unwrap();
        assert_eq!(quoted_why.subject, "nothing was held back");
        let large = log.append(message("x".repeat(9000))).unwrap();
        assert!(large.to_json().contains("NOT STORED"));
        assert_eq!(large.payload.get("not_stored").and_then(Value::as_bool), Some(true));
        let explanation = crate::chronicle::why::why(std::slice::from_ref(&large), large.seq).unwrap();
        let mut legacy = large.clone();
        legacy.payload.remove("not_stored");
        let legacy_why = crate::chronicle::why::why(&[legacy.clone()], legacy.seq).unwrap();
        assert!(legacy_why.subject.contains("retained notice"));
        assert!(legacy_why.rule.as_deref().unwrap().contains("cannot be independently confirmed"));
        eprintln!("low-space explanation: {} / {:?}", explanation.subject, explanation.because);
        std::fs::remove_dir_all(root).unwrap();
        assert_ne!(explanation.subject, "nothing was held back");
        assert!(explanation.because.iter().any(|reason| reason.contains("not enough room")));
        assert!(explanation.rule.as_deref().unwrap().contains("cannot be retrieved"));
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn line_counts_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"one\ntwo\n", |path, fifo| {
            assert_eq!(file_lines(path), if fifo { 0 } else { 2 });
        });
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_a_log_refusal_name_the_owner_of_the_tested_cause() {
        let space = LogError::Io(std::io::Error::from_raw_os_error(libc::ENOSPC)).remedy();
        assert!(space.contains("operator") && space.contains("outside this session") && space.contains("space"));
        let access = LogError::Io(std::io::Error::from_raw_os_error(libc::EACCES)).remedy();
        assert!(access.contains("operator") && access.contains("access") && !access.contains("Free space"));
        let history = LogError::CorruptBlob { hash: "kept".into(), actual: "changed".into() }.remedy();
        assert!(history.contains("preserve") && history.contains("operator"));
        let internal = LogError::RedactionFailure { kind: "credential".into(), message: "held".into() }.remedy();
        assert!(internal.contains("maintainer") && internal.contains("Stop") && !internal.contains("Free space"));
        let unknown = LogError::Io(std::io::Error::other("unknown")).remedy();
        assert!(unknown.contains("maintainer") && !unknown.contains("Free space"));
    }

}

#[cfg(test)]
pub(crate) mod argument_display_fixture {
    pub(crate) struct Fixture {
        pub(crate) layout: crate::storage::Layout,
        pub(crate) session: String,
        pub(crate) args: serde_json::Value,
        pub(crate) blob: std::path::PathBuf,
        root: std::path::PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
    }

    pub(crate) fn create() -> Option<Fixture> {
        if let Some(why) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("spilled argument display", Some(&why), "these filtered library gates after the operator frees scratch space");
            return None;
        }
        let root = crate::storage::scratch::root().join(format!("argument-display-{}", crate::session::live::new_id()));
        let layout = crate::storage::Layout::at(root.join("home"));
        let session = crate::session::live::new_id();
        let args = serde_json::json!({"path":"generated.txt", "content":"display-content".repeat(1024)});
        let mut log = crate::events::log::EventLog::open(&layout, &session, crate::storage::perms::Policy::default(), 256).unwrap();
        let nested = serde_json::json!({"turn":1, "tool_calls":[{"call_id":"first", "tool":"Write", "args":{"path":"ordinary.txt", "content":"ordinary-content".repeat(1024)}},{"call_id":"display", "tool":"Write", "args":args}], "finish_reason":"tool_calls", "storage":"inline", "latency_ms":1});
        log.append(crate::events::Event::new(0, "t", &session, "model_turn", nested.as_object().unwrap().clone())).unwrap();
        let event = log.append(crate::events::Event::new(0, "t", &session, "tool_call", serde_json::json!({"call_id":"display", "tool":"Write", "args":args, "budget_remaining":{"session":-1,"turn":-1}}).as_object().unwrap().clone())).unwrap();
        let blob = layout.session_cache(&session).join(event.payload["args_blob_hash"].as_str().unwrap());
        drop(log);
        let raw = crate::storage::atomic::read_lines(&layout.session_events(&session)).unwrap();
        let events: Vec<_> = raw.lines.iter().map(|line| crate::events::Event::from_json(line).unwrap()).collect();
        assert_eq!(events.len(), 2, "the display fixture must retain both event shapes");
        assert!(events[1].payload["args"].as_object().is_some_and(serde_json::Map::is_empty), "the display fixture did not actually spill arguments");
        assert!(events[0].payload["tool_calls"][0]["args_blob_hash"].is_string() && events[0].payload["tool_calls"][1]["args_blob_hash"].is_string(), "both nested argument controls must spill");
        Some(Fixture { layout, session, args, blob, root })
    }

    pub(crate) fn change(fixture: &Fixture, damage: usize) {
        match damage {
            0 => {},
            1 => std::fs::remove_file(&fixture.blob).unwrap(),
            _ => std::fs::write(&fixture.blob, b"changed cached arguments").unwrap(),
        }
    }

    pub(crate) fn repair_note(value: &serde_json::Value) -> bool {
        value.as_str().is_some_and(|text| text.contains("arguments unavailable") && text.contains("operator") && text.contains("trusted backup"))
    }
}
