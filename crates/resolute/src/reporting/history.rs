use serde_json::{Value, json};

pub const HISTORY_FILE: &str = "metrics.jsonl";

pub const DEFAULT_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub metric: String,
    pub value: Value,
    pub reporter: String,
    pub project: String,
    pub session: String,
    pub seq: u64,
    pub ts: String,
    pub task_id: Option<String>,
}

impl HistoryEntry {
    pub fn to_json(&self) -> Value {
        json!({
            "metric": self.metric,
            "value": self.value,
            "reporter": self.reporter,
            "project": self.project,
            "session": self.session,
            "seq": self.seq,
            "ts": self.ts,
            "task_id": self.task_id,
        })
    }

    pub fn to_line(&self) -> String {
        self.to_json().to_string()
    }

    pub fn from_json(value: &Value) -> Option<HistoryEntry> {
        Some(HistoryEntry {
            metric: value.get("metric")?.as_str()?.to_string(),
            value: value.get("value")?.clone(),
            reporter: value.get("reporter")?.as_str()?.to_string(),
            project: value.get("project")?.as_str()?.to_string(),
            session: value.get("session")?.as_str()?.to_string(),
            seq: value.get("seq")?.as_u64()?,
            ts: value.get("ts")?.as_str()?.to_string(),
            task_id: value
                .get("task_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        })
    }

    pub fn parse_line(line: &str) -> Option<HistoryEntry> {
        HistoryEntry::from_json(&serde_json::from_str::<Value>(line).ok()?)
    }
}

pub fn epoch_of(ts: &str) -> u64 {
    crate::events::clock::epoch_from_iso8601(ts)
        .unwrap_or(0)
        .max(0) as u64
}

pub fn parse(contents: &str) -> Vec<HistoryEntry> {
    contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(HistoryEntry::parse_line)
        .collect()
}

pub fn try_parse(contents: &str) -> Option<Vec<HistoryEntry>> {
    contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(HistoryEntry::parse_line)
        .collect()
}

pub fn history(entries: &[HistoryEntry], metric: &str, limit: usize) -> Vec<HistoryEntry> {
    entries
        .iter()
        .rev()
        .filter(|entry| entry.metric == metric)
        .take(limit)
        .cloned()
        .collect()
}

pub fn reports_of_metric(entries: &[HistoryEntry], metric: &str) -> usize {
    entries.iter().filter(|entry| entry.metric == metric).count()
}

pub fn latest_per_metric(entries: &[HistoryEntry]) -> Vec<(String, Value, String)> {
    let mut out: Vec<(String, Value, String)> = Vec::new();
    for entry in entries {
        match out.iter_mut().find(|(name, _, _)| *name == entry.metric) {
            Some(slot) => {
                slot.1 = entry.value.clone();
                slot.2 = entry.ts.clone();
            }
            None => out.push((entry.metric.clone(), entry.value.clone(), entry.ts.clone())),
        }
    }
    out
}

pub const NO_QUERY_ENGINE: &str = "History is a flat JSONL file read and filtered on query. No database engine, no query \
     language, and no LLM anywhere in the retrieval path.";

pub const IS_REBUILDABLE: &str = "metrics.jsonl is derived from metric_reported events in the session logs and can be rebuilt \
     from them at any time.";

pub fn entry_of(event: &crate::events::Event) -> Option<HistoryEntry> {
    let str_field = |key: &str| {
        event
            .payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Some(HistoryEntry {
        metric: str_field("metric")?,
        value: event.payload.get("value").cloned()?,
        reporter: str_field("reporter")?,
        project: str_field("project")?,
        session: event.session.clone(),
        seq: event
            .payload
            .get("reported_seq")
            .and_then(Value::as_u64)
            .unwrap_or(event.seq),
        ts: str_field("reported_ts").unwrap_or_else(|| event.ts.clone()),
        task_id: str_field("task_id"),
    })
}

pub struct Derived {
    pub entry: HistoryEntry,
    pub stamped: bool,
}

pub struct MergedRead {
    pub entries: Vec<HistoryEntry>,
    pub unread_lines: usize,
    pub recovered: usize,
}

pub fn read_merged(raw: &[u8], project: &str, events: &[crate::events::Event]) -> MergedRead {
    let kept = entries_of(raw);
    let entries = merge(&kept, &entries_from_events(project, events));
    let recovered = entries.len().saturating_sub(kept.len());
    MergedRead { entries, unread_lines: unread_of(raw), recovered }
}

pub struct ReportEvents {
    pub events: Vec<crate::events::Event>,
    pub unread_logs: Vec<String>,
    pub unread_lines: usize,
}

pub fn project_session_reports(layout: &crate::storage::Layout, root: &std::path::Path) -> ReportEvents {
    let mut found = ReportEvents { events: Vec::new(), unread_logs: Vec::new(), unread_lines: 0 };
    let ids = match crate::cli::sessions_cmd::try_session_ids(layout) {
        Ok(ids) => ids,
        Err(why) => {
            found.unread_logs.push(format!("{} ({why})", layout.sessions().display()));
            return found;
        }
    };
    for id in ids {
        let Some(meta) = crate::session::Meta::read(layout, &id) else { continue; };
        let Ok(canonical) = std::fs::canonicalize(&meta.project_path) else { continue; };
        if canonical != root || crate::memory::legacy_project_path_key(&meta.project_path) != crate::memory::legacy_project_path_key(&canonical.to_string_lossy()) { continue; }
        match crate::session::reading::of_session(layout, &id) {
            Ok(reading) => {
                found.unread_lines += reading.unreadable;
                if let Some(why) = crate::session::reading::faults_notice(&id, &reading) { found.unread_logs.push(why); }
                found.events.extend(reading.events.into_iter().filter(|event| event.event_type == crate::reporting::report::EVENT_TYPE));
            }
            Err(why) => found.unread_logs.push(format!("{id} ({why})")),
        }
    }
    found
}

pub fn entries_from_events(project: &str, events: &[crate::events::Event]) -> Vec<Derived> {
    let mut ordered: Vec<&crate::events::Event> = events
        .iter()
        .filter(|event| event.event_type == crate::reporting::report::EVENT_TYPE)
        .filter(|event| event.payload.get("project").and_then(Value::as_str) == Some(project))
        .collect();
    ordered.sort_by(|a, b| (&a.ts, &a.session, a.seq).cmp(&(&b.ts, &b.session, b.seq)));
    ordered
        .iter()
        .filter_map(|event| {
            entry_of(event).map(|entry| Derived {
                entry,
                stamped: event
                    .payload
                    .get("reported_seq")
                    .and_then(Value::as_u64)
                    .is_some()
                    && event
                        .payload
                        .get("reported_ts")
                        .and_then(Value::as_str)
                        .is_some(),
            })
        })
        .collect()
}

fn report_key(entry: &HistoryEntry) -> (String, String, u64, String) {
    (
        entry.metric.clone(),
        entry.session.clone(),
        entry.seq,
        entry.ts.clone(),
    )
}

fn unstamped_key(entry: &HistoryEntry) -> (String, String, String, String) {
    (
        entry.metric.clone(),
        entry.session.clone(),
        entry.reporter.clone(),
        entry.value.to_string(),
    )
}

pub fn merge(kept: &[HistoryEntry], derived: &[Derived]) -> Vec<HistoryEntry> {
    let mut seen: std::collections::BTreeSet<(String, String, u64, String)> =
        kept.iter().map(report_key).collect();
    let mut spare: std::collections::BTreeMap<(String, String, String, String), usize> =
        std::collections::BTreeMap::new();
    for entry in kept {
        *spare.entry(unstamped_key(entry)).or_insert(0) += 1;
    }
    let mut merged = kept.to_vec();
    let mut waiting = Vec::new();
    for item in derived.iter().filter(|item| item.stamped) {
        if seen.insert(report_key(&item.entry)) {
            merged.push(item.entry.clone());
        } else if let Some(left) = spare.get_mut(&unstamped_key(&item.entry))
            && *left > 0
        {
            *left -= 1;
        }
    }
    for item in derived.iter().filter(|item| !item.stamped) {
        waiting.push(item.entry.clone());
    }
    for entry in waiting {
        match spare.get_mut(&unstamped_key(&entry)) {
            Some(left) if *left > 0 => *left -= 1,
            _ => merged.push(entry),
        }
    }
    merged.sort_by(|a, b| (&a.ts, &a.session, a.seq).cmp(&(&b.ts, &b.session, b.seq)));
    merged
}

pub struct Settled {
    pub raw: Vec<u8>,
    pub lost: Vec<u8>,
    pub merged: Vec<HistoryEntry>,
    pub lines: String,
}

fn chunks(raw: &[u8]) -> Vec<&[u8]> {
    raw.split(|byte| *byte == b'\n')
        .filter(|chunk| match std::str::from_utf8(chunk) {
            Ok(text) => !text.trim().is_empty(),
            Err(_) => true,
        })
        .collect()
}

pub fn entries_of(raw: &[u8]) -> Vec<HistoryEntry> {
    chunks(raw)
        .iter()
        .filter_map(|chunk| std::str::from_utf8(chunk).ok())
        .filter_map(HistoryEntry::parse_line)
        .collect()
}

pub fn unread_of(raw: &[u8]) -> usize {
    chunks(raw)
        .iter()
        .filter(|chunk| {
            std::str::from_utf8(chunk)
                .ok()
                .and_then(HistoryEntry::parse_line)
                .is_none()
        })
        .count()
}

fn settled(index: &std::path::Path, derived: &[Derived], directory: &crate::tools::report::ReportDirectory) -> std::io::Result<Settled> {
    let raw = match directory.open_held_entry(c"metrics.jsonl", libc::O_RDONLY, 0)
        .and_then(|mut file| crate::storage::atomic::read_record_bytes(&mut file, index)) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => {
            return Err(std::io::Error::other(format!(
                "{path} cannot be read: {err}, so it is left as it is rather than \
                 replaced by what the session logs alone can account for. Manual: MCP.",
                path = index.display()
            )));
        }
    };

    let mut kept = Vec::new();
    let mut lost = Vec::new();
    for chunk in chunks(&raw) {
        match std::str::from_utf8(chunk)
            .ok()
            .and_then(HistoryEntry::parse_line)
        {
            Some(entry) => kept.push(entry),
            None => {
                lost.extend_from_slice(chunk);
                lost.push(b'\n');
            }
        }
    }

    let merged = merge(&kept, derived);
    let mut lines = String::new();
    for entry in &merged {
        lines.push_str(&entry.to_line());
        lines.push('\n');
    }
    Ok(Settled {
        raw,
        lost,
        merged,
        lines,
    })
}

pub struct Rebuilt {
    pub entries: Vec<HistoryEntry>,
    pub moved_aside: usize,
    pub withheld: usize,
}

#[derive(Debug)]
struct DirectoryRefusal(String);

impl std::fmt::Display for DirectoryRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for DirectoryRefusal {}

pub(crate) fn directory_was_refused(error: &std::io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<DirectoryRefusal>())
}

pub const WITHHELD: &str = "a line of this file held a credential that its unreadable \
bytes broke apart, so redacting it and keeping it are not both possible and it is not \
copied here";

fn redacted_bytes(redactor: &crate::sandbox::redaction::Redactor, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.extend_from_slice(redactor.redact(text).0.as_bytes());
                return out;
            }
            Err(why) => {
                let (readable, tail) = rest.split_at(why.valid_up_to());
                let text = std::str::from_utf8(readable)
                    .expect("bytes up to the first fault are text by construction");
                out.extend_from_slice(redactor.redact(text).0.as_bytes());
                let past = why.error_len().unwrap_or(tail.len()).max(1).min(tail.len());
                out.extend_from_slice(&tail[..past]);
                rest = &tail[past..];
            }
        }
    }
}

fn with_the_unreadable_bytes_dropped(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                return out;
            }
            Err(why) => {
                let (readable, tail) = rest.split_at(why.valid_up_to());
                out.push_str(
                    std::str::from_utf8(readable)
                        .expect("bytes up to the first fault are text by construction"),
                );
                let past = why.error_len().unwrap_or(tail.len()).max(1).min(tail.len());
                rest = &tail[past..];
            }
        }
    }
}

fn salvaged(redactor: &crate::sandbox::redaction::Redactor, raw: &[u8]) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(raw.len());
    let mut withheld = 0;
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let kept = redacted_bytes(redactor, line);
        if redactor
            .redact(&with_the_unreadable_bytes_dropped(&kept))
            .1
            .is_empty()
        {
            out.extend_from_slice(&kept);
            continue;
        }
        withheld += 1;
        out.extend_from_slice(WITHHELD.as_bytes());
        if line.last() == Some(&b'\n') {
            out.push(b'\n');
        }
    }
    (out, withheld)
}

#[cfg(test)]
fn rebuild_with_policy(
    index: &std::path::Path,
    project: &str,
    events: &[crate::events::Event],
    redactor: &crate::sandbox::redaction::Redactor,
    policy: crate::storage::perms::Policy,
) -> std::io::Result<Rebuilt> {
    rebuild_after_checked_read(index, project, events, redactor, policy, &|| {})
}

#[cfg(test)]
fn rebuild_after_checked_read(
    index: &std::path::Path,
    project: &str,
    events: &[crate::events::Event],
    redactor: &crate::sandbox::redaction::Redactor,
    policy: crate::storage::perms::Policy,
    checked: &dyn Fn(),
) -> std::io::Result<Rebuilt> {
    let root = index.parent().and_then(std::path::Path::parent).ok_or_else(|| std::io::Error::other("The report history has no project directory."))?;
    let directory = crate::tools::report::ReportDirectory::hold(root).map_err(std::io::Error::other)?;
    rebuild_in_directory(index, project, events, redactor, policy, &directory, checked)
}

pub(crate) fn rebuild_held_from_events(
    directory: &crate::tools::report::ReportDirectory,
    root: &std::path::Path,
    project: &str,
    events: &[crate::events::Event],
) -> std::io::Result<Rebuilt> {
    directory.verify_location().map_err(|why| std::io::Error::other(DirectoryRefusal(why)))?;
    let (redactor, policy) = crate::session::copies::project_text_policy(root).map_err(std::io::Error::other)?;
    let index = crate::reporting::history_file(root);
    #[cfg(test)]
    { rebuild_in_directory(&index, project, events, &redactor, policy, directory, &|| {}) }
    #[cfg(not(test))]
    { rebuild_in_directory(&index, project, events, &redactor, policy, directory) }
}

fn rebuild_in_directory(
    index: &std::path::Path,
    project: &str,
    events: &[crate::events::Event],
    redactor: &crate::sandbox::redaction::Redactor,
    policy: crate::storage::perms::Policy,
    directory: &crate::tools::report::ReportDirectory,
    #[cfg(test)] checked: &dyn Fn(),
) -> std::io::Result<Rebuilt> {
    let derived = entries_from_events(project, events);
    let settled = settled(index, &derived, directory)?;
    if settled.lines.as_bytes() == settled.raw {
        return Ok(Rebuilt {
            entries: settled.merged,
            moved_aside: 0,
            withheld: 0,
        });
    }

    #[cfg(test)]
    checked();
    let _held = directory.lock().map_err(std::io::Error::other)?;
    let settled = self::settled(index, &derived, directory)?;
    if settled.lines.as_bytes() == settled.raw {
        return Ok(Rebuilt {
            entries: settled.merged,
            moved_aside: 0,
            withheld: 0,
        });
    }

    directory.verify_location().map_err(|why| std::io::Error::other(DirectoryRefusal(why)))?;
    let replacement = crate::session::copies::json_lines(redactor, &settled.lines);
    crate::storage::atomic::record_file_size(index, replacement.len() as u64, "replaced")?;
    let mut withheld = 0;
    if !settled.lost.is_empty() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let aside = index.with_extension("jsonl.unread");
        let mut file = directory.open_held_entry(c"metrics.jsonl.unread", libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT, policy.mode_for(crate::storage::perms::Class::Data))
            .map_err(|err| {
                std::io::Error::other(format!(
                    "{aside} could not be opened to keep the lines that do not read: \
                     {err}. {index} is left as it is, because the lines it would lose \
                     have nowhere to go.",
                    aside = aside.display(),
                    index = index.display()
                ))
            })?;
        if std::os::unix::fs::MetadataExt::nlink(&file.metadata()?) > 1 {
            return Err(std::io::Error::other(format!(
                "{aside} has another name elsewhere (a hard link), so the lines that do not read are not set aside through it. {index} is left as it is. Replace {aside} with a file of its own before repairing again.",
                aside = aside.display(),
                index = index.display()
            )));
        }
        file.set_permissions(std::fs::Permissions::from_mode(file.metadata()?.permissions().mode() & policy.mode_for(crate::storage::perms::Class::Data)))?;
        let (kept, set_apart) = salvaged(redactor, &settled.lost);
        withheld = set_apart;
        crate::storage::atomic::record_file_size(&aside, file.metadata()?.len().saturating_add(kept.len() as u64), "appended")?;
        file.write_all(&kept).map_err(|err| {
            std::io::Error::other(format!(
                "{aside} could not be written: {err}. {index} is left as it is.",
                aside = aside.display(),
                index = index.display()
            ))
        })?;
    }
    crate::storage::atomic::write_replace(
        &directory.held_path().join(HISTORY_FILE),
        replacement.as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    )?;
    Ok(Rebuilt {
        moved_aside: settled.lost.iter().filter(|b| **b == b'\n').count(),
        entries: settled.merged,
        withheld,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> String {
        crate::events::clock::iso8601(1_000_000_000 + secs)
    }

    fn entry(metric: &str, value: i64, seq: u64) -> HistoryEntry {
        HistoryEntry {
            metric: metric.into(),
            value: json!(value),
            reporter: "manager".into(),
            project: "acme-brands-q3".into(),
            session: "s_abc123".into(),
            seq,
            ts: at(seq as i64 * 60),
            task_id: None,
        }
    }

    fn reported_event(stamped: bool) -> crate::events::Event {
        let mut payload = serde_json::Map::new();
        payload.insert("metric".into(), json!("ledger_lines"));
        payload.insert("value".into(), json!(7));
        payload.insert("reporter".into(), json!("manager"));
        payload.insert("project".into(), json!("acme-brands-q3"));
        if stamped {
            payload.insert("reported_ts".into(), json!(at(60)));
            payload.insert("reported_seq".into(), json!(4u64));
        }
        crate::events::Event::new(
            11,
            at(540),
            "s_abc123",
            crate::reporting::report::EVENT_TYPE,
            payload,
        )
    }

    #[test]
    fn an_entry_takes_the_stamp_the_report_wrote_not_the_one_the_event_got() {
        let event = reported_event(true);
        assert_ne!(
            event.ts, at(60),
            "the event and the report share a stamp in this fixture, so it cannot \
             tell which one the entry took"
        );
        assert_ne!(event.seq, 4, "same for the sequence");

        let entry = entry_of(&event).expect("the event should read as an entry");
        assert_eq!(
            entry.ts, at(60),
            "the entry took the moment the event was recorded, so it can never match \
             the cache line the same report wrote"
        );
        assert_eq!(entry.seq, 4, "the entry took the event's own sequence");

        let older = entry_of(&reported_event(false)).expect("an entry");
        assert_eq!(older.ts, at(540));
        assert_eq!(older.seq, 11);
    }

    #[test]
    fn a_report_the_cache_already_holds_is_not_added_a_second_time() {
        let line = entry_of(&reported_event(true)).expect("an entry");
        let derived = vec![Derived {
            entry: line.clone(),
            stamped: true,
        }];
        assert_eq!(merge(std::slice::from_ref(&line), &derived).len(), 1);
        assert_eq!(merge(&[], &derived).len(), 1);
    }

    #[test]
    fn an_event_with_no_stamp_is_matched_to_the_line_by_what_it_reports() {
        let mut line = entry_of(&reported_event(true)).expect("an entry");
        line.ts = at(60);
        line.seq = 4;
        let unstamped = entry_of(&reported_event(false)).expect("an entry");
        assert_ne!(
            report_key(&line),
            report_key(&unstamped),
            "the two stamps agree in this fixture, so nothing weaker is being measured"
        );

        let derived = vec![Derived {
            entry: unstamped.clone(),
            stamped: false,
        }];
        assert_eq!(
            merge(&[line.clone()], &derived).len(),
            1,
            "an event carrying no stamp of its own was counted as a second report"
        );

        let stamped = vec![Derived {
            entry: unstamped,
            stamped: true,
        }];
        assert_eq!(
            merge(&[line], &stamped).len(),
            2,
            "an event that carries its own stamp and does not match is a different \
             report, and dropping it loses one"
        );
    }

    #[test]
    fn one_line_accounts_for_one_unstamped_event_and_no_more() {
        let mut line = entry_of(&reported_event(true)).expect("an entry");
        line.ts = at(60);
        line.seq = 4;

        let mut second = entry_of(&reported_event(false)).expect("an entry");
        second.seq = 12;
        second.ts = at(600);
        let derived = vec![
            Derived {
                entry: entry_of(&reported_event(false)).expect("an entry"),
                stamped: false,
            },
            Derived {
                entry: second,
                stamped: false,
            },
        ];

        assert_eq!(
            merge(&[line], &derived).len(),
            2,
            "one cache line accounted for two separate reports of the same value, so \
             a repeat is destroyed by the rebuild that was meant to recover it"
        );
        assert_eq!(
            merge(&[], &derived).len(),
            2,
            "the two events are not two reports in the first place, so nothing above \
             is measured"
        );
    }

    #[test]
    fn an_unstamped_event_reporting_a_different_value_is_a_different_report() {
        let mut line = entry_of(&reported_event(true)).expect("an entry");
        line.ts = at(60);
        line.seq = 4;

        let mut other = entry_of(&reported_event(false)).expect("an entry");
        other.value = json!(9);
        let derived = vec![Derived {
            entry: other,
            stamped: false,
        }];
        assert_eq!(
            merge(&[line], &derived).len(),
            2,
            "an event reporting a different value was matched to the line anyway, so \
             the weak match reads only the metric and the session"
        );
    }

    #[test]
    fn two_reports_a_second_apart_are_told_apart_by_when_they_were_made() {
        let first = entry("signups", 3, 4);
        let mut second = first.clone();
        second.ts = at(241);
        assert_eq!(
            first.seq, second.seq,
            "the two differ by sequence as well, so the timestamp is not what is \
             being measured"
        );
        assert_ne!(
            report_key(&first),
            report_key(&second),
            "two reports made at different moments share a key, so one of them is \
             dropped as a duplicate of the other"
        );
    }

    #[test]
    fn two_lines_account_for_two_unstamped_events_and_a_third_is_kept() {
        let mut line = entry_of(&reported_event(true)).expect("an entry");
        line.ts = at(60);
        line.seq = 4;
        let mut twin = line.clone();
        twin.seq = 5;
        twin.ts = at(120);
        assert_ne!(
            report_key(&line),
            report_key(&twin),
            "the two cache lines are one line, so nothing about counting is measured"
        );

        let three: Vec<Derived> = (0..3)
            .map(|n| {
                let mut entry = entry_of(&reported_event(false)).expect("an entry");
                entry.seq = 20 + n;
                Derived {
                    entry,
                    stamped: false,
                }
            })
            .collect();

        assert_eq!(
            merge(&[line.clone(), twin.clone()], &three).len(),
            3,
            "two cache lines accounted for three reports, so a repeat is destroyed"
        );
        assert_eq!(
            merge(&[line, twin], &three[..2]).len(),
            2,
            "two lines did not account for the two events they stand for"
        );
    }

    #[test]
    fn a_line_a_stamped_event_matches_does_not_also_account_for_another() {
        let mut line = entry_of(&reported_event(true)).expect("an entry");
        line.ts = at(60);
        line.seq = 4;

        let derived = vec![
            Derived {
                entry: entry_of(&reported_event(false)).expect("an entry"),
                stamped: false,
            },
            Derived {
                entry: line.clone(),
                stamped: true,
            },
        ];
        assert_eq!(
            merge(&[line], &derived).len(),
            2,
            "the one cache line was spent twice: once matching the event that wrote \
             it and again standing in for a different report"
        );
    }

    #[test]
    fn a_rebuilt_file_reads_oldest_first_because_the_last_line_is_the_current_value() {
        let derived: Vec<Derived> = [3i64, 1, 2]
            .iter()
            .enumerate()
            .map(|(n, minute)| {
                let mut entry = entry("signups", *minute, 40 + n as u64);
                entry.ts = at(*minute * 60);
                Derived {
                    entry,
                    stamped: true,
                }
            })
            .collect();

        let merged = merge(&[], &derived);
        let order: Vec<String> = merged.iter().map(|e| e.ts.clone()).collect();
        assert_eq!(
            order,
            vec![at(60), at(120), at(180)],
            "the merge does not put the oldest report first, and every reader of \
             this file takes the LAST line as the current value"
        );
        assert_eq!(
            latest_per_metric(&merged)
                .first()
                .map(|(_, value, _)| value.clone()),
            Some(json!(3)),
            "the current value is not the one reported last"
        );
    }

    #[test]
    fn an_unstamped_event_is_not_dropped_for_sharing_a_stamp_with_a_different_line() {
        let mut line = entry_of(&reported_event(true)).expect("an entry");
        line.ts = at(540);
        line.seq = 11;

        let mut other = entry_of(&reported_event(false)).expect("an entry");
        other.value = json!(99);
        assert_eq!(
            report_key(&line),
            report_key(&other),
            "the two do not collide on the strong key, so nothing about a collision \
             is measured"
        );

        let merged = merge(
            &[line],
            &[Derived {
                entry: other,
                stamped: false,
            }],
        );
        assert_eq!(
            merged.len(),
            2,
            "an event with no stamp of its own was dropped for matching a line on \
             the very fields it has no meaningful value for"
        );
        assert!(
            merged.iter().any(|e| e.value == json!(99)),
            "the report that was dropped is the one the file did not hold"
        );
    }

    #[test]
    fn a_stamp_that_does_not_read_as_a_stamp_is_no_stamp_at_all() {
        let mut payload = serde_json::Map::new();
        payload.insert("metric".into(), json!("ledger_lines"));
        payload.insert("value".into(), json!(7));
        payload.insert("reporter".into(), json!("manager"));
        payload.insert("project".into(), json!("acme-brands-q3"));
        payload.insert("reported_ts".into(), json!(at(60)));
        payload.insert("reported_seq".into(), json!("four"));
        let event = crate::events::Event::new(
            11,
            at(540),
            "s_abc123",
            crate::reporting::report::EVENT_TYPE,
            payload,
        );

        let derived = entries_from_events("acme-brands-q3", std::slice::from_ref(&event));
        assert_eq!(
            derived.len(),
            1,
            "the event did not read as an entry at all"
        );
        assert_eq!(
            derived[0].entry.seq, 11,
            "the entry took a sequence the payload does not actually hold"
        );
        assert!(
            !derived[0].stamped,
            "the event is treated as carrying its own stamp while the entry built \
             from it fell back to the event's, so a match that cannot happen is \
             trusted and the weaker one never runs"
        );
    }

    #[test]
    fn a_line_that_does_not_read_makes_the_whole_file_unusable_rather_than_short() {
        let sound = format!("{}{}", entry("a", 1, 1).to_line(), "\n");
        let two = format!("{}{}{}\n", sound, entry("b", 2, 2).to_line(), "\n");
        assert_eq!(try_parse(&two).map(|read| read.len()), Some(2));
        assert_eq!(try_parse("").map(|read| read.len()), Some(0));

        let torn = format!("{sound}{{\"metric\": \"b\"\n");
        assert_eq!(
            parse(&torn).len(),
            1,
            "the lenient read answers with what it could read, which is what makes the \
             strict read below the thing being measured"
        );
        assert_eq!(
            try_parse(&torn),
            None,
            "a metric whose line cannot be read vanishes from the history with nothing \
             said, so the file is stale rather than shorter than it looks"
        );
    }

    #[test]
    fn an_entry_round_trips_through_its_line() {
        let mut original = entry("campaigns_active", 5, 42);
        original.task_id = Some("t_4a2b3c9d".into());
        assert_eq!(
            HistoryEntry::parse_line(&original.to_line()),
            Some(original)
        );
    }

    #[test]
    fn the_line_shape_is_the_declared_one() {
        let json = entry("campaigns_active", 5, 42).to_json();
        for field in [
            "metric", "value", "reporter", "project", "session", "seq", "ts", "task_id",
        ] {
            assert!(json.get(field).is_some(), "{field}");
        }
        assert_eq!(json["seq"], json!(42));
    }

    #[test]
    fn an_absent_task_id_is_written_as_null_not_dropped() {
        assert_eq!(
            entry("campaigns_active", 5, 1).to_json()["task_id"],
            json!(null)
        );
    }

    #[test]
    fn a_malformed_line_is_skipped_and_the_rest_still_read() {
        let contents = format!(
            "{}\nnot json at all\n{{\"metric\": \"half\"}}\n{}\n",
            entry("campaigns_active", 5, 1).to_line(),
            entry("campaigns_active", 6, 2).to_line()
        );
        let parsed = parse(&contents);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].value, json!(6));
    }

    #[test]
    fn an_empty_file_reads_as_no_history() {
        assert!(parse("").is_empty());
        assert!(parse("\n\n").is_empty());
    }

    #[test]
    fn history_returns_the_newest_first() {
        let entries: Vec<HistoryEntry> = (1..=5)
            .map(|i| entry("campaigns_active", i as i64, i))
            .collect();
        let recent = history(&entries, "campaigns_active", 2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].value, json!(5));
        assert_eq!(recent[1].value, json!(4));
    }

    #[test]
    fn history_filters_to_the_named_metric() {
        let entries = vec![
            entry("campaigns_active", 5, 1),
            entry("content_drafts_ready", 2, 2),
            entry("campaigns_active", 6, 3),
        ];
        let recent = history(&entries, "campaigns_active", DEFAULT_LIMIT);
        assert_eq!(recent.len(), 2);
        assert!(recent.iter().all(|e| e.metric == "campaigns_active"));
    }

    #[test]
    fn a_metric_with_no_history_returns_nothing_rather_than_erroring() {
        assert!(history(&[], "campaigns_active", DEFAULT_LIMIT).is_empty());
        assert_eq!(DEFAULT_LIMIT, 50);
    }

    #[test]
    fn the_latest_per_metric_is_the_last_line_for_each() {
        let entries = vec![
            entry("campaigns_active", 5, 1),
            entry("content_drafts_ready", 2, 2),
            entry("campaigns_active", 6, 3),
        ];
        let latest = latest_per_metric(&entries);
        assert_eq!(latest.len(), 2);
        let campaigns = latest
            .iter()
            .find(|(name, _, _)| name == "campaigns_active")
            .unwrap();
        assert_eq!(campaigns.1, json!(6));
    }

    #[test]
    fn there_is_no_query_engine_and_nothing_to_rebuild_from_but_the_log() {
        assert_eq!(HISTORY_FILE, "metrics.jsonl");
        assert!(NO_QUERY_ENGINE.contains("No database engine"));
        assert!(IS_REBUILDABLE.contains("metric_reported"));
    }
}

#[cfg(test)]
mod replacement_record_budget {
    #[test]
    fn a_repair_checks_the_size_of_the_redacted_bytes_it_would_write() {
        let root = crate::storage::scratch::root().join(format!("redacted-record-budget-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let mut entry = super::HistoryEntry { metric: "metric".into(), value: serde_json::json!("test-key "), reporter: "worker".into(), project: "project".into(), session: "s_test".into(), seq: 1, ts: crate::events::clock::now_iso8601(), task_id: None };
        let redactor = crate::sandbox::redaction::Redactor::new().with_known("credential", "test-key");
        assert!(crate::session::copies::json_lines(&redactor, &entry.to_line()).len() > entry.to_line().len() + 1, "the fixture did not select expanding redaction");
        let most = 64 * 1024 * 1024;
        let _budget = crate::storage::atomic::record_file_test_budget(most as u64);
        let padding = most - entry.to_line().len() - 1;
        entry.value = serde_json::json!(format!("test-key {}", "x".repeat(padding)));
        let body = entry.to_line();
        assert_eq!(body.len(), most - 1);
        let path = crate::reporting::history_file(&root);
        std::fs::write(&path, &body).unwrap();
        let repaired = super::rebuild_with_policy(&path, "project", &[], &redactor, Default::default());
        let length = std::fs::metadata(&path).unwrap().len();
        std::fs::remove_dir_all(root).unwrap();
        assert!(repaired.as_ref().is_err_and(|why| why.to_string().contains("byte limit")), "redaction grew the replacement beyond its byte budget");
        assert_eq!(length, body.len() as u64, "the original history was replaced before the size refusal");
    }
}

#[cfg(test)]
mod set_aside_link_tests {
    #[test]
    fn a_repair_does_not_set_lines_aside_through_a_hard_link_to_an_outside_file() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("set-aside-hard-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        std::fs::create_dir_all(project.join(".resolute")).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, b"kept outside\n").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o644)).unwrap();
        let path = crate::reporting::history_file(&project);
        std::fs::write(&path, b"this line does not read\n").unwrap();
        std::fs::hard_link(&outside, path.with_extension("jsonl.unread")).unwrap();
        let repaired = super::rebuild_with_policy(&path, "project", &[], &crate::sandbox::redaction::Redactor::new(), Default::default()).map(|rebuilt| rebuilt.moved_aside);
        let held = (std::fs::read(&outside).unwrap(), std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(held, (b"kept outside\n".to_vec(), 0o644), "a repair set unreadable history lines aside into a file outside the project through a hard link: {repaired:?}");
        assert!(repaired.is_err(), "a repair that kept nothing aside said it succeeded");
    }
}

#[cfg(test)]
mod project_history_open_boundary_tests {

    fn record(root: &std::path::Path, fifo: bool) -> std::thread::JoinHandle<()> {
        use std::os::unix::ffi::OsStrExt;
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let path = crate::reporting::history_file(root);
        if !fifo {
            let outside = root.join("outside");
            std::fs::write(&outside, "").unwrap();
            std::os::unix::fs::symlink(outside, path).unwrap();
            return std::thread::spawn(|| {});
        }
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a nul-terminated name in this test's private scratch directory.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        std::thread::spawn(move || {
            use std::os::unix::fs::OpenOptionsExt;
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path).unwrap();
        })
    }

    #[test]
    fn a_link_is_refused_before_reading_project_history() { check(false); }

    #[test]
    fn a_pipe_is_refused_before_reading_project_history() { check(true); }

    fn check(fifo: bool) {
        {
            let root = crate::storage::scratch::root().join(crate::session::live::new_id());
            let writer = record(&root, fifo);
            let refused = crate::tools::report::ReportDirectory::hold(&root).map_err(std::io::Error::other)
                .and_then(|directory| super::settled(&crate::reporting::history_file(&root), &[], &directory)).is_err();
            writer.join().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(refused, "project history accepted a link or pipe: fifo={fifo}");
        }
    }
}

#[cfg(test)]
mod repair_directory_swap {
    #[test]
    fn a_swap_after_the_history_read_creates_no_outside_lock_or_chmod() {
        use std::os::unix::fs::PermissionsExt;
        let root=crate::storage::scratch::root().join(crate::session::live::new_id());
        let directory=root.join(".resolute");
        let outside=root.join("outside");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::set_permissions(&outside,std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(directory.join("metrics.jsonl"),b"original damaged line\n").unwrap();
        std::fs::write(outside.join("metrics.jsonl"),b"outside damaged line\n").unwrap();
        let result=super::rebuild_after_checked_read(&directory.join("metrics.jsonl"),"project",&[],&crate::sandbox::redaction::Redactor::new(),Default::default(),&|| {
            std::fs::rename(&directory,root.join("held")).unwrap();
            std::os::unix::fs::symlink(&outside,&directory).unwrap();
        });
        let untouched=std::fs::read_dir(&outside).unwrap().count()==1;
        let mode=std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        let bytes=std::fs::read(outside.join("metrics.jsonl")).unwrap();
        let aside=std::fs::read(root.join("held/metrics.jsonl.unread"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(untouched,"repair created an outside lock");
        assert_eq!(mode,0o755,"repair chmodded an outside folder");
        assert_eq!(bytes,b"outside damaged line\n");
        assert!(result.as_ref().is_err_and(|why| why.to_string().contains(".resolute") && why.to_string().to_lowercase().contains("link")), "a changed project directory was not refused by name: {:?}", result.as_ref().err());
        assert!(aside.is_err(), "a refused repair still created its aside");
    }
}

#[cfg(test)]
mod stable_repair_directory {
    #[test]
    fn a_stable_directory_keeps_invalid_lines_and_rebuilds_history() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let directory = root.join(".resolute");
        std::fs::create_dir_all(&directory).unwrap();
        let index = directory.join("metrics.jsonl");
        std::fs::write(&index, b"original damaged line\n").unwrap();
        let result = super::rebuild_with_policy(&index, "project", &[], &crate::sandbox::redaction::Redactor::new(), Default::default()).unwrap();
        assert_eq!(result.moved_aside, 1);
        assert_eq!(std::fs::read(&index).unwrap(), b"");
        assert_eq!(std::fs::read(directory.join("metrics.jsonl.unread")).unwrap(), b"original damaged line\n");
        std::fs::remove_dir_all(root).unwrap();
    }
}
