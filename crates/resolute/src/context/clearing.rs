use super::cabinet::{Cabinet, Forgotten, USER_TERM};
use super::cabinet_notice::user_size;
use crate::storage::Layout;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub documents: usize,
    pub holds_bytes: u64,
    pub frees_bytes: u64,
    pub problems: Vec<String>,
}

impl Preview {
    pub fn question(&self, sessions: usize) -> String {
        let mut out = format!(
            "Clear {} document{} from {} session{}, freeing {}?",
            self.documents,
            plural(self.documents),
            sessions,
            plural(sessions),
            user_size(self.frees_bytes),
        );
        if self.frees_bytes < self.holds_bytes {
            let held = user_size(self.holds_bytes);
            out.push_str(&if held == user_size(self.frees_bytes) {
                "\n  Some of it is also held by another session, so that part \
                 stays until the last one lets go."
                    .to_string()
            } else {
                format!(
                    "\n  They hold {held}, but another session is still holding \
                     some of it, so that part stays until the last one lets go."
                )
            });
        }
        for problem in &self.problems {
            out.push_str(&format!("\n  {problem}"));
        }
        out
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    pub sessions: Vec<String>,
    pub removed: usize,
    pub bytes_freed: u64,
    pub kept: usize,
    pub problems: Vec<String>,
}

impl Cleared {
    pub fn message(&self) -> String {
        if self.removed == 0 && self.kept == 0 && self.problems.is_empty() {
            return format!("Nothing was removed from your {USER_TERM}.");
        }
        let mut out = format!(
            "Cleared {} document{} from {} session{}, freeing {}.",
            self.removed,
            plural(self.removed),
            self.sessions.len(),
            plural(self.sessions.len()),
            user_size(self.bytes_freed),
        );
        if self.kept > 0 {
            out.push_str(&format!(
                "\n{} document{} kept: another session is still reading {}, and \
                 clearing it would leave that session unable to read its own \
                 history. It will go when the last one lets go.",
                self.kept,
                plural(self.kept),
                if self.kept == 1 { "it" } else { "them" },
            ));
        }
        for problem in &self.problems {
            out.push_str(&format!("\n{problem}"));
        }
        out
    }
}

fn documents_of(
    layout: &Layout,
    cabinets: &[Cabinet],
    session: &str,
) -> Result<Vec<(usize, String, u64)>, String> {
    let cache = layout.session_cache(session);
    let unread = |path: &std::path::Path, err: std::io::Error| {
        format!(
            "What {session} holds in your {USER_TERM} is not known, because {} could not be \
             read ({err}), so nothing of it was cleared.",
            path.display()
        )
    };
    let entries = match std::fs::read_dir(&cache) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(unread(&cache, err)),
    };
    let undo = undo_copies(layout, session);
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| unread(&cache, err))?;
        let Some(hash) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if undo.contains(&hash) {
            continue;
        }
        for (n, cabinet) in cabinets.iter().enumerate() {
            let filed = cabinet.path(&hash);
            match std::fs::metadata(&filed) {
                Ok(meta) if meta.is_file() => {
                    out.push((n, hash, meta.len()));
                    break;
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(unread(&filed, err)),
            }
        }
    }
    Ok(out)
}

fn undo_copies(layout: &Layout, session: &str) -> std::collections::BTreeSet<String> {
    fn gather(value: &serde_json::Value, into: &mut std::collections::BTreeSet<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, held) in fields {
                    match (key.as_str(), held) {
                        ("before_hash", serde_json::Value::String(hash)) => {
                            into.insert(hash.clone());
                        }
                        _ => gather(held, into),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| gather(item, into)),
            _ => {}
        }
    }
    let mut kept = std::collections::BTreeSet::new();
    let text = crate::storage::atomic::read_regular_text(layout.session_events(session)).unwrap_or_default();
    for line in text.lines() {
        if let Ok(event) = serde_json::from_str::<serde_json::Value>(line) {
            gather(&event, &mut kept);
        }
    }
    kept
}

pub fn preview(layout: &Layout, cabinets: &[Cabinet], sessions: &[String]) -> Preview {
    let mut seen: std::collections::BTreeMap<String, (usize, u64)> =
        std::collections::BTreeMap::new();
    let mut problems = Vec::new();
    for session in sessions {
        match documents_of(layout, cabinets, session) {
            Ok(documents) => {
                for (which, hash, bytes) in documents {
                    seen.insert(hash, (which, bytes));
                }
            }
            Err(why) => problems.push(why),
        }
    }
    let mut out = Preview {
        documents: seen.len(),
        problems,
        ..Preview::default()
    };
    for (hash, (which, bytes)) in &seen {
        out.holds_bytes += bytes;
        if cabinets[*which].clearing_frees(layout, sessions, hash) {
            out.frees_bytes += bytes;
        }
    }
    out
}

pub fn clear(layout: &Layout, cabinets: &[Cabinet], sessions: &[String]) -> Cleared {
    let mut cleared = Cleared {
        sessions: sessions.to_vec(),
        ..Cleared::default()
    };
    let mut candidates: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let at = now_epoch();
    let by = crate::cli::operator_name();
    for session in sessions {
        let documents = match documents_of(layout, cabinets, session) {
            Ok(documents) => documents,
            Err(why) => {
                cleared.problems.push(why);
                continue;
            }
        };
        for (which, hash, _) in documents {
            match cabinets[which].release(layout, session, &hash) {
                Ok(()) => {
                    if let Err(err) = note_cleared(layout, session, &hash, at, &by) {
                        cleared.problems.push(format!(
                            "One document in {session} was cleared, and the record of \
                             who cleared it and when could not be written to {}: {err}. \
                             A later look at that document will not say it was cleared.",
                            cleared_record(layout, session).display()
                        ));
                    }
                    candidates.insert(hash, which);
                }
                Err(err) => cleared.problems.push(format!(
                    "One document in {session} could not be released, so it is \
                     still in your {USER_TERM}. The reason given was: {err}. \
                     Check the permissions on {} and try again.",
                    layout.session_cache(session).display()
                )),
            }
        }
    }

    for (hash, which) in candidates {
        match cabinets[which].forget(&hash) {
            Ok(Forgotten::Removed { bytes }) => {
                cleared.removed += 1;
                cleared.bytes_freed += bytes;
            }
            Ok(Forgotten::StillHeld { .. }) => cleared.kept += 1,
            Ok(Forgotten::NotFiled) => {}
            Err(err) => cleared.problems.push(format!(
                "One document could not be removed from your {USER_TERM}, so the \
                 space it uses has not been freed. The reason given was: {err}. \
                 Check the permissions on {} and try again.",
                cabinets[which].root().display()
            )),
        }
    }
    cleared
}

pub fn cleared_record(layout: &Layout, session: &str) -> std::path::PathBuf {
    layout.session(session).join("cleared.log")
}

fn note_cleared(layout: &Layout, session: &str, hash: &str, at: i64, by: &str) -> std::io::Result<()> {
    let path = cleared_record(layout, session);
    let by: String = by
        .chars()
        .map(|c| if c.is_control() { char::REPLACEMENT_CHARACTER } else { c })
        .collect();
    crate::storage::atomic::append_line(&path, &format!("{at} {by} {hash}"), crate::storage::perms::Policy::configured_for_operator())
}

pub fn cleared_note(layout: &Layout, session: &str, hash: &str) -> Option<String> {
    let record = cleared_record(layout, session);
    let text = match crate::storage::atomic::read_regular_text(&record) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(format!(
                "Whether it was cleared from the {USER_TERM} is not known: the record of \
                 clearings at {} could not be read ({err}).",
                record.display()
            ));
        }
    };
    let line = text.lines().rev().find(|line| line.ends_with(hash))?;
    let (at, rest) = line.split_once(' ')?;
    let at: i64 = at.parse().ok()?;
    let (by, _) = rest.rsplit_once(' ')?;
    Some(format!(
        "It was cleared from the {USER_TERM} on {} by {by}.",
        crate::events::clock::iso8601(at)
            .split('T')
            .next()
            .unwrap_or_default()
    ))
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Rows(Vec<usize>),
    None,
    Unreadable(String),
}

pub fn parse_selection(input: &str, rows: usize) -> Selection {
    let trimmed = input.trim();
    let lowered = trimmed.to_lowercase();
    if trimmed.is_empty() || lowered == "none" || lowered == "no" || lowered == "n" {
        return Selection::None;
    }
    if lowered == "all" {
        return Selection::Rows((0..rows).collect());
    }

    let mut picked = Vec::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let bounds = match part.split_once('-') {
            Some((from, to)) => match (parse_row(from, rows), parse_row(to, rows)) {
                (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
                _ => return Selection::Unreadable(part.to_string()),
            },
            None => parse_row(part, rows).map(|n| (n, n)),
        };
        let Some((from, to)) = bounds else {
            return Selection::Unreadable(part.to_string());
        };
        for row in from..=to {
            if !picked.contains(&row) {
                picked.push(row);
            }
        }
    }
    if picked.is_empty() {
        return Selection::Unreadable(trimmed.to_string());
    }
    picked.sort_unstable();
    Selection::Rows(picked)
}

fn parse_row(raw: &str, rows: usize) -> Option<usize> {
    raw.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| *n >= 1 && *n <= rows)
        .map(|n| n - 1)
}

#[cfg(test)]
mod tests {

    #[test]
    fn clearing_a_document_keeps_an_undo_copy_that_shares_its_content() {
        let layout = layout("undo-copy-kept");
        let cabinet = Cabinet::open(&layout, crate::context::cabinet::Which::General, crate::storage::perms::Policy::default()).unwrap();
        let content = "the file as it was before the edit\n".repeat(200);
        let filed = cabinet.file(&layout, "s_undo", content.as_bytes()).unwrap();
        let events = layout.session_events("s_undo");
        std::fs::create_dir_all(events.parent().unwrap()).unwrap();
        std::fs::write(
            &events,
            format!(
                "{}\n",
                serde_json::json!({"seq": 7, "type": "tool_result", "payload": {"tool": "Edit", "result": {"before_hash": filed.hash, "after_hash": "ab"}}})
            ),
        )
        .unwrap();
        let cleared = clear(&layout, &[cabinet], &["s_undo".to_string()]);
        let undo_copy = layout.session_blob("s_undo", &filed.hash);
        let kept = undo_copy.exists();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(
            kept,
            "clearing the session's documents deleted the copy `undo` restores from: {:?}",
            cleared.problems
        );
    }

    use super::*;
    use crate::context::cabinet::Which;
    use crate::storage::perms::Policy;

    fn layout(tag: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-clearing-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    const SHARED: &[u8] = b"the quarterly report that two sessions both read\n";
    const ALONE: &[u8] = b"a document only one session ever saw\n";

    #[test]
    fn who_cleared_a_document_is_read_back_as_written() {
        let l = layout("cleared-by");
        let hash = "a".repeat(64);
        note_cleared(&l, "s_1", &hash, 1_790_000_000, "the night desk lead").unwrap();
        note_cleared(&l, "s_2", &hash, 1_790_000_000, "two\nlines").unwrap();
        let said = cleared_note(&l, "s_1", &hash);
        let second = cleared_note(&l, "s_2", &hash);
        let _ = std::fs::remove_dir_all(l.root());
        assert!(
            said.as_deref().is_some_and(|note| note.contains("by the night desk lead.")),
            "the name was cut short: {said:?}"
        );
        assert!(second.is_some(), "a name holding a line break broke its own record");
    }

    #[test]
    fn a_selection_is_read_the_way_a_person_writes_one() {
        assert_eq!(
            parse_selection("1,3-5", 6),
            Selection::Rows(vec![0, 2, 3, 4])
        );
        assert_eq!(parse_selection(" 2 ", 6), Selection::Rows(vec![1]));
        assert_eq!(parse_selection("all", 3), Selection::Rows(vec![0, 1, 2]));
        assert_eq!(parse_selection("5-3", 6), Selection::Rows(vec![2, 3, 4]));
        assert_eq!(parse_selection("2,2,2", 6), Selection::Rows(vec![1]));
    }

    #[test]
    fn an_empty_answer_leaves_everything_alone() {
        assert_eq!(parse_selection("", 4), Selection::None);
        assert_eq!(parse_selection("   ", 4), Selection::None);
        assert_eq!(parse_selection("none", 4), Selection::None);
        assert_eq!(parse_selection("n", 4), Selection::None);
    }

    #[test]
    fn a_row_that_is_not_on_the_screen_is_refused_rather_than_clamped() {
        assert_eq!(parse_selection("9", 4), Selection::Unreadable("9".into()));
        assert_eq!(parse_selection("0", 4), Selection::Unreadable("0".into()));
        assert_eq!(
            parse_selection("1-9", 4),
            Selection::Unreadable("1-9".into())
        );
        assert_eq!(
            parse_selection("the big one", 4),
            Selection::Unreadable("the big one".into())
        );
        assert_eq!(parse_selection("1,9", 4), Selection::Unreadable("9".into()));
    }

    #[test]
    fn the_preview_counts_a_shared_document_as_freed_only_when_the_set_covers_it() {
        let l = layout("preview");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", SHARED).unwrap();
        c.file(&l, "s_two", SHARED).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();
        let cabinets = vec![c];

        let one = preview(&l, &cabinets, &["s_one".to_string()]);
        assert_eq!(one.documents, 2);
        assert_eq!(one.holds_bytes, (SHARED.len() + ALONE.len()) as u64);
        assert_eq!(
            one.frees_bytes,
            ALONE.len() as u64,
            "the shared document was promised as recoverable space"
        );

        let both = preview(&l, &cabinets, &["s_one".to_string(), "s_two".to_string()]);
        assert_eq!(both.documents, 2);
        assert_eq!(both.frees_bytes, (SHARED.len() + ALONE.len()) as u64);
    }

    #[test]
    fn the_confirmation_explains_the_gap_only_when_there_is_one() {
        let held = Preview {
            documents: 3,
            holds_bytes: 900,
            frees_bytes: 400,
            problems: Vec::new(),
        };
        let question = held.question(2);
        assert!(
            question.contains("Clear 3 documents from 2 sessions"),
            "{question}"
        );
        assert!(question.contains("still holding some of it"), "{question}");

        let clean = Preview {
            documents: 1,
            holds_bytes: 400,
            frees_bytes: 400,
            problems: Vec::new(),
        };
        let question = clean.question(1);
        assert!(
            question.contains("Clear 1 document from 1 session"),
            "{question}"
        );
        assert!(!question.contains("still holding"), "{question}");

        let rounds_together = Preview {
            documents: 4,
            holds_bytes: 9_161,
            frees_bytes: 9_112,
            problems: Vec::new(),
        };
        let question = rounds_together.question(1);
        assert!(question.contains("Some of it is also held"), "{question}");
        assert_eq!(
            question.matches("9 KB").count(),
            1,
            "the same number is quoted twice as though it were two:\n{question}"
        );
    }

    #[test]
    fn clearing_one_session_leaves_a_document_another_session_is_holding() {
        let l = layout("shared");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let filed = c.file(&l, "s_one", SHARED).unwrap();
        c.file(&l, "s_two", SHARED).unwrap();
        let cabinets = vec![c];

        let cleared = clear(&l, &cabinets, &["s_one".to_string()]);
        assert_eq!(cleared.removed, 0);
        assert_eq!(cleared.kept, 1);
        assert_eq!(cleared.bytes_freed, 0);
        assert!(cleared.problems.is_empty(), "{:?}", cleared.problems);

        assert!(
            l.session_blob("s_two", &filed.hash).exists(),
            "clearing one session gutted another"
        );
        assert!(cabinets[0].path(&filed.hash).exists());
        let message = cleared.message();
        assert!(message.contains("kept"), "{message}");
        assert!(message.contains("still reading"), "{message}");
    }

    #[test]
    fn a_clearing_whose_record_could_not_be_written_says_so_in_its_reply() {
        let l = layout("unrecorded");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();
        c.file(&l, "s_two", SHARED).unwrap();
        let cabinets = vec![c];

        let control = clear(&l, &cabinets, &["s_one".to_string()]);
        assert_eq!(control.removed, 1, "the control failed: {control:?}");
        assert!(control.problems.is_empty(), "the control failed: {:?}", control.problems);
        assert!(cleared_record(&l, "s_one").is_file(), "the control wrote no record");

        std::fs::create_dir_all(cleared_record(&l, "s_two")).unwrap();
        let cleared = clear(&l, &cabinets, &["s_two".to_string()]);
        assert_eq!(cleared.removed, 1, "{cleared:?}");
        let message = cleared.message();
        assert!(
            message.contains(&cleared_record(&l, "s_two").display().to_string()) && message.contains("could not be written"),
            "a clearing whose record was refused replied as if it were kept: {message}"
        );
    }

    #[test]
    fn a_session_cache_or_a_clearing_record_that_cannot_be_read_is_said_rather_than_empty() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("unreadable-cache");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let filed = c.file(&l, "s_one", ALONE).unwrap();
        let cabinets = vec![c];
        let cache = l.session_cache("s_one");
        let named = cache.display().to_string();

        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read_dir(&cache).is_ok();
        let promised = preview(&l, &cabinets, &["s_one".to_string()]);
        let refused = clear(&l, &cabinets, &["s_one".to_string()]);
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
        if readable_anyway {
            crate::enforcement::stood_down(
                "a session cache this account may not list",
                Some("this account opened a mode-000 path, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            promised.question(1).contains(&named),
            "the preview over a cache it could not list said: {}",
            promised.question(1)
        );
        assert!(
            refused.removed == 0 && refused.message().contains(&named),
            "a clearing over a cache it could not list replied: {}",
            refused.message()
        );

        let cleared = clear(&l, &cabinets, &["s_one".to_string()]);
        assert_eq!(cleared.removed, 1, "the control failed: {cleared:?}");
        let said = cleared_note(&l, "s_one", &filed.hash).unwrap_or_default();
        assert!(said.contains("cleared"), "the control failed: {said}");
        let record = cleared_record(&l, "s_one");
        std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unread = cleared_note(&l, "s_one", &filed.hash);
        std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            unread.as_deref().is_some_and(|said| said.contains("not known") && said.contains(&record.display().to_string())),
            "a clearing record that could not be read was answered as no record: {unread:?}"
        );
    }

    #[test]
    fn clearing_every_holder_frees_the_document() {
        let l = layout("both");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let filed = c.file(&l, "s_one", SHARED).unwrap();
        c.file(&l, "s_two", SHARED).unwrap();
        let cabinets = vec![c];

        let cleared = clear(&l, &cabinets, &["s_one".to_string(), "s_two".to_string()]);
        assert_eq!(cleared.removed, 1, "{cleared:?}");
        assert_eq!(cleared.kept, 0, "the set was told its own space was held");
        assert_eq!(cleared.bytes_freed, SHARED.len() as u64);
        assert!(!cabinets[0].path(&filed.hash).exists());
    }

    #[test]
    fn what_the_preview_promised_is_what_clearing_delivers() {
        let l = layout("promise");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", SHARED).unwrap();
        c.file(&l, "s_two", SHARED).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();
        let cabinets = vec![c];

        let sessions = vec!["s_one".to_string()];
        let promised = preview(&l, &cabinets, &sessions);
        let delivered = clear(&l, &cabinets, &sessions);
        assert_eq!(promised.frees_bytes, delivered.bytes_freed);
    }

    #[test]
    fn the_event_log_survives_a_clearing() {
        let l = layout("log");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let mut session = crate::session::live::LiveSession::start(
            &l,
            Policy::default(),
            4096,
            "",
            "test/model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        session.user_msg("read the big file").unwrap();
        let id = session.id().to_string();
        c.file(&l, &id, ALONE).unwrap();
        let cabinets = vec![c];

        let cleared = clear(&l, &cabinets, std::slice::from_ref(&id));
        assert_eq!(cleared.removed, 1);
        let events = crate::events::log::EventLog::open(
            &l,
            &id,
            Policy::default(),
            crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
        )
        .and_then(|log| log.read_all())
        .unwrap();
        assert!(
            !events.is_empty(),
            "clearing the documents took the session's record with them"
        );
    }

    #[test]
    fn a_cleared_document_says_it_was_cleared_rather_than_reading_as_a_bug() {
        let l = layout("honest");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let mut session = crate::session::live::LiveSession::start(
            &l,
            Policy::default(),
            64,
            "",
            "test/model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        session.user_msg("read the big file").unwrap();
        let big = "x".repeat(9000);
        session
            .record(
                "tool_result",
                serde_json::json!({"tool": "Read", "call_id": "c1", "result": {"content": big}, "success": true, "duration_ms": 1})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let id = session.id().to_string();
        let events = session.events();
        let event = events
            .iter()
            .find(|e| e.event_type == "tool_result")
            .expect("the fixture wrote no tool result");
        let seq = event.seq;
        assert!(
            session.content_or_reason(event).unwrap().is_some(),
            "the fixture never spilled, so this proves nothing"
        );

        let cleared = clear(&l, &[c], std::slice::from_ref(&id));
        assert_eq!(cleared.removed, 1, "{cleared:?}");

        let why = session
            .content_or_reason(event)
            .expect_err("a cleared document resolved to content");
        assert!(why.contains("cleared"), "{why}");
        assert!(
            why.contains(&crate::cli::operator_name()),
            "it does not say by whom: {why}"
        );

        let err = crate::tools::retrieve::run(
            &events,
            serde_json::json!({"seq": seq, "mode": "search", "query": "x"})
                .as_object()
                .unwrap(),
            &|event| session.content_or_reason(event),
            crate::tools::retrieve::Bounds::default(),
        )
        .expect_err("a cleared document came back as content");
        assert!(err.contains("no longer stored"), "{err}");
        assert!(err.contains("cleared"), "{err}");
        assert!(
            err.contains("still in the log"),
            "it does not say what is left: {err}"
        );
    }

    #[test]
    fn a_document_that_went_without_a_record_does_not_get_a_cause_invented_for_it() {
        let l = layout("no-record");
        let mut session = crate::session::live::LiveSession::start(
            &l,
            Policy::default(),
            64,
            "",
            "test/model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        session
            .record(
                "tool_result",
                serde_json::json!({"tool": "Read", "call_id": "c1", "result": {"content": "y".repeat(9000)}, "success": true, "duration_ms": 1})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let id = session.id().to_string();
        let events = session.events();
        let event = events
            .iter()
            .find(|e| e.event_type == "tool_result")
            .expect("the fixture wrote no tool result");

        for entry in std::fs::read_dir(l.session_cache(&id)).unwrap().flatten() {
            std::fs::remove_file(entry.path()).unwrap();
        }
        let why = session.content_or_reason(event).unwrap_err();
        assert!(why.contains("no record of it being cleared"), "{why}");
        assert!(!why.contains(" by "), "a culprit was invented: {why}");
    }

    #[test]
    fn a_text_the_store_lost_reaches_the_model_as_a_stated_loss_not_as_silence() {
        let l = layout("lost-text");
        let mut session = crate::session::live::LiveSession::start(
            &l,
            Policy::default(),
            64,
            "",
            "test/model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        session
            .record(
                "user_msg",
                serde_json::json!({"content": format!("QUESTION-MARK {}", "q".repeat(9000))})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        session
            .record(
                "model_turn",
                serde_json::json!({"turn": 1, "finish_reason": "tool_calls", "storage": "inline", "latency_ms": 1, "tool_calls": [{"call_id": "c1", "tool": "Read", "args": {"path": "a.txt"}}]})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        session
            .record(
                "tool_result",
                serde_json::json!({"tool": "Read", "call_id": "c1", "result": {"content": format!("RESULT-MARK {}", "y".repeat(9000))}, "success": true, "duration_ms": 1})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap();
        let id = session.id().to_string();
        let asked = session.events().into_iter().find(|e| e.event_type == "user_msg").unwrap().seq;
        let before = session.history(usize::MAX);
        assert!(
            before.iter().any(|m| m.content.contains("QUESTION-MARK"))
                && before.iter().any(|m| m.content.contains("RESULT-MARK")),
            "the fixture did not reach the history while its store was whole"
        );

        for entry in std::fs::read_dir(l.session_cache(&id)).unwrap().flatten() {
            std::fs::remove_file(entry.path()).unwrap();
        }
        let after = session.history(usize::MAX);
        let question = after
            .iter()
            .find(|m| m.content.contains(&format!("seq {asked}")))
            .unwrap_or_else(|| panic!("the lost question went to the model as silence: {:?}", after.iter().map(|m| &m.content).collect::<Vec<_>>()));
        assert!(question.content.contains("could not be read back"), "{}", question.content);
        assert!(
            after.iter().filter(|m| m.content.contains("could not be read back")).count() >= 2,
            "the lost result went to the model with no word of the loss: {:?}",
            after.iter().map(|m| &m.content).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_document_no_cabinet_holds_is_left_alone() {
        let l = layout("stranger");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let stray = l.session_blob("s_one", &"a".repeat(64));
        std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
        std::fs::write(&stray, b"not filed by anybody").unwrap();
        let cabinets = vec![c];

        let promised = preview(&l, &cabinets, &["s_one".to_string()]);
        assert_eq!(promised.documents, 0);
        let cleared = clear(&l, &cabinets, &["s_one".to_string()]);
        assert_eq!(cleared.removed, 0);
        assert!(
            stray.exists(),
            "a document the review never counted was removed"
        );
    }

    #[test]
    fn clearing_nothing_says_so_rather_than_claiming_a_success() {
        let cleared = Cleared::default();
        assert!(cleared.message().contains("Nothing was removed"));
        assert!(cleared.message().contains(USER_TERM));
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check_outcome, relocated};

    #[test]
    fn undo_copy_census_finishes_on_a_fifo() {
        check_outcome(br#"{"before_hash":"kept"}"#, |path, fifo| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &layout.session_events("example"), || {
                let copies = undo_copies(&layout, "example");
                if fifo { assert!(copies.is_empty()); } else { assert!(copies.contains("kept")); }
                Ok(())
            }).unwrap();
        });
    }

    #[test]
    fn clearing_record_refuses_a_fifo() {
        check_outcome(b"1 operator kept\n", |path, fifo| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &cleared_record(&layout, "example"), || {
                let notice = cleared_note(&layout, "example", "kept").unwrap();
                if fifo { assert!(notice.contains("not a regular file")); } else { assert!(!notice.contains("not known")); }
                Ok(())
            }).unwrap();
        });
    }

}
