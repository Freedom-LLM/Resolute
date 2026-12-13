use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::events::Event;

pub const FORMAT: &str = "resolute-chronicle-export";
pub const FORMAT_VERSION: u32 = 1;
pub const MAX_PAYLOAD_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_PAYLOAD_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
pub const RECORD_EXPORTED_EVENT: &str = "record_exported";
pub const MAX_EXPORT_EVENTS: usize = 200_000;
pub const MAX_LOG_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    NoSuchSession {
        id: String,
    },
    Occupied {
        path: PathBuf,
    },
    NotAPath {
        path: PathBuf,
    },
    NoParent {
        path: PathBuf,
    },
    NotADirectory {
        path: PathBuf,
    },
    NotExaminable {
        path: PathBuf,
        why: String,
    },
    NotNamedPlainly {
        path: PathBuf,
        segment: String,
    },
    NotWritable {
        path: PathBuf,
        why: String,
    },
    Unusable {
        path: PathBuf,
    },
    NotASession {
        id: String,
    },
    TooLarge {
        path: PathBuf,
        bytes: u64,
        ceiling: u64,
    },
    Protected {
        path: PathBuf,
        why: String,
    },
    NoRoom {
        path: PathBuf,
        why: String,
    },
    Io(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NoSuchSession { id } => write!(
                f,
                "There is no event log for session {id}. `resolute sessions --all` \
                 lists what exists."
            ),
            Error::Occupied { path } => write!(
                f,
                "{} already exists. An export never writes over a record that is \
                 already there.",
                path.display()
            ),
            Error::NotAPath { path } => write!(
                f,
                "{} is a directory. Name the file the export should be written to.",
                path.display()
            ),
            Error::NoParent { path } => write!(
                f,
                "{} names a directory that is not there. An export writes a file into a \
                 directory that already exists.",
                path.display()
            ),
            Error::NotExaminable { path, why } => write!(
                f,
                "{} could not be examined: {why}. Name a path this install can reach.",
                path.display()
            ),
            Error::NotADirectory { path } => write!(
                f,
                "{} is not a directory. An export writes a file into a directory that \
                 already exists.",
                path.display()
            ),
            Error::NotNamedPlainly { path, segment } => write!(
                f,
                "{} holds the segment `{segment}`. Name the export with a path that has \
                 no `.` or `..` in it, so no segment of it walks upwards.",
                path.display()
            ),
            Error::NotWritable { path, why } => write!(
                f,
                "{} could not be written: {why}. Name a path this install can write.",
                path.display()
            ),
            Error::Unusable { path } => write!(
                f,
                "{} is not a plain file. An export is written to a file.",
                path.display()
            ),
            Error::NotASession { id } => write!(
                f,
                "`{id}` is not a session identifier. `resolute sessions` lists them."
            ),
            Error::TooLarge {
                path,
                bytes,
                ceiling,
            } => write!(
                f,
                "{} is {bytes} bytes, past the {ceiling}-byte ceiling on the log one \
                 export will read. An export holds the log, the events parsed from it \
                 and the rendered document at once, so it needs several times the log's \
                 own size. Nothing was written.",
                path.display()
            ),
            Error::Protected { path, why } => write!(
                f,
                "{} is in a place an export is never written to, and nothing was written. {why} Name a file in a \
                 folder of the operator's own work, outside Resolute's data root.",
                path.display()
            ),
            Error::NoRoom { path, why } => write!(
                f,
                "{} was not written: {why}",
                path.display()
            ),
            Error::Io(err) => write!(f, "chronicle export: {err}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Error {
        Error::Io(err.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub path: PathBuf,
    pub bytes: u64,
    pub events: u64,
    pub blobs: u64,
    pub blobs_absent: u64,
    pub unreadable: u64,
    pub truncated: bool,
    pub event_ceiling: usize,
    pub verdict: crate::events::chain::Verdict,
    pub fingerprint: Option<String>,
    pub recorded: Result<u64, String>,
}

impl Written {
    pub fn sentence(&self) -> String {
        let mut said = format!(
            "Wrote {} events and {} stored payload(s) to {}.",
            self.events,
            self.blobs,
            self.path.display()
        );
        if self.blobs_absent > 0 {
            said.push_str(&format!(
                " {} payload(s) the events point at are named in the export without \
                 their content, each with the reason.",
                self.blobs_absent
            ));
        }
        if self.truncated {
            said.push_str(&format!(
                " The log holds more lines than the {} events this export carries, so \
                 this is the start of the session and not all of it.",
                self.event_ceiling
            ));
        }
        if self.unreadable > 0 {
            said.push_str(&format!(
                " {} line(s) could not be read as events and are counted rather than \
                 carried, so this is not every line the session wrote.",
                self.unreadable
            ));
        }
        match &self.verdict {
            crate::events::chain::Verdict::Intact { .. } | crate::events::chain::Verdict::Accepted { .. } => {
                said.push(' ');
                said.push_str(&self.verdict.sentence());
                said.push_str(
                    " That fingerprint is what the log's chain read while this copy was \
                     being taken, and whoever holds that install can compare it against \
                     the log there once they allow for what the log has recorded since. \
                     The record of this copy is one such entry, appended after the \
                     fingerprint is read, and a session still running advances its chain \
                     with every event it writes. It says nothing about whether THIS FILE \
                     has changed since, it is not a signature, and it is not proof \
                     against whoever owns that machine.",
                )
            }
            crate::events::chain::Verdict::Imported { .. }
            | crate::events::chain::Verdict::Unchained
            | crate::events::chain::Verdict::CoversNothing
            | crate::events::chain::Verdict::Unreadable { .. }
            | crate::events::chain::Verdict::Torn
            | crate::events::chain::Verdict::Malformed { .. }
            | crate::events::chain::Verdict::Duplicated { .. } => said.push_str(&format!(
                " Nothing can be said about whether this log changed before the export \
                 was taken: {}",
                self.verdict.sentence()
            )),
            verdict @ (crate::events::chain::Verdict::Edited { .. }
            | crate::events::chain::Verdict::Missing { .. }
            | crate::events::chain::Verdict::OutOfOrder { .. }
            | crate::events::chain::Verdict::Uncounted { .. }
            | crate::events::chain::Verdict::Broken { .. }
            | crate::events::chain::Verdict::Truncated { .. }
            | crate::events::chain::Verdict::Extended { .. }
            | crate::events::chain::Verdict::StartsLate { .. }) => said.push_str(&format!(
                " This session carries a chain and it does not hold: {} Nothing here is \
                 evidence that the log is what was written.",
                verdict.sentence()
            )),
        }
        if let Err(why) = &self.recorded {
            said.push_str(&format!(
                " Every other copy of a session is recorded in the log it came from and \
                 this one is not, so the log there does not account for it. The log \
                 refused the entry: {why}",
            ));
        }
        said
    }
}

#[derive(Debug)]
pub struct Built {
    pub document: Value,
    pub events: u64,
    pub blobs: u64,
    pub blobs_absent: u64,
    pub unreadable: u64,
    pub truncated: bool,
    pub event_ceiling: usize,
    pub verdict: crate::events::chain::Verdict,
    pub fingerprint: Option<String>,
}

pub fn build(layout: &crate::storage::Layout, session_id: &str) -> Result<Built, Error> {
    build_to(layout, session_id, MAX_EXPORT_EVENTS)
}

fn build_to(
    layout: &crate::storage::Layout,
    session_id: &str,
    ceiling: usize,
) -> Result<Built, Error> {
    build_within(
        layout,
        session_id,
        ceiling,
        MAX_PAYLOAD_BYTES,
        MAX_PAYLOAD_TOTAL_BYTES,
        MAX_LOG_BYTES,
    )
}

fn build_within(
    layout: &crate::storage::Layout,
    session_id: &str,
    ceiling: usize,
    payload_each: u64,
    payload_total: u64,
    log_ceiling: u64,
) -> Result<Built, Error> {
    #[cfg(test)]
    { build_within_observed(layout, session_id, ceiling, payload_each, payload_total, log_ceiling, &|_| {}) }
    #[cfg(not(test))]
    { build_within_observed(layout, session_id, ceiling, payload_each, payload_total, log_ceiling) }
}

fn build_within_observed(layout: &crate::storage::Layout, session_id: &str, ceiling: usize, payload_each: u64, payload_total: u64, log_ceiling: u64, #[cfg(test)] before_payload: &dyn Fn(&Path)) -> Result<Built, Error> {
    if !crate::session::live::is_id(session_id) {
        return Err(Error::NotASession {
            id: session_id.to_string(),
        });
    }
    let events_path = layout.session_events(session_id);
    let held = match std::fs::metadata(&events_path) {
        Ok(meta) => meta.len(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::NoSuchSession {
                id: session_id.to_string(),
            });
        }
        Err(err) => return Err(Error::Io(err.to_string())),
    };
    if held > log_ceiling {
        return Err(Error::TooLarge {
            path: events_path,
            bytes: held,
            ceiling: log_ceiling,
        });
    }

    let mut digests = Vec::new();
    let mut events = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let mut unreadable = 0u64;
    let mut truncated = false;

    let taken = crate::chronicle::read::snapshot(&events_path).map_err(|err| Error::Io(err.to_string()))?;
    let scanned = crate::storage::atomic::scan_lines(&taken.events, |_, line| {
        digests.push(crate::events::chain::LogIndex::digest(line));
        if line.trim().is_empty() || truncated {
            return;
        }
        if events.len() == ceiling {
            truncated = true;
            return;
        }
        match (Event::from_json(line), serde_json::from_str::<Value>(line)) {
            (Ok(event), Ok(value)) => {
                events.push(event);
                values.push(value);
            }
            _ => unreadable += 1,
        }
    });
    let held = scanned.map(|scan| {
        let index = crate::events::chain::LogIndex {
            digests,
            torn_tail: scan.torn_tail,
        };
        let verdict = crate::events::chain::judged_as_a_session_log(crate::events::chain::verify_index(&taken.events, &index));
        (verdict, index.torn_tail)
    });
    drop(taken);
    let (verdict, torn_tail) = held?;

    if !truncated {
        unreadable += u64::from(torn_tail);
    }

    let run = crate::chronicle::turns::assemble_run(
        session_id,
        &events,
        unreadable,
        crate::chronicle::turns::Window {
            from_seq: 0,
            truncated,
        },
    );

    let mut blobs = serde_json::Map::new();
    let mut carried_bytes = 0u64;
    for event in &events {
        let Some(hash) = event.payload.get("blob_hash").and_then(Value::as_str) else {
            continue;
        };
        if blobs.contains_key(hash) {
            continue;
        }
        if !crate::events::log::is_sha256_hex(hash) {
            blobs.insert(
                hash.to_string(),
                json!({
                    "present": Value::Null,
                    "content_carried": false,
                    "why": "what the event names as its payload hash is not a hash this \
                            install could have written, so no payload was looked for and \
                            nothing is known about whether one is held",
                }),
            );
            continue;
        }
        let path = layout.session_blob(session_id, hash);
        let held = match std::fs::metadata(&path) {
            Ok(meta) if !meta.file_type().is_file() => {
                blobs.insert(
                    hash.to_string(),
                    json!({
                        "present": Value::Null,
                        "content_carried": false,
                        "why": "the session cache has something at that path which is \
                                not a file, so nothing is known about whether the \
                                payload is held",
                    }),
                );
                continue;
            }
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                blobs.insert(
                    hash.to_string(),
                    json!({"present": false, "content_carried": false,
                     "why": "the session cache does not hold it"}),
                );
                continue;
            }
            Err(err) => {
                blobs.insert(
                    hash.to_string(),
                    json!({
                        "present": Value::Null,
                        "content_carried": false,
                        "why": format!(
                            "this install could not determine whether the session cache \
                             holds it: {err}"
                        ),
                    }),
                );
                continue;
            }
        };
        if held > payload_each {
            blobs.insert(
                hash.to_string(),
                json!({
                    "present": true,
                    "content_carried": false,
                    "bytes": held,
                    "why": format!(
                        "the payload is larger than the {payload_each}-byte ceiling an \
                         export carries, and stays in the session cache, where it can be \
                         read on the machine in the file named by this hash"
                    ),
                }),
            );
            continue;
        }
        if carried_bytes.saturating_add(held) > payload_total {
            blobs.insert(
                hash.to_string(),
                json!({
                    "present": true,
                    "content_carried": false,
                    "bytes": held,
                    "why": format!(
                        "carrying this payload would pass the {payload_total}-byte \
                         ceiling on what one export reads from the cache, so it stays \
                         there, where it can be read on the machine in the file named by \
                         this hash"
                    ),
                }),
            );
            continue;
        }
        #[cfg(test)]
        before_payload(&path);
        let cap = payload_each.min(payload_total.saturating_sub(carried_bytes));
        let bytes = match (|| -> std::io::Result<Vec<u8>> {
            use std::io::Read;
            let mut bytes = Vec::new();
            crate::storage::atomic::open_regular_file(&path, false)?.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > cap {
                return Err(std::io::Error::other(format!("{} exceeds the {cap}-byte remaining export ceiling, so its content stays in the session cache, where it can be read on the machine at that path", path.display())));
            }
            Ok(bytes)
        })() {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                blobs.insert(
                    hash.to_string(),
                    json!({"present": false, "content_carried": false,
                     "why": "the session cache does not hold it"}),
                );
                continue;
            }
            Err(err) => {
                blobs.insert(
                    hash.to_string(),
                    json!({
                        "present": true,
                        "content_carried": false,
                        "why": format!(
                            "the session cache holds it and this install could not read \
                             it: {err}"
                        ),
                    }),
                );
                continue;
            }
        };
        carried_bytes = carried_bytes.saturating_add(bytes.len() as u64);
        let actual = crate::events::log::sha256_hex(&bytes);
        let held = bytes.len();
        blobs.insert(
            hash.to_string(),
            match String::from_utf8(bytes) {
                Ok(text) => json!({
                    "present": true,
                    "content_carried": true,
                    "encoding": "utf-8",
                    "bytes": held,
                    "sha256": actual,
                    "matches_its_hash": actual == hash,
                    "content": text,
                }),
                Err(_) => json!({
                    "present": true,
                    "content_carried": false,
                    "encoding": "binary",
                    "bytes": held,
                    "sha256": actual,
                    "matches_its_hash": actual == hash,
                    "why": "the payload is not text, so its bytes are not carried; the \
                            hash of what the cache holds is here so it can be checked \
                            against the hash the event carries",
                }),
            },
        );
    }

    let blobs_carried = blobs
        .values()
        .filter(|entry| entry["content_carried"] == Value::Bool(true))
        .count() as u64;
    let absent = blobs.len() as u64 - blobs_carried;

    let fingerprint = match &verdict {
        crate::events::chain::Verdict::Intact { head, .. } => {
            Some(crate::events::chain::short(head))
        }
        _ => None,
    };

    let meta = json!({
        "session": session_id,
        "taken_at": crate::events::clock::now_iso8601(),
        "exported_by_version": env!("CARGO_PKG_VERSION"),
        "truncated": truncated,
        "event_ceiling": ceiling,
        "payload_ceiling": payload_each,
        "payload_total_ceiling": payload_total,
        "unreadable_lines": unreadable,
        "payloads_carried": blobs_carried,
        "payloads_named_without_content": absent,
        "chain": {
            "verdict": verdict.sentence(),
            "state": chain_state(&verdict),
            "unchained_lines_before": chained_from(&verdict),
            "covers_whole_log": match chained_from(&verdict) {
                Some(before) => Value::Bool(before == 0),
                None => Value::Null,
            },
            "fingerprint": fingerprint,
        },
        "reading_this": READING_THIS,
    });

    let document = json!({
        "format": FORMAT,
        "format_version": FORMAT_VERSION,
        "meta": meta,
        "run": crate::chronicle::turns::to_json(&run),
        "events": values,
        "payloads": blobs,
    });

    Ok(Built {
        document,
        events: events.len() as u64,
        blobs: blobs_carried,
        blobs_absent: absent,
        unreadable,
        truncated,
        event_ceiling: ceiling,
        verdict,
        fingerprint,
    })
}

pub const READING_THIS: &str = "The events under `events` are in the order the log holds them, up to the \
     ceiling `event_ceiling` names under `meta`, which `truncated` says whether the \
     log ran past; also under `meta`, `unreadable_lines` counts the lines within that \
     ceiling which could not be read as events, and their text is not carried. \
     Payloads too large to sit in an event are under `payloads`, keyed by the hash \
     the event carries. `bytes` is the length the cache reported and is there \
     wherever the cache could be asked; `sha256` for the bytes the cache held, \
     `matches_its_hash` saying whether that equals the hash the event carries, and \
     `encoding` for whether they are text appear only where the bytes were read. \
     Every payload entry carries `content_carried`, saying whether its bytes are in \
     this document under `content`, and one whose content is not carried says `why` \
     in its own entry. Under `meta`, `payloads_carried` and \
     `payloads_named_without_content` count those two groups, and `payload_ceiling` \
     and `payload_total_ceiling` are the limits on one payload and on all of them \
     together that this export applied. `present` is about the session cache the \
     export was taken from, not about this document: true where the cache held the \
     payload, false where it did not, and null where the cache's answer was not \
     obtained, because nothing was looked for, because the lookup itself failed, or \
     because what stands at that path is not a file. `chain` carries a `verdict` in \
     words and a `state` of `intact`, `failed`, or `unestablished` where nothing \
     about the chain could be established either way, and `covers_whole_log` with \
     `unchained_lines_before`, because a chain can be intact over only the tail of a \
     log and say nothing about the lines before it; both are null where the state is \
     not `intact`, because coverage is only measured for a chain that holds. The \
     `fingerprint` is what that chain read while this copy was being taken. Comparing \
     it against the log on the install it came from holds once you allow for what the \
     log has recorded since; the record of this copy is one such entry, and a session \
     still running advances its chain with every event it writes. `exported_by_version` \
     is the version that took this export, not the \
     version that ran the session, and the `from_seq` under `run` is where this \
     window starts rather than a sequence the log carries. It says nothing about whether THIS FILE \
     has changed since, because the \
     chain runs over the log's own line bytes and this document re-serializes them. \
     It is not a signature, and it is not proof against whoever owns the machine the \
     log came from. `run` is the same events assembled into turns. This is a raw \
     evidentiary export, not a sanitized backup. Its events and cached payloads are \
     not checked or redacted again here and may contain credentials. Payload bytes \
     stay faithful to the hashes reported with them. Everything the log holds, within \
     the ceilings above, is here in full, including the prompts and the model's \
     replies.";

pub fn chained_from(verdict: &crate::events::chain::Verdict) -> Option<u64> {
    match verdict {
        crate::events::chain::Verdict::Intact { from, .. } => Some(*from),
        _ => None,
    }
}

pub fn chain_state(verdict: &crate::events::chain::Verdict) -> &'static str {
    use crate::events::chain::Verdict;
    match verdict {
        Verdict::Intact { .. } => "intact",
        Verdict::Accepted { .. } => "accepted-import",
        Verdict::Imported { .. } => "imported",
        Verdict::Unchained
        | Verdict::CoversNothing
        | Verdict::Unreadable { .. }
        | Verdict::Torn
        | Verdict::Malformed { .. }
        | Verdict::Duplicated { .. } => "unestablished",
        Verdict::Edited { .. }
        | Verdict::Missing { .. }
        | Verdict::OutOfOrder { .. }
        | Verdict::Uncounted { .. }
        | Verdict::Broken { .. }
        | Verdict::Truncated { .. }
        | Verdict::Extended { .. }
        | Verdict::StartsLate { .. } => "failed",
    }
}

fn dot_segment_in(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str()
        .as_bytes()
        .split(|byte| *byte == b'/')
        .find(|segment| *segment == b"." || *segment == b"..")
        .map(|segment| String::from_utf8_lossy(segment).into_owned())
}

pub fn write(
    layout: &crate::storage::Layout,
    session_id: &str,
    to: &Path,
    policy: crate::storage::perms::Policy,
) -> Result<Written, Error> {
    if let Some(segment) = dot_segment_in(to) {
        return Err(Error::NotNamedPlainly {
            path: to.to_path_buf(),
            segment,
        });
    }
    let parent = match to.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    match std::fs::metadata(parent) {
        Ok(found) if found.is_dir() => {}
        Ok(_) => {
            return Err(Error::NotADirectory {
                path: parent.to_path_buf(),
            });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::NoParent {
                path: parent.to_path_buf(),
            });
        }
        Err(err) => {
            return Err(Error::NotExaminable {
                path: parent.to_path_buf(),
                why: err.to_string(),
            });
        }
    }
    match std::fs::symlink_metadata(to) {
        Ok(found) if found.file_type().is_file() => {
            return Err(Error::Occupied {
                path: to.to_path_buf(),
            });
        }
        Ok(found) if found.file_type().is_dir() => {
            return Err(Error::NotAPath {
                path: to.to_path_buf(),
            });
        }
        Ok(_) => {
            return Err(Error::Unusable {
                path: to.to_path_buf(),
            });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(Error::Io(err.to_string())),
    }
    let held = held_open_place(layout, parent, to)?;
    let through = crate::tools::beneath::descriptor_path(&held).join(to.file_name().unwrap_or_default());
    let built = build(layout, session_id)?;
    let body = serde_json::to_string_pretty(&built.document)
        .map_err(|err| Error::Io(err.to_string()))?
        + "\n";
    #[cfg(test)]
    if let Some(change) = AFTER_THE_CHECK.with(|held| held.borrow_mut().take()) {
        change();
    }
    let _space = crate::sandbox::disk::reserve_write(to, body.len() as u64, None).map_err(|why| Error::NoRoom {
        path: to.to_path_buf(),
        why: why.to_string(),
    })?;
    if let Err(err) = crate::storage::atomic::write_new(
        &through,
        body.as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    ) {
        return Err(match err.kind() {
            std::io::ErrorKind::AlreadyExists => Error::Occupied {
                path: to.to_path_buf(),
            },
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound => {
                Error::NotWritable {
                    path: to.to_path_buf(),
                    why: err.to_string(),
                }
            }
            _ => Error::Io(err.to_string()),
        });
    }
    let path = to.to_path_buf();
    let bytes = body.len() as u64;
    let recorded = record(layout, session_id, &path, bytes, &built, policy);
    Ok(Written {
        path,
        bytes,
        events: built.events,
        blobs: built.blobs,
        blobs_absent: built.blobs_absent,
        unreadable: built.unreadable,
        truncated: built.truncated,
        event_ceiling: built.event_ceiling,
        verdict: built.verdict,
        fingerprint: built.fingerprint,
        recorded,
    })
}

fn held_open_place(layout: &crate::storage::Layout, parent: &Path, to: &Path) -> Result<std::fs::File, Error> {
    let closed = |why: String| Error::Protected { path: to.to_path_buf(), why };
    let folder = std::fs::canonicalize(parent).map_err(|err| Error::NotExaminable { path: parent.to_path_buf(), why: err.to_string() })?;
    let held = crate::tools::beneath::directory_beneath(Path::new("/"), &folder).map_err(|err| Error::NotExaminable {
        path: parent.to_path_buf(),
        why: format!("it could not be held open without following a link ({err}); the operator names a folder reached through no symbolic link"),
    })?;
    let data_root = std::fs::canonicalize(layout.root()).unwrap_or_else(|_| layout.root().to_path_buf());
    if folder.starts_with(&data_root) {
        return Err(closed(format!("It lies inside Resolute's data root {}, which only Resolute writes.", data_root.display())));
    }
    match crate::sandbox::protected::protected_place(&folder.join(to.file_name().unwrap_or_default())) {
        Some(why) => Err(closed(why)),
        None => Ok(held),
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_THE_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with_a_change_after_the_check<T>(change: impl FnOnce() + 'static, run: impl FnOnce() -> T) -> T {
    AFTER_THE_CHECK.with(|held| *held.borrow_mut() = Some(Box::new(change)));
    let ran = run();
    AFTER_THE_CHECK.with(|held| *held.borrow_mut() = None);
    ran
}

pub fn operator_redactor() -> crate::sandbox::redaction::Redactor {
    let base = crate::sandbox::redaction::Redactor::new();
    match crate::config::load_for_cwd(&std::env::current_dir().unwrap_or_default()) {
        Ok(config) => crate::sandbox::redaction::from_config(Some(&config)),
        Err(_) => base,
    }
}

fn record(
    layout: &crate::storage::Layout,
    session_id: &str,
    path: &Path,
    bytes: u64,
    built: &Built,
    policy: crate::storage::perms::Policy,
) -> Result<u64, String> {
    let mut payload = serde_json::Map::new();
    payload.insert(
        "path".to_string(),
        Value::String(path.display().to_string()),
    );
    payload.insert("bytes".to_string(), Value::from(bytes));
    payload.insert("events".to_string(), Value::from(built.events));
    payload.insert("payloads".to_string(), Value::from(built.blobs));
    payload.insert("truncated".to_string(), Value::Bool(built.truncated));
    payload.insert(
        "chain_state".to_string(),
        Value::String(chain_state(&built.verdict).to_string()),
    );

    let mut log = crate::events::log::EventLog::open(
        layout,
        session_id,
        policy,
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .map_err(|err| err.to_string())?;
    log.set_redactor(operator_redactor());
    log.leave_an_unchained_log_unchained();
    let event = crate::events::Event::new(
        0,
        crate::events::clock::now_iso8601(),
        session_id,
        RECORD_EXPORTED_EVENT,
        payload,
    );
    let stamped = log.append(event).map_err(|err| err.to_string())?;
    if let Some(fault) = log.take_write_fault() {
        crate::daemon::log::note(layout, &format!("session {session_id}: {fault}"));
    }
    Ok(stamped.seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Layout;
    use crate::storage::perms::Policy;

    fn scratch(tag: &str) -> Layout {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-export-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Layout::at(dir.join("data"))
    }

    fn away(layout: &Layout) -> std::path::PathBuf {
        layout.root().parent().unwrap().to_path_buf()
    }

    fn planted(layout: &Layout, id: &str, chained: bool) {
        let dir = layout.session(id);
        std::fs::create_dir_all(layout.session_cache(id)).unwrap();
        let lines = [
            json!({"seq": 0, "ts": crate::events::clock::iso8601(21_204_000), "session": id,
                   "type": "session_start",
                   "payload": {"project_path": "/w", "model_id": "m",
                               "config_snapshot": {}, "pid": 1}}),
            json!({"seq": 1, "ts": crate::events::clock::iso8601(21_204_060), "session": id,
                   "type": "user_msg",
                   "payload": {"content": "do it", "storage": "inline"}}),
            json!({"seq": 2, "ts": crate::events::clock::iso8601(21_204_120), "session": id,
                   "type": "model_turn",
                   "payload": {"turn": 1, "finish_reason": "stop", "tokens_in": 10,
                               "tokens_out": 2, "latency_ms": 5, "storage": "spilled",
                               "blob_hash": "PLACEHOLDER"}}),
        ];
        let bytes = b"the whole answer, too large to sit in the event";
        let hash = crate::events::log::sha256_hex(bytes);
        std::fs::write(layout.session_blob(id, &hash), bytes).unwrap();

        let rendered: Vec<String> = lines
            .iter()
            .map(|line| line.to_string().replace("PLACEHOLDER", &hash))
            .collect();
        let log = dir.join("events.jsonl");
        let mut chain = crate::events::chain::Chain::beside(&log);
        for (seq, line) in rendered.iter().enumerate() {
            crate::storage::atomic::append_line(&log, line, Policy::default()).unwrap();
            if chained {
                chain
                    .extend(&log, seq as u64, line, Policy::default())
                    .unwrap();
            }
        }
    }

    #[test]
    fn an_export_joins_the_completed_answer_after_its_running_notice() {
        let layout = scratch("completed-background");
        let id = "s_answer";
        planted(&layout, id, false);
        for (seq, kind, payload) in [
            (3, "tool_call", json!({"tool":"Write","call_id":"one","args":{"path":"answer.txt"}})),
            (4, "tool_result", json!({"tool":"Write","call_id":"one","success":null,"result":{"status":"running"}})),
            (5, "tool_result", json!({"tool":"Write","call_id":"one","success":false,"error":"failed later","result":{"status":"completed"}})),
        ] {
            let event = json!({"seq":seq,"ts":crate::events::clock::iso8601(21_204_120),"session":id,"type":kind,"payload":payload});
            crate::storage::atomic::append_line(&layout.session(id).join("events.jsonl"), &event.to_string(), Policy::default()).unwrap();
        }
        let built = build(&layout, id).unwrap();
        let tool = &built.document["run"]["turns"][0]["tools"][0];
        assert_eq!(tool["success"], false);
        assert_eq!(tool["result_seq"], 5);
        assert_eq!(tool["error"], "failed later");
        std::fs::remove_dir_all(away(&layout)).unwrap();
    }

    fn planted_with_every_payload_fate(layout: &Layout, id: &str) {
        let dir = layout.session(id);
        std::fs::create_dir_all(layout.session_cache(id)).unwrap();

        let carried = b"the answer, carried in full".to_vec();
        let deleted = b"the answer the cache no longer holds".to_vec();
        let oversized = b"the answer that is too large to carry".to_vec();
        let unreadable = b"the answer behind a directory".to_vec();

        let mut hashes = Vec::new();
        for bytes in [&carried, &deleted, &oversized, &unreadable] {
            hashes.push(crate::events::log::sha256_hex(bytes));
        }
        hashes.push("not-a-sha256-hash".to_string());

        for (index, bytes) in [&carried, &deleted, &oversized, &unreadable]
            .into_iter()
            .enumerate()
        {
            std::fs::write(layout.session_blob(id, &hashes[index]), bytes).unwrap();
        }
        std::fs::remove_file(layout.session_blob(id, &hashes[1])).unwrap();
        let big = std::fs::OpenOptions::new()
            .write(true)
            .open(layout.session_blob(id, &hashes[2]))
            .unwrap();
        big.set_len(MAX_PAYLOAD_BYTES + 1).unwrap();
        drop(big);
        let blocked = layout.session_blob(id, &hashes[3]);
        std::fs::remove_file(&blocked).unwrap();
        std::fs::create_dir(&blocked).unwrap();

        let log = dir.join("events.jsonl");
        crate::storage::atomic::append_line(
            &log,
            &json!({"seq": 0, "ts": crate::events::clock::iso8601(21_204_000), "session": id,
                    "type": "session_start",
                    "payload": {"project_path": "/w", "model_id": "m",
                                "config_snapshot": {}, "pid": 1}})
            .to_string(),
            Policy::default(),
        )
        .unwrap();
        for (index, hash) in hashes.iter().enumerate() {
            let seq = index + 1;
            crate::storage::atomic::append_line(
                &log,
                &json!({"seq": seq, "ts": crate::events::clock::iso8601(21_204_060), "session": id,
                        "type": "model_turn",
                        "payload": {"turn": seq, "finish_reason": "stop",
                                    "tokens_in": 10, "tokens_out": 2, "latency_ms": 5,
                                    "storage": "spilled", "blob_hash": hash}})
                .to_string(),
                Policy::default(),
            )
            .unwrap();
        }
    }

    #[test]
    fn a_folder_swapped_for_a_link_after_the_check_is_not_written_through() {
        let layout = scratch("swapped-after-check");
        planted(&layout, "s_export1234", false);
        let out = away(&layout).join("out");
        let elsewhere = away(&layout).join("elsewhere");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let to = out.join("run.json");
        let swap = {
            let (out, elsewhere) = (out.clone(), elsewhere.clone());
            move || {
                std::fs::rename(&out, out.with_file_name("out-held")).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &out).unwrap();
            }
        };
        let written = with_a_change_after_the_check(swap, || write(&layout, "s_export1234", &to, Policy::default()));
        let (there, held) = (elsewhere.join("run.json").exists(), away(&layout).join("out-held").join("run.json").exists());
        let _ = std::fs::remove_dir_all(away(&layout));
        assert!(written.is_ok(), "the control failed: the export did not complete: {:?}", written.err());
        assert!(!there, "an export followed a folder swapped for a link after it was checked and wrote elsewhere");
        assert!(held, "the export was not written into the folder that was checked");
    }

    fn exported(tag: &str, chained: bool) -> (Layout, Value, Written) {
        let layout = scratch(tag);
        planted(&layout, "s_export1234", chained);
        let out = away(&layout).join("out");
        std::fs::create_dir_all(&out).unwrap();
        let to = out.join("run.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        (layout, document, written)
    }

    fn payload_growth_does_not_cross_a_ceiling(each: u64, total: u64) {
        let l = scratch("changed-payload-size");
        let id = "s_export1234";
        planted(&l, id, true);
        let hash = crate::events::log::sha256_hex(b"the whole answer, too large to sit in the event");
        let target = l.session_blob(id, &hash);
        let ordinary = build_within(&l, id, MAX_EXPORT_EVENTS, each, total, MAX_LOG_BYTES).unwrap();
        assert_eq!(ordinary.document["payloads"][&hash]["content_carried"], true);
        let reached = std::cell::Cell::new(false);
        let grown = build_within_observed(&l, id, MAX_EXPORT_EVENTS, each, total, MAX_LOG_BYTES, &|path| {
            if path == target { reached.set(true); std::fs::write(path, vec![b'x'; 65]).unwrap(); }
        }).unwrap();
        std::fs::remove_dir_all(away(&l)).unwrap();
        assert!(reached.get());
        let payload = &grown.document["payloads"][&hash];
        assert_eq!(payload["content_carried"], false, "replacement bytes crossed the export ceiling: {payload}");
        assert!(payload["why"].as_str().unwrap_or_default().contains("ceiling"));
        assert!(payload["why"].as_str().unwrap_or_default().contains("can be read on the machine"), "a payload left in the cache does not say where it can still be read: {payload}");
    }

    #[test]
    fn a_replaced_regular_payload_respects_its_individual_ceiling() { payload_growth_does_not_cross_a_ceiling(64, 128); }

    #[test]
    fn a_replaced_regular_payload_respects_the_remaining_total_ceiling() { payload_growth_does_not_cross_a_ceiling(128, 64); }

    #[test]
    fn an_export_marks_a_payload_replaced_by_a_pipe_unreadable() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            let l = Layout::at(fixture.parent().unwrap().join("chronicle-home"));
            let id = "s_export1234";
            planted(&l, id, true);
            let hash = crate::events::log::sha256_hex(b"the whole answer, too large to sit in the event");
            let target = l.session_blob(id, &hash);
            let reached = std::cell::Cell::new(false);
            let built = build_within_observed(&l, id, MAX_EXPORT_EVENTS, MAX_PAYLOAD_BYTES, MAX_PAYLOAD_TOTAL_BYTES, MAX_LOG_BYTES, &|path| {
                if path == target {
                    reached.set(true);
                    if fifo { std::fs::rename(fixture, path).unwrap(); }
                }
            }).unwrap();
            assert!(reached.get(), "the regular payload did not reach the post-metadata read");
            let payload = &built.document["payloads"][&hash];
            assert_eq!(payload["content_carried"], !fifo);
            if fifo {
                let why = payload["why"].as_str().unwrap();
                assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
                std::fs::rename(&target, fixture).unwrap();
            } else { assert_eq!(payload["matches_its_hash"], true); }
            std::fs::remove_dir_all(l.root()).unwrap();
        });
    }

    #[test]
    fn one_file_carries_the_events_the_turns_and_the_payloads() {
        let (layout, document, written) = exported("whole", true);
        assert_eq!(document["format"], FORMAT);
        assert_eq!(document["format_version"], FORMAT_VERSION);
        assert_eq!(document["events"].as_array().unwrap().len(), 3);
        assert_eq!(document["run"]["turns"].as_array().unwrap().len(), 1);
        assert_eq!(written.events, 3);
        assert_eq!(written.blobs, 1);
        assert!(written.bytes > 0);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_content_is_included_because_that_is_the_evidence() {
        let (layout, document, _) = exported("content", true);
        let payloads = document["payloads"].as_object().expect("payloads");
        let (hash, blob) = payloads.iter().next().expect("one payload");
        assert_eq!(blob["present"], true);
        assert_eq!(blob["encoding"], "utf-8");
        assert_eq!(
            blob["content"],
            "the whole answer, too large to sit in the event"
        );
        assert_eq!(blob["sha256"], hash.as_str());
        assert_eq!(blob["matches_its_hash"], true);
        assert_eq!(document["events"][1]["payload"]["content"], "do it");
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn every_payload_verifies_against_the_hash_the_event_carries() {
        let layout = scratch("verify-blob");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        let blob = std::fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .next()
            .expect("one blob");
        std::fs::write(&blob, b"a different answer entirely").unwrap();

        let to = away(&layout).join("out.json");
        write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        let (_, altered) = document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        assert_eq!(
            altered["matches_its_hash"], false,
            "a payload that no longer matches its hash was exported as though it did"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_payload_the_cache_no_longer_holds_is_recorded_as_absent() {
        let layout = scratch("missing-blob");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        for entry in std::fs::read_dir(&cache).unwrap().flatten() {
            std::fs::remove_file(entry.path()).unwrap();
        }
        let to = away(&layout).join("out.json");
        write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        let (_, gone) = document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        assert_eq!(gone["present"], false);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_chained_session_carries_its_fingerprint_and_says_what_it_proves() {
        let (layout, document, written) = exported("fingerprint", true);
        let fingerprint = written.fingerprint.clone().expect("a fingerprint");
        assert_eq!(fingerprint.len(), 16);
        assert_eq!(document["meta"]["chain"]["fingerprint"], fingerprint);
        assert_eq!(document["meta"]["chain"]["state"], "intact");
        let said = written.sentence();
        assert!(said.contains(&fingerprint), "{said}");
        assert!(said.contains("not a signature"), "{said}");
        assert!(
            said.contains("not proof against whoever owns that machine"),
            "{said}"
        );
        assert!(
            said.contains("says nothing about whether THIS FILE has changed"),
            "the summary does not say what the fingerprint cannot do: {said}"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn an_unchained_session_is_never_described_as_one_that_has_not_changed() {
        let (layout, document, written) = exported("unchained", false);
        assert!(written.fingerprint.is_none());
        assert_eq!(document["meta"]["chain"]["state"], "unestablished");
        assert_eq!(document["meta"]["chain"]["fingerprint"], Value::Null);
        assert_eq!(
            document["meta"]["chain"]["covers_whole_log"],
            Value::Null,
            "a session with no chain answered a coverage question the runtime never \
             established, which a script reads as a finding: {}",
            document["meta"]["chain"]
        );
        assert_eq!(
            document["meta"]["chain"]["unchained_lines_before"],
            Value::Null
        );
        let said = written.sentence();
        assert!(said.contains("carries no chain"), "{said}");
        assert!(
            !said.to_lowercase().contains("fingerprint"),
            "an unchained export claimed the chain's assurance: {said}"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn no_word_in_the_export_calls_it_signed() {
        let (layout, document, written) = exported("wording", true);
        let whole = format!("{document} {}", written.sentence()).to_lowercase();
        let words: std::collections::BTreeSet<&str> = whole
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        assert!(
            !words.contains("signed"),
            "the export calls itself signed, which it is not"
        );
        for oversold in ["tamper-proof", "tamper proof", "notarized", "notarised"] {
            assert!(
                !whole.contains(oversold),
                "the export oversells what it is: {oversold}"
            );
        }
        for unverifiable in [
            "the export has not changed",
            "this export has not changed",
            "this file has not changed",
            "the file has not changed",
        ] {
            assert!(
                !whole.contains(unverifiable),
                "the export claims a reader can check THIS FILE against the \
                 fingerprint. They cannot: the fingerprint runs over the log's own \
                 line bytes and the document re-serializes them. Claim: {unverifiable}"
            );
        }
        assert!(
            document["meta"]["reading_this"]
                .as_str()
                .is_some_and(|said| said.contains("raw evidentiary export")
                    && said.contains("may contain credentials")
                    && !said.contains("a recognized credential is not here")),
            "the export must describe faithful raw evidence, not promise a credential check it never performed"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn an_export_never_writes_over_a_record_already_there() {
        let layout = scratch("occupied");
        planted(&layout, "s_export1234", true);
        let to = away(&layout).join("out.json");
        write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let first = std::fs::read_to_string(&to).unwrap();

        let again = write(&layout, "s_export1234", &to, Policy::default());
        assert!(matches!(again, Err(Error::Occupied { .. })));
        assert_eq!(std::fs::read_to_string(&to).unwrap(), first);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_directory_is_refused_rather_than_written_into() {
        let layout = scratch("directory");
        planted(&layout, "s_export1234", true);
        let to = away(&layout).join("adirectory");
        std::fs::create_dir_all(&to).unwrap();
        assert!(matches!(
            write(&layout, "s_export1234", &to, Policy::default()),
            Err(Error::NotAPath { .. })
        ));
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_directory_that_is_not_there_is_named_rather_than_created() {
        let layout = scratch("no-parent");
        planted(&layout, "s_export1234", true);
        let absent = away(&layout).join("nowhere");
        let to = absent.join("run.json");
        assert!(matches!(
            write(&layout, "s_export1234", &to, Policy::default()),
            Err(Error::NoParent { .. })
        ));
        assert!(
            !absent.exists(),
            "a refused export created the directory it refused to write into"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_path_with_a_dot_segment_is_refused_before_anything_is_written() {
        let layout = scratch("dots");
        planted(&layout, "s_export1234", true);
        let escaped = away(&layout).join("out").join("..").join("run.json");
        assert!(matches!(
            write(&layout, "s_export1234", &escaped, Policy::default()),
            Err(Error::NotNamedPlainly { .. })
        ));
        assert!(!away(&layout).join("run.json").exists());

        let here = away(&layout).join(".").join("run.json");
        assert!(matches!(
            write(&layout, "s_export1234", &here, Policy::default()),
            Err(Error::NotNamedPlainly { .. })
        ));
        assert!(!away(&layout).join("run.json").exists());
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_target_that_is_not_a_plain_file_is_refused_by_its_type() {
        let layout = scratch("symlink");
        planted(&layout, "s_export1234", true);
        let elsewhere = away(&layout).join("planted.json");
        let to = away(&layout).join("out.json");
        std::os::unix::fs::symlink(&elsewhere, &to).unwrap();
        assert!(matches!(
            write(&layout, "s_export1234", &to, Policy::default()),
            Err(Error::Unusable { .. })
        ));
        assert!(
            !elsewhere.exists(),
            "the export was written through a symlink planted at the path it was given"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_session_named_with_anything_but_a_session_identifier_is_refused() {
        let layout = scratch("not-a-session");
        std::fs::create_dir_all(away(&layout)).unwrap();
        for named in ["../../etc/passwd", "s_one/two", "", &"x".repeat(65)] {
            let err = write(
                &layout,
                named,
                &away(&layout).join("out.json"),
                Policy::default(),
            )
            .expect_err("a session identifier that cannot exist was accepted");
            assert!(matches!(err, Error::NotASession { .. }), "{err}");
        }
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_chain_that_does_not_hold_is_never_summarized_as_a_session_without_one() {
        let layout = scratch("chain-broken");
        planted(&layout, "s_export1234", true);
        let log = layout.session("s_export1234").join("events.jsonl");
        let text = std::fs::read_to_string(&log).unwrap();
        std::fs::write(&log, text.replace("do it", "do something else")).unwrap();

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        assert!(
            !written.verdict.holds(),
            "the planted edit did not break the chain, so this proves nothing"
        );
        let said = written.sentence();
        assert!(
            !said.contains("carries no chain"),
            "a session whose chain was checked and FAILED was reported as one that \
             never had a chain: {said}"
        );
        assert!(
            said.contains("does not hold"),
            "the summary does not say the chain failed: {said}"
        );
        assert!(
            !said.to_lowercase().contains("fingerprint"),
            "a broken chain claimed the assurance an intact one buys: {said}"
        );
        assert!(written.fingerprint.is_none());

        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        assert_eq!(
            document["meta"]["chain"]["state"], "failed",
            "an edited log was reported to a machine reader as one whose chain was \
             never established, which is not the finding that was made"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_payload_that_cannot_be_read_is_not_called_one_the_cache_does_not_hold() {
        let layout = scratch("blob-unreadable");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        use std::os::unix::fs::PermissionsExt;
        let blob = std::fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .next()
            .expect("one blob");
        std::fs::set_permissions(&blob, std::fs::Permissions::from_mode(0o000)).unwrap();

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        std::fs::set_permissions(&blob, std::fs::Permissions::from_mode(0o600)).unwrap();
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        let (_, entry) = document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        let why = entry["why"].as_str().unwrap_or_default();
        assert_eq!(
            entry["present"], true,
            "a payload the cache still holds was flagged absent while its own reason \
             says it is held, so a reader keying on the field is told it was deleted: \
             {why}"
        );
        assert_eq!(entry["content_carried"], false);
        assert!(
            !why.contains("does not hold it"),
            "a payload that is present but unreadable was reported as deleted: {why}"
        );
        assert!(
            why.contains("could not read it"),
            "the reason does not say what was actually observed: {why}"
        );
        assert_eq!(
            written.blobs, 0,
            "a payload with no content was counted as carried"
        );
        assert_eq!(written.blobs_absent, 1);
        assert!(
            written.sentence().contains("without their content"),
            "{}",
            written.sentence()
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_copy_is_recorded_in_the_log_it_came_from_and_the_copy_predates_its_own_record() {
        let layout = scratch("records-itself");
        planted(&layout, "s_export1234", true);
        let log = layout.session("s_export1234").join("events.jsonl");
        let before = crate::storage::atomic::read_lines(&log)
            .unwrap()
            .lines
            .len();

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let seq = written.recorded.clone().expect("the copy is recorded");

        let after = crate::storage::atomic::read_lines(&log).unwrap();
        assert_eq!(
            after.lines.len(),
            before + 1,
            "exactly one line is added to the log"
        );
        let last = crate::events::Event::from_json(after.lines.last().unwrap()).unwrap();
        assert_eq!(last.event_type, RECORD_EXPORTED_EVENT);
        assert_eq!(last.seq, seq);
        assert_eq!(last.session, "s_export1234");
        assert_eq!(
            last.payload["path"],
            Value::String(to.display().to_string())
        );
        assert_eq!(last.payload["bytes"], Value::from(written.bytes));
        assert_eq!(last.payload["events"], Value::from(written.events));
        assert_eq!(last.payload["payloads"], Value::from(written.blobs));
        assert_eq!(last.payload["truncated"], Value::Bool(written.truncated));
        assert_eq!(
            last.payload["chain_state"],
            Value::String(chain_state(&written.verdict).to_string())
        );

        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        let carried: Vec<&Value> = document["events"].as_array().unwrap().iter().collect();
        assert!(
            carried
                .iter()
                .all(|event| event["type"].as_str() != Some(RECORD_EXPORTED_EVENT)),
            "the copy carries its own record, which it was written before"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_session_that_carries_no_chain_still_carries_none_after_a_copy_is_taken() {
        let layout = scratch("records-unchained");
        planted(&layout, "s_export1234", false);
        let chain = layout
            .session("s_export1234")
            .join(crate::events::chain::FILE);
        assert!(!chain.exists(), "the fixture starts with no chain");

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        assert!(written.recorded.is_ok(), "{:?}", written.recorded);
        assert!(
            !chain.exists(),
            "recording the copy started a chain the session never had"
        );

        let log = layout.session("s_export1234").join("events.jsonl");
        assert_eq!(
            crate::events::chain::verify(&log),
            crate::events::chain::Verdict::Unchained
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_record_of_the_copy_keeps_the_chain_whole() {
        let layout = scratch("records-and-chains");
        planted(&layout, "s_export1234", true);
        let log = layout.session("s_export1234").join("events.jsonl");
        assert!(crate::events::chain::verify(&log).holds());

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        assert!(written.recorded.is_ok(), "{:?}", written.recorded);

        let verdict = crate::events::chain::verify(&log);
        assert!(verdict.holds(), "{}", verdict.sentence());
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_copy_the_log_could_not_be_told_about_says_so_rather_than_reading_as_accounted_for() {
        let said = summarized_with(
            crate::events::chain::Verdict::Intact {
                links: 3,
                head: "a".repeat(64),
                from: 0,
            },
            false,
            Err("the log refused the event".to_string()),
        );
        assert!(
            said.contains("the log there does not account for it"),
            "{said}"
        );
        assert!(said.contains("the log refused the event"), "{said}");

        let accounted = summarized_with(
            crate::events::chain::Verdict::Intact {
                links: 3,
                head: "a".repeat(64),
                from: 0,
            },
            false,
            Ok(9),
        );
        assert!(
            !accounted.contains("the log there does not account for it"),
            "{accounted}"
        );
    }

    #[test]
    fn a_line_that_could_not_be_read_is_counted_rather_than_passed_over_in_silence() {
        let layout = scratch("unreadable-line");
        planted(&layout, "s_export1234", true);
        let log = layout.session("s_export1234").join("events.jsonl");
        crate::storage::atomic::append_line(&log, "{ this is not an event }", Policy::default())
            .unwrap();

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        assert_eq!(written.unreadable, 1);
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        assert_eq!(document["meta"]["unreadable_lines"], 1);
        assert!(
            written
                .sentence()
                .contains("not every line the session wrote"),
            "the summary claimed a whole log while a line was dropped: {}",
            written.sentence()
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_count_the_summary_gives_is_the_count_of_payloads_it_carried() {
        let layout = scratch("blob-count");
        planted(&layout, "s_export1234", true);
        for entry in std::fs::read_dir(layout.session_cache("s_export1234"))
            .unwrap()
            .flatten()
        {
            std::fs::remove_file(entry.path()).unwrap();
        }
        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        assert_eq!(
            written.blobs, 0,
            "a payload the export did not carry was counted as one it did"
        );
        assert_eq!(written.blobs_absent, 1);
        let said = written.sentence();
        assert!(said.contains("0 stored payload(s)"), "{said}");
        assert!(said.contains("without their content"), "{said}");
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        assert_eq!(document["meta"]["payloads_carried"], 0);
        assert_eq!(document["meta"]["payloads_named_without_content"], 1);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    fn summarized(verdict: crate::events::chain::Verdict, truncated: bool) -> String {
        summarized_with(verdict, truncated, Ok(4))
    }

    fn summarized_with(
        verdict: crate::events::chain::Verdict,
        truncated: bool,
        recorded: Result<u64, String>,
    ) -> String {
        Written {
            recorded,
            path: PathBuf::from("/tmp/out.json"),
            bytes: 10,
            events: 3,
            blobs: 1,
            blobs_absent: 0,
            unreadable: 0,
            truncated,
            event_ceiling: MAX_EXPORT_EVENTS,
            fingerprint: match &verdict {
                crate::events::chain::Verdict::Intact { head, .. } => {
                    Some(crate::events::chain::short(head))
                }
                _ => None,
            },
            verdict,
        }
        .sentence()
    }

    #[test]
    fn a_chain_that_observed_nothing_is_not_reported_as_one_that_failed() {
        use crate::events::chain::Verdict;
        for silent in [
            Verdict::Unchained,
            Verdict::CoversNothing,
            Verdict::Unreadable {
                why: "the chain file could not be opened".to_string(),
            },
            Verdict::Torn,
            Verdict::Malformed { at: 9 },
            Verdict::Duplicated { seq: 1 },
        ] {
            let said = summarized(silent.clone(), false);
            assert!(
                !said.contains("does not hold"),
                "a chain that answered nothing was reported as one that FAILED, which \
                 is a finding the runtime never made: {said}"
            );
            assert!(
                said.contains("Nothing can be said about whether this log changed"),
                "{said}"
            );
            assert!(!said.to_lowercase().contains("fingerprint"), "{said}");
        }
    }

    #[test]
    fn a_chain_that_covers_only_the_tail_never_reads_as_one_that_covers_the_run() {
        let head = "a".repeat(64);
        let partial = crate::events::chain::Verdict::Intact {
            links: 3,
            head: head.clone(),
            from: 5,
        };
        let whole = crate::events::chain::Verdict::Intact {
            links: 3,
            head,
            from: 0,
        };
        let said = summarized(partial, false);
        assert!(
            said.contains("written without a chain"),
            "a chain covering only the tail of the log was summarized as though it \
             covered the run, so the events written before it are unaccounted for \
             and the reader is not told: {said}"
        );
        assert!(said.to_lowercase().contains("fingerprint"), "{said}");
        assert_ne!(
            said,
            summarized(whole, false),
            "a chain covering part of the log reads exactly like one covering all of it"
        );
    }

    #[test]
    fn a_chain_that_failed_is_reported_as_a_failure_in_its_own_words() {
        use crate::events::chain::Verdict;
        for broken in [
            Verdict::Edited { seq: 4 },
            Verdict::Missing { seq: 2 },
            Verdict::Broken { seq: 7 },
            Verdict::OutOfOrder { seq: 3 },
            Verdict::Uncounted {
                claimed: 5,
                found: 2,
            },
            Verdict::Truncated {
                chained: 9,
                logged: 4,
            },
            Verdict::Extended {
                chained: 4,
                logged: 9,
            },
        ] {
            let said = summarized(broken.clone(), false);
            assert!(
                said.contains("does not hold"),
                "a failed chain was not reported as a failure: {said}"
            );
            assert!(
                !said.contains("Nothing can be said about whether this log changed"),
                "a chain that FAILED was reported as one that answered nothing: {said}"
            );
            assert!(said.contains(&broken.sentence()), "{said}");
        }
    }

    #[test]
    fn an_export_that_stopped_at_the_ceiling_says_so_in_the_one_line_an_operator_reads() {
        let said = summarized(crate::events::chain::Verdict::Unchained, true);
        assert!(
            said.contains("not all of it"),
            "an export that carries the start of a session was summarized as though \
             it carried the whole one: {said}"
        );
        let whole = summarized(crate::events::chain::Verdict::Unchained, false);
        assert!(!whole.contains("not all of it"), "{whole}");
    }

    #[test]
    fn a_payload_that_is_not_text_is_not_counted_as_one_whose_content_was_carried() {
        let layout = scratch("binary-blob");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        let blob = std::fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .next()
            .expect("one blob");
        std::fs::write(&blob, [0xff_u8, 0xfe, 0x00, 0x01]).unwrap();

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        let (_, entry) = document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        assert_eq!(entry["encoding"], "binary");
        assert_eq!(entry["present"], true);
        assert_eq!(
            entry["content_carried"], false,
            "a payload whose bytes are not in the document was marked as carried"
        );
        assert!(
            entry["why"].as_str().is_some_and(|why| !why.is_empty()),
            "a payload named without its content does not say why: {entry}"
        );
        assert_eq!(
            written.blobs, 0,
            "a payload with no content in the document was counted as one that was \
             carried, so the summary claims evidence the file does not hold"
        );
        assert_eq!(written.blobs_absent, 1);
        assert_eq!(document["meta"]["payloads_carried"], 0);
        assert_eq!(document["meta"]["payloads_named_without_content"], 1);
        assert!(
            written.sentence().contains("without their content"),
            "{}",
            written.sentence()
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn every_payload_says_whether_its_content_is_in_the_document() {
        let layout = scratch("carried-flag");
        planted_with_every_payload_fate(&layout, "s_export1234");
        let document = build(&layout, "s_export1234").unwrap().document;
        let mut without_content = 0;
        for (hash, entry) in document["payloads"].as_object().expect("payloads") {
            assert!(
                entry["content_carried"].is_boolean(),
                "payload {hash} does not say whether its content is here: {entry}"
            );
            if entry["content_carried"] == Value::Bool(true) {
                assert!(entry["content"].is_string(), "{entry}");
            } else {
                without_content += 1;
                assert!(
                    entry["why"].as_str().is_some_and(|why| !why.is_empty()),
                    "payload {hash} carries no content and does not say why: {entry}"
                );
            }
        }
        assert!(
            without_content == 4,
            "the fixture reached only {without_content} payloads without content, so \
             the branch this test is named for is barely exercised"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_turns_never_say_the_run_is_whole_while_the_document_says_it_is_not() {
        let layout = scratch("window");
        planted(&layout, "s_export1234", true);

        let whole = build_to(&layout, "s_export1234", 200_000).unwrap();
        assert_eq!(whole.document["meta"]["truncated"], false);
        assert_eq!(whole.document["run"]["truncated"], false);
        assert_eq!(whole.document["run"]["partial"], false);

        let short = build_to(&layout, "s_export1234", 2).unwrap();
        assert_eq!(short.document["meta"]["truncated"], true);
        assert_eq!(
            short.document["run"]["truncated"], true,
            "the turns block says the run is whole while the document says it was cut \
             at the ceiling, so a reader of one is told the opposite of the other"
        );
        assert_eq!(
            short.document["run"]["partial"], true,
            "a run cut at the ceiling did not report itself as partial"
        );
        assert_eq!(short.document["meta"]["event_ceiling"], 2);
        assert_eq!(short.events, 2);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn no_payload_entry_calls_a_payload_absent_while_its_reason_says_it_is_held() {
        let layout = scratch("present-coherent");
        planted_with_every_payload_fate(&layout, "s_export1234");
        let built = build(&layout, "s_export1234").unwrap();
        let payloads = built.document["payloads"].as_object().expect("payloads");
        let outcomes: std::collections::BTreeSet<String> = payloads
            .values()
            .map(|entry| {
                format!(
                    "{}/{}/{}",
                    entry["present"],
                    entry["content_carried"],
                    entry["why"]
                        .as_str()
                        .unwrap_or("carried")
                        .split(',')
                        .next()
                        .unwrap_or("")
                )
            })
            .collect();
        assert_eq!(
            outcomes.len(),
            5,
            "the fixture produced {} distinct payload outcomes, not the five it is \
             built to reach, so the branches below are not all exercised: {outcomes:?}",
            outcomes.len()
        );

        let mut absent = 0;
        let mut held_without_content = 0;
        let mut undetermined = 0;
        for (hash, entry) in payloads {
            let why = entry["why"].as_str().unwrap_or_default();
            let present = &entry["present"];
            assert!(
                present.is_boolean() || present.is_null(),
                "payload {hash} says nothing usable about the cache: {entry}"
            );
            match present {
                Value::Bool(false) => {
                    absent += 1;
                    assert!(
                        !why.contains("stays in the session cache")
                            && !why.contains("cache holds it")
                            && !why.contains("stays there"),
                        "payload {hash} is flagged absent while its own reason says \
                         the cache holds it: {entry}"
                    );
                }
                Value::Bool(true) if entry["content_carried"] == Value::Bool(false) => {
                    held_without_content += 1;
                    assert!(!why.is_empty(), "payload {hash} carries no reason: {entry}");
                }
                Value::Null => {
                    undetermined += 1;
                    assert!(
                        !why.is_empty(),
                        "payload {hash} says nothing was determined and does not say why"
                    );
                }
                _ => {}
            }
        }
        assert!(
            absent >= 1 && held_without_content >= 1 && undetermined >= 1,
            "the fixture did not exercise the branches this test is named for: \
             {absent} absent, {held_without_content} held without content, \
             {undetermined} undetermined"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_payload_too_large_to_carry_is_not_reported_as_one_the_cache_lost() {
        let layout = scratch("oversized");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        let blob = std::fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .next()
            .expect("one blob");
        let file = std::fs::OpenOptions::new().write(true).open(&blob).unwrap();
        file.set_len(MAX_PAYLOAD_BYTES + 1).unwrap();
        drop(file);

        let to = away(&layout).join("out.json");
        let written = write(&layout, "s_export1234", &to, Policy::default()).unwrap();
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&to).unwrap()).unwrap();
        let (_, entry) = document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        assert_eq!(
            entry["present"], true,
            "a payload the cache still holds was flagged absent because it was too \
             large to carry, so a reader is told the session lost it: {entry}"
        );
        assert_eq!(entry["content_carried"], false);
        assert!(
            entry["why"]
                .as_str()
                .is_some_and(|why| why.contains("stays in the session cache")),
            "{entry}"
        );
        assert!(entry["why"].as_str().is_some_and(|why| why.contains("can be read on the machine")), "a payload too large to carry does not say where it can still be read: {entry}");
        assert_eq!(document["meta"]["payload_ceiling"], MAX_PAYLOAD_BYTES);
        assert_eq!(written.blobs, 0);
        assert_eq!(written.blobs_absent, 1);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_cache_that_cannot_be_asked_is_not_answered_for() {
        use std::os::unix::fs::PermissionsExt;
        let layout = scratch("cache-unaskable");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o000)).unwrap();

        let built = build(&layout, "s_export1234");
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
        let built = built.unwrap();
        let (_, entry) = built.document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        assert_eq!(
            entry["present"],
            Value::Null,
            "the export answered for a cache it could not ask, so a reader is told \
             something the runtime never established: {entry}"
        );
        assert_eq!(entry["content_carried"], false);
        assert!(
            entry["why"]
                .as_str()
                .is_some_and(|why| why.contains("could not determine")),
            "{entry}"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn payloads_stop_at_the_total_one_export_reads_and_the_rest_stay_in_the_cache() {
        let layout = scratch("payload-total");
        planted_with_every_payload_fate(&layout, "s_export1234");
        let built = build_within(
            &layout,
            "s_export1234",
            200_000,
            MAX_PAYLOAD_BYTES,
            1,
            MAX_LOG_BYTES,
        )
        .unwrap();
        let refused: Vec<&Value> = built.document["payloads"]
            .as_object()
            .unwrap()
            .values()
            .filter(|entry| {
                entry["why"]
                    .as_str()
                    .is_some_and(|why| why.contains("would pass the 1-byte ceiling"))
            })
            .collect();
        assert!(
            !refused.is_empty(),
            "the total ceiling refused nothing, so nothing here measures it: {:?}",
            built.document["payloads"]
        );
        for entry in refused {
            assert_eq!(entry["present"], true);
            assert_eq!(entry["content_carried"], false);
            assert!(entry["why"].as_str().is_some_and(|why| why.contains("can be read on the machine")), "a payload past the total does not say where it can still be read: {entry}");
        }
        assert_eq!(built.blobs, 0);
        assert_eq!(built.document["meta"]["payload_total_ceiling"], 1);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_line_the_log_holds_that_is_not_an_event_is_counted_rather_than_carried() {
        let layout = scratch("valid-json-not-event");
        planted(&layout, "s_export1234", true);
        let log = layout.session("s_export1234").join("events.jsonl");
        crate::storage::atomic::append_line(
            &log,
            &json!({"seq": 9, "ts": crate::events::clock::iso8601(21_204_540), "session": "s_export1234"}).to_string(),
            Policy::default(),
        )
        .unwrap();

        let built = build(&layout, "s_export1234").unwrap();
        assert_eq!(
            built.unreadable, 1,
            "a line that parses as JSON but not as an event was neither carried nor \
             counted, so it left the record with no trace at all"
        );
        assert_eq!(built.document["meta"]["unreadable_lines"], 1);
        assert_eq!(built.document["events"].as_array().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_field_a_script_reads_says_the_same_as_the_sentence_a_person_reads() {
        use crate::events::chain::Verdict;
        let head = "a".repeat(64);
        let every = [
            Verdict::Intact {
                links: 3,
                head: head.clone(),
                from: 0,
            },
            Verdict::Intact {
                links: 3,
                head: head.clone(),
                from: 5,
            },
            Verdict::Unchained,
            Verdict::CoversNothing,
            Verdict::Unreadable {
                why: "the chain file could not be opened".to_string(),
            },
            Verdict::Torn,
            Verdict::Malformed { at: 9 },
            Verdict::Duplicated { seq: 1 },
            Verdict::Edited { seq: 4 },
            Verdict::Missing { seq: 2 },
            Verdict::OutOfOrder { seq: 3 },
            Verdict::Uncounted {
                claimed: 5,
                found: 2,
            },
            Verdict::Broken { seq: 7 },
            Verdict::Truncated {
                chained: 9,
                logged: 4,
            },
            Verdict::Extended {
                chained: 4,
                logged: 9,
            },
        ];
        for verdict in every {
            let state = chain_state(&verdict);
            let said = summarized(verdict.clone(), false);
            match state {
                "intact" => {
                    assert!(said.to_lowercase().contains("fingerprint"), "{said}");
                    assert!(!said.contains("does not hold"), "{said}");
                    let covers = chained_from(&verdict) == Some(0);
                    assert!(chained_from(&verdict).is_some());
                    assert_eq!(
                        covers,
                        !said.contains("written without a chain"),
                        "the field a script reads says this chain covers the whole log \
                         while the sentence a person reads says it covers only the \
                         tail, or the other way about: {said}"
                    );
                }
                "failed" => assert!(
                    said.contains("does not hold"),
                    "the field a script reads says this chain FAILED while the sentence \
                     a person reads says otherwise, so the two disagree about the same \
                     verdict: {said}"
                ),
                "unestablished" => assert!(
                    said.contains("Nothing can be said about whether this log changed"),
                    "the field a script reads says nothing was established while the \
                     sentence a person reads makes a finding: {said}"
                ),
                other => panic!("{other} is not one of the three states"),
            }
            if state != "intact" {
                assert_eq!(
                    chained_from(&verdict),
                    None,
                    "a verdict that established nothing about coverage still reported \
                     a coverage figure, which a script would read as a finding"
                );
            }
        }
    }

    #[test]
    fn a_log_past_the_ceiling_is_refused_by_name_and_size_rather_than_read() {
        let layout = scratch("log-too-large");
        planted(&layout, "s_export1234", true);
        let log = layout.session("s_export1234").join("events.jsonl");
        let held = std::fs::metadata(&log).unwrap().len();

        let err = build_within(
            &layout,
            "s_export1234",
            200_000,
            MAX_PAYLOAD_BYTES,
            MAX_PAYLOAD_TOTAL_BYTES,
            8,
        )
        .expect_err("a log past the ceiling was read anyway");
        assert!(matches!(err, Error::TooLarge { .. }), "{err}");
        let said = err.to_string();
        assert!(said.contains(&held.to_string()), "{said}");
        assert!(said.contains("8-byte ceiling"), "{said}");
        assert!(
            said.contains("events.jsonl"),
            "the refusal does not name the log it refused: {said}"
        );
        assert!(said.contains("Nothing was written"), "{said}");

        assert!(
            build_within(
                &layout,
                "s_export1234",
                200_000,
                MAX_PAYLOAD_BYTES,
                MAX_PAYLOAD_TOTAL_BYTES,
                held
            )
            .is_ok(),
            "a log exactly at the ceiling was refused"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_cache_entry_that_is_not_a_file_is_not_answered_for_either_way() {
        let layout = scratch("blob-not-a-file");
        planted(&layout, "s_export1234", true);
        let cache = layout.session_cache("s_export1234");
        let blob = std::fs::read_dir(&cache)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .next()
            .expect("one blob");
        std::fs::remove_file(&blob).unwrap();
        std::fs::create_dir(&blob).unwrap();

        let built = build(&layout, "s_export1234").unwrap();
        let (_, entry) = built.document["payloads"]
            .as_object()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        assert_eq!(
            entry["present"],
            Value::Null,
            "a directory standing where a payload should be was reported as the cache \
             HOLDING the payload, which is not what the runtime observed: {entry}"
        );
        assert_eq!(entry["content_carried"], false);
        assert!(
            entry["why"]
                .as_str()
                .is_some_and(|why| why.contains("not a file")),
            "{entry}"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_parent_that_is_there_but_is_not_a_directory_is_named_for_what_it_is() {
        let layout = scratch("parent-not-a-dir");
        planted(&layout, "s_export1234", true);
        let occupied = away(&layout).join("afile");
        std::fs::write(&occupied, b"not a directory").unwrap();
        assert!(
            matches!(
                write(
                    &layout,
                    "s_export1234",
                    &occupied.join("run.json"),
                    Policy::default()
                ),
                Err(Error::NotADirectory { .. })
            ),
            "a parent that is there but is a file was reported as one that is not there"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_document_carries_the_limits_on_its_own_fingerprint() {
        let layout = scratch("caveats");
        planted_with_every_payload_fate(&layout, "s_export1234");
        let document = build(&layout, "s_export1234").unwrap().document;
        let legend = document["meta"]["reading_this"]
            .as_str()
            .expect("reading_this");
        let meta = document["meta"].as_object().expect("meta");
        let mut named: Vec<String> = Vec::new();
        for key in meta.keys() {
            if matches!(
                key.as_str(),
                "session" | "taken_at" | "exported_by_version" | "reading_this"
            ) {
                continue;
            }
            if key == "chain" {
                for inner in meta["chain"].as_object().expect("chain").keys() {
                    named.push(format!("meta.chain.{inner}"));
                    assert!(
                        legend.contains(inner.as_str()),
                        "the file carries a field it never explains: meta.chain.{inner}"
                    );
                }
                continue;
            }
            named.push(format!("meta.{key}"));
            assert!(
                legend.contains(key.as_str()),
                "the file a reader gets without the install that made it carries a \
                 field the file itself never explains: meta.{key}"
            );
        }
        for (hash, entry) in document["payloads"].as_object().expect("payloads") {
            for key in entry.as_object().expect("a payload entry").keys() {
                named.push(format!("payloads.{key}"));
                assert!(
                    legend.contains(key.as_str()),
                    "the file carries a field it never explains: the entry for {hash} \
                     has {key}"
                );
            }
        }
        for key in document.as_object().expect("a document").keys() {
            named.push(key.clone());
            assert!(
                legend.contains(key.as_str())
                    || matches!(key.as_str(), "format" | "format_version"),
                "the file carries a top-level field it never explains: {key}"
            );
        }
        named.sort();
        named.dedup();
        assert_eq!(
            named,
            vec![
                "events".to_string(),
                "format".to_string(),
                "format_version".to_string(),
                "meta".to_string(),
                "meta.chain.covers_whole_log".to_string(),
                "meta.chain.fingerprint".to_string(),
                "meta.chain.state".to_string(),
                "meta.chain.unchained_lines_before".to_string(),
                "meta.chain.verdict".to_string(),
                "meta.event_ceiling".to_string(),
                "meta.payload_ceiling".to_string(),
                "meta.payload_total_ceiling".to_string(),
                "meta.payloads_carried".to_string(),
                "meta.payloads_named_without_content".to_string(),
                "meta.truncated".to_string(),
                "meta.unreadable_lines".to_string(),
                "payloads".to_string(),
                "payloads.bytes".to_string(),
                "payloads.content".to_string(),
                "payloads.content_carried".to_string(),
                "payloads.encoding".to_string(),
                "payloads.matches_its_hash".to_string(),
                "payloads.present".to_string(),
                "payloads.sha256".to_string(),
                "payloads.why".to_string(),
                "run".to_string(),
            ],
            "the set of fields the document carries has changed; every one of them \
             must be explained by the file itself, because the file is meant to be \
             read without the install that made it"
        );
        for stated in [
            "is not a signature",
            "says nothing about whether THIS FILE has changed",
            "covers_whole_log",
            "raw evidentiary export",
            "may contain credentials",
            "Payload bytes stay faithful to the hashes reported with them",
            "once you allow for what the log has recorded since",
            "the record of this copy is one such entry",
        ] {
            assert!(
                legend.contains(stated),
                "the file a reader gets without the install that made it does not carry \
                 this limit on what it proves: {stated}"
            );
        }
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_document_whose_chain_starts_partway_reads_as_failed_to_a_script() {
        let layout = scratch("tail-chain");
        let id = "s_export1234";
        let dir = layout.session(id);
        std::fs::create_dir_all(layout.session_cache(id)).unwrap();
        let log = dir.join("events.jsonl");

        let lines: Vec<String> = (0..4)
            .map(|index| {
                let seq = 100 + index;
                json!({"seq": seq, "ts": crate::events::clock::iso8601(21_204_000), "session": id,
                       "type": "user_msg",
                       "payload": {"content": "do it", "storage": "inline"}})
                .to_string()
            })
            .collect();
        for line in &lines[..2] {
            crate::storage::atomic::append_line(&log, line, Policy::default()).unwrap();
        }
        let auth = crate::events::auth::Auth::create(&log, 2, None).unwrap();
        let mut head = auth.anchor();
        let mut body = String::from("start 2\n");
        for (index, line) in lines.iter().enumerate().skip(2) {
            crate::storage::atomic::append_line(&log, line, Policy::default()).unwrap();
            let link = auth.link(&head, 100 + index as u64, crate::events::log::sha256(line.as_bytes()));
            head = crate::events::chain::hex_of(&link.running);
            body.push_str(&link.render());
            body.push('\n');
        }
        std::fs::write(log.with_file_name(crate::events::chain::FILE), body).unwrap();

        let built = build(&layout, id).unwrap();
        let chain_meta = &built.document["meta"]["chain"];
        assert_eq!(
            chain_meta["state"], "failed",
            "a session chain that begins partway through its log was reported to a script \
             as holding: {chain_meta}"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_directory_this_install_cannot_write_is_named_back_with_the_reason() {
        use std::os::unix::fs::PermissionsExt;
        let layout = scratch("parent-unwritable");
        planted(&layout, "s_export1234", true);
        let closed = away(&layout).join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o500)).unwrap();

        let attempted = write(
            &layout,
            "s_export1234",
            &closed.join("run.json"),
            Policy::default(),
        );
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();

        match attempted {
            Err(Error::NotWritable { path, why }) => {
                assert!(
                    !why.is_empty(),
                    "the refusal does not say what was observed"
                );
                assert!(path.to_string_lossy().contains("closed"), "{path:?}");
            }
            other => panic!("a directory this install cannot write was answered with {other:?}"),
        }
        assert!(!closed.join("run.json").exists());

        let sealed = away(&layout).join("sealed");
        let inside = sealed.join("within");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();

        let asked = write(
            &layout,
            "s_export1234",
            &inside.join("run.json"),
            Policy::default(),
        );
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
        match asked {
            Err(Error::NotExaminable { why, .. }) => {
                assert!(
                    !why.is_empty(),
                    "the refusal does not say what was observed"
                );
            }
            other => panic!(
                "a parent this install could not even examine was answered with \
                 {other:?}, which claims something about it that was never observed"
            ),
        }
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn a_session_with_no_log_is_named_rather_than_exported_empty() {
        let layout = scratch("absent");
        std::fs::create_dir_all(away(&layout)).unwrap();
        let err = write(
            &layout,
            "s_nothere",
            &away(&layout).join("out.json"),
            Policy::default(),
        )
        .expect_err("an absent session exported");
        assert!(err.to_string().contains("s_nothere"), "{err}");
        assert!(!away(&layout).join("out.json").exists());
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn the_export_transmits_nothing_and_reaches_no_network() {
        let source = include_str!("export.rs");
        let shipping = crate::reachability::strip_test_blocks(source);
        for reached in [
            "reqwest",
            "ureq",
            "hyper",
            "curl",
            "http://",
            "https://",
            "TcpStream",
            "UdpSocket",
            "UnixStream",
            "socket",
            "Command::new",
            "upload",
            "send(",
            "post(",
        ] {
            assert!(
                !shipping.contains(reached),
                "the export reaches the network: {reached}"
            );
        }
    }

    #[test]
    fn the_file_is_created_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, _, written) = exported("perms", true);
        let mode = std::fs::metadata(&written.path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(away(&layout));
    }

    #[test]
    fn an_export_reads_on_its_own_without_the_install_that_made_it() {
        let (layout, document, _) = exported("offline", true);
        for key in [
            "format",
            "format_version",
            "meta",
            "run",
            "events",
            "payloads",
        ] {
            assert!(document.get(key).is_some(), "{key} is missing");
        }
        assert!(document["meta"]["taken_at"].as_str().is_some());
        assert!(document["meta"]["exported_by_version"].as_str().is_some());
        assert!(
            document["meta"]["reading_this"]
                .as_str()
                .is_some_and(|said| said.len() > 100),
            "the export does not say how to read itself"
        );
        let _ = std::fs::remove_dir_all(away(&layout));
    }
}
