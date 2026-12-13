use crate::cli::session::{LogQuery, SessionsQuery, listed, select};
use crate::events::Event;
use crate::session::{Meta, replay_state};
use crate::storage::Layout;

#[derive(Clone)]
pub struct Row {
    pub id: String,
    pub state: crate::session::state::State,
    pub project: String,
    pub model: String,
    pub fell_back_to: Option<String>,
    pub events: usize,
    pub started: String,
    pub agent: Option<String>,
    pub turns: usize,
    pub duration_sec: Option<i64>,
    pub last_activity: String,
    pub not_whole: Option<String>,
    pub first_words: Option<String>,
    pub first_words_from: Option<String>,
    pub first_words_via: Option<String>,
    pub name: Option<String>,
}

pub const FIRST_WORDS: usize = 6;

pub const FIRST_WORDS_CHARS: usize = 48;

pub fn first_words_from(events: &[Event]) -> Option<String> {
    let first = events.iter().find(|event| event.event_type == "user_msg")?;
    first.payload.get("from").and_then(|from| from.as_str()).map(str::to_string)
}

pub fn the_operator_sent_it_via(event: &Event) -> Option<&'static str> {
    the_operator_sent_it_through(event).map(crate::agents::connector::Platform::shown_name)
}

fn the_operator_sent_it_through(event: &Event) -> Option<crate::agents::connector::Platform> {
    if event.payload.contains_key("from") { return None; }
    event.payload.get(crate::session::live::SENT_VIA).and_then(|via| via.as_str()).and_then(crate::agents::connector::Platform::parse)
}

pub fn first_words_via(layout: &Layout, id: &str, events: &[Event]) -> Option<String> {
    first_words_and_via(layout, id, events).1
}

pub fn first_words(layout: &Layout, id: &str, events: &[Event]) -> Option<String> {
    first_words_and_via(layout, id, events).0
}

pub fn first_words_and_via(layout: &Layout, id: &str, events: &[Event]) -> (Option<String>, Option<String>) {
    let Some(first) = events.iter().find(|event| event.event_type == "user_msg") else { return (None, None); };
    let said = match crate::session::describe::content_for_name(layout, id, first) {
        Ok(Some(said)) => said,
        Ok(None) => return (None, None),
        Err(why) => return (Some(why.name()), None),
    };
    let from_elsewhere = first.payload.get("from").and_then(|from| from.as_str()) == Some(crate::session::live::FROM_ELSEWHERE);
    let platform = if from_elsewhere && crate::agents::origin::started_by_a_platform(layout, id, events) {
        crate::agents::connector::platform_a_message_came_from(&said)
    } else { the_operator_sent_it_through(first) };
    let words = platform.and_then(|platform| crate::agents::connector::the_words_before_the_sender_block(&said, platform)).unwrap_or(&said);
    (words_from_content(layout, id, words), platform.map(|platform| platform.shown_name().to_string()))
}

fn words_from_content(layout: &Layout, id: &str, said: &str) -> Option<String> {
    let plain: String = said.chars().map(|ch| if ch.is_control() || crate::cli::ui::sanitize::reorders_or_hides(ch) { ' ' } else { ch }).collect();
    let redactor = crate::session::copies::session_name_redactor(layout, id)?;
    let redacted = redactor.redact(&plain).0;
    let words: Vec<&str> = redacted.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }
    let mut named = words.iter().take(FIRST_WORDS).copied().collect::<Vec<_>>().join(" ");
    let mut cut = words.len() > FIRST_WORDS;
    if named.chars().count() > FIRST_WORDS_CHARS {
        named = named.chars().take(FIRST_WORDS_CHARS).collect::<String>().trim_end().to_string();
        cut = true;
    }
    if cut {
        named.push('\u{2026}');
    }
    Some(named)
}

pub fn scan(layout: &Layout) -> Vec<Row> {
    scan_and_unread(layout).0
}

#[derive(Clone)]
pub enum Scanned {
    Row(Row),
    Unread(String),
    Nothing,
}

pub fn scan_one(layout: &Layout, id: String) -> Scanned {
    match crate::session::reading::of_session(layout, &id) {
        Ok(reading) => row_from(layout, id, &reading),
        Err(err) => Scanned::Unread(format!("{id} ({err})")),
    }
}

pub fn row_from(layout: &Layout, id: String, reading: &crate::session::reading::Reading) -> Scanned {
    if let Err(why) = Meta::check_file_format(layout, &id) { return Scanned::Unread(format!("{id} ({why})")); }
    let not_whole = crate::session::reading::faults_notice(&id, reading);
    let events = &reading.events;
    if events.is_empty() {
        return match not_whole {
            Some(said) => Scanned::Unread(format!("{id} ({said})")),
            None => Scanned::Nothing,
        };
    }
    let meta = Meta::read(layout, &id);
    let start = events.first();
    let chosen = crate::session::chosen::fold(events);
    let (first_words, first_words_via) = first_words_and_via(layout, &id, events);
    Scanned::Row(Row {
        state: replay_state(events)
            .or(meta.as_ref().map(|m| m.state))
            .unwrap_or(crate::session::state::State::Created),
        project: start
            .and_then(|e| e.payload.get("project_path"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        model: chosen.model.clone().unwrap_or_else(|| {
            start.and_then(|e| e.payload.get("model_id")).and_then(|v| v.as_str()).unwrap_or("").to_string()
        }),
        fell_back_to: chosen.fell_back_to.clone(),
        started: start.map(|e| e.ts.clone()).unwrap_or_default(),
        agent: start
            .and_then(|e| e.payload.get("agent"))
            .and_then(|v| v.as_str())
            .map(str::to_string),
        turns: events
            .iter()
            .filter(|e| e.event_type == "model_turn")
            .count(),
        duration_sec: duration_of(events),
        last_activity: events.last().map(|e| e.ts.clone()).unwrap_or_default(),
        events: events.len(),
        not_whole,
        first_words,
        first_words_from: first_words_from(events),
        first_words_via,
        name: None,
        id,
    })
}

#[cfg(test)]
thread_local! {
    static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn scan_and_unread(layout: &Layout) -> (Vec<Row>, Vec<String>) {
    #[cfg(test)]
    SCANS.with(|count| count.set(count.get() + 1));
    if let Some(why) = crate::storage::listing::read_dir(&layout.sessions()).could_not_look() {
        return (Vec::new(), vec![crate::storage::listing::could_not_look_notice("The sessions on this machine", why)]);
    }
    gathered(session_ids(layout).into_iter().map(|id| scan_one(layout, id)))
}

pub fn gathered(scanned: impl Iterator<Item = Scanned>) -> (Vec<Row>, Vec<String>) {
    let mut rows = Vec::new();
    let mut unread = Vec::new();
    for one in scanned {
        match one {
            Scanned::Row(row) => rows.push(row),
            Scanned::Unread(said) => unread.push(said),
            Scanned::Nothing => {}
        }
    }
    rows.sort_by(|a, b| b.started.cmp(&a.started));
    (rows, unread)
}

pub fn not_counted(unread: &[String]) -> Option<String> {
    (!unread.is_empty()).then(|| {
        format!(
            "{} session(s) could not be read and are not counted here: {}.",
            unread.len(),
            unread.join("; ")
        )
    })
}

fn duration_of(events: &[Event]) -> Option<i64> {
    let at = |event: &Event| crate::events::clock::epoch_from_iso8601(&event.ts);
    Some(at(events.last()?)? - at(events.first()?)?)
}

pub fn session_ids(layout: &Layout) -> Vec<String> {
    try_session_ids(layout).unwrap_or_default()
}

pub fn try_session_ids(layout: &Layout) -> std::io::Result<Vec<String>> {
    let listing = match std::fs::read_dir(layout.sessions()) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut found = Vec::new();
    for item in listing {
        let item = item?;
        if item.file_type()?.is_dir() {
            found.push(item.file_name().to_string_lossy().to_string());
        }
    }
    Ok(found)
}

pub fn read_events(layout: &Layout, id: &str) -> Vec<Event> {
    try_read_events(layout, id).unwrap_or_default()
}

pub fn try_read_events(layout: &Layout, id: &str) -> std::io::Result<Vec<Event>> {
    Ok(crate::session::reading::of_session(layout, id)?.events)
}

#[derive(Clone, Copy)]
struct Widths {
    id: usize,
    agent: usize,
    model: usize,
}

fn row_line(cells: [&str; 8], widths: Widths) -> String {
    let Widths { id, agent, model } = widths;
    format!(
        "{:<id$} {:<STATE_WIDTH$} {:<agent$} {:<model$} {:>6} {:>10}  {:<20}  {}\n",
        crate::cli::table::cell(cells[0] ),
        crate::cli::table::cell(cells[1] ),
        crate::cli::table::cell(cells[2] ),
        crate::cli::table::cell(cells[3] ),
        crate::cli::table::cell(cells[4] ),
        crate::cli::table::cell(cells[5] ),
        crate::cli::table::cell(cells[6] ),
        crate::cli::table::cell(cells[7] )
    )
}

const STATE_WIDTH: usize = {
    let mut width = 0;
    let mut i = 0;
    while i < crate::session::state::ALL_STATES.len() {
        let len = crate::session::state::ALL_STATES[i].as_str().len();
        if len > width {
            width = len;
        }
        i += 1;
    }
    width
};

fn header(widths: Widths) -> String {
    let mut cells = [""; 8];
    for (slot, name) in cells.iter_mut().zip(crate::cli::session::SESSIONS_COLUMNS) {
        *slot = name;
    }
    row_line(cells, widths).to_uppercase()
}

fn duration_cell(seconds: Option<i64>) -> String {
    match seconds {
        Some(secs) => format!("{secs}s"),
        None => "-".to_string(),
    }
}

fn agent_cell(agent: Option<&str>) -> String {
    agent.unwrap_or("-").to_string()
}

fn kept_of_matching(layout: &Layout, query: &SessionsQuery) -> (Vec<Row>, usize, Vec<String>) {
    let (rows, unread) = scan_and_unread(layout);
    let matching: Vec<Row> = rows
        .into_iter()
        .filter(|r| listed(query, r.state, r.agent.as_deref()))
        .collect();
    let total = matching.len();
    (matching.into_iter().take(query.limit).collect(), total, unread)
}

fn agent_named_first(layout: &Layout, id: &str) -> Option<String> {
    let file = crate::storage::atomic::open_regular_file(&layout.session_events(id), false).ok()?;
    let mut first = String::new();
    std::io::BufRead::read_line(&mut std::io::Read::take(std::io::BufReader::new(file), 64 * 1024), &mut first).ok()?;
    serde_json::from_str::<serde_json::Value>(&first).ok()?.get("payload")?.get("agent")?.as_str().map(str::to_string)
}

fn matches_past_the_limit(layout: &Layout, row: &serde_json::Value, query: &SessionsQuery) -> bool {
    let id = row["session_id"].as_str().unwrap_or("?");
    let agent = query.agent.as_ref().and_then(|_| agent_named_first(layout, id));
    match row["state"].as_str().and_then(crate::session::state::State::parse) {
        Some(state) => listed(query, state, agent.as_deref()),
        None => query.all && query.agent.is_none(),
    }
}

pub fn rows_the_daemon_holds(
    layout: &Layout,
    rows: &[serde_json::Value],
    query: &SessionsQuery,
) -> (Vec<Row>, Vec<String>, Vec<(String, bool)>) {
    let mut out = Vec::new();
    let mut unread = Vec::new();
    let mut held = Vec::new();
    for row in rows {
        let id = row["session_id"].as_str().unwrap_or("?");
        if out.len() == query.limit {
            held.push((id.to_string(), matches_past_the_limit(layout, row, query)));
            continue;
        }
        let reading = match crate::session::reading::of_session(layout, id) {
            Ok(reading) => reading,
            Err(err) => {
                unread.push(format!("{id} ({err})"));
                continue;
            }
        };
        let not_whole = crate::session::reading::faults_notice(id, &reading);
        let events = reading.events;
        let agent = events
            .first()
            .and_then(|e| e.payload.get("agent"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let replayed =
            crate::session::replay_state(&events).unwrap_or(crate::session::state::State::Created);
        let state = row["state"]
            .as_str()
            .and_then(crate::session::state::State::parse)
            .unwrap_or(replayed);
        if !listed(query, state, agent.as_deref()) {
            held.push((id.to_string(), false));
            continue;
        }
        held.push((id.to_string(), true));
        let (first_words, first_words_via) = first_words_and_via(layout, id, &events);
        out.push(Row {
            id: id.to_string(),
            state,
            project: row["project"].as_str().unwrap_or("").to_string(),
            model: row["model"].as_str().unwrap_or("?").to_string(),
            fell_back_to: row["fell_back_to"].as_str().map(str::to_string),
            events: events.len(),
            started: events.first().map(|e| e.ts.clone()).unwrap_or_default(),
            agent,
            turns: row["turns"].as_u64().unwrap_or(0) as usize,
            duration_sec: duration_of(&events),
            last_activity: events
                .last()
                .map(|e| e.ts.clone())
                .unwrap_or_else(|| "-".to_string()),
            not_whole,
            first_words,
            first_words_from: first_words_from(&events),
            first_words_via,
            name: None,
        });
    }
    (out, unread, held)
}

pub fn and_the_sessions_off_the_daemon(
    layout: &Layout,
    held: (Vec<Row>, Vec<String>, Vec<(String, bool)>),
    query: &SessionsQuery,
) -> (Vec<Row>, Vec<String>, usize) {
    let (mut rows, mut unread, on_the_daemon) = held;
    let mut matching = on_the_daemon.iter().filter(|(_, matches)| *matches).count();
    if query.all {
        return (rows, unread, matching);
    }
    let (on_disk, not_read) = scan_and_unread(layout);
    for row in on_disk {
        if !listed(query, row.state, row.agent.as_deref()) || on_the_daemon.iter().any(|(id, _)| *id == row.id) || rows.iter().any(|held| held.id == row.id) {
            continue;
        }
        matching += 1;
        if rows.len() < query.limit {
            rows.push(row);
        }
    }
    for id in not_read {
        if !unread.contains(&id) {
            unread.push(id);
        }
    }
    (rows, unread, matching)
}

pub fn showing_some(shown: usize, matching: usize, query: &SessionsQuery) -> Option<String> {
    (matching > shown).then(|| {
        let mut asked = String::from("resolute sessions");
        if query.all {
            asked.push_str(" --all");
        }
        if let Some(agent) = &query.agent {
            asked.push_str(&format!(" --agent {agent}"));
        }
        format!("Showing {shown} of {matching}. `{asked} --limit {matching}` shows them all.")
    })
}

pub fn daemon_listing_notes(rows: &[Row], unread: &[String]) -> Option<String> {
    let said: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.not_whole.as_deref())
        .collect();
    let counted = not_counted(unread);
    (!said.is_empty() || counted.is_some()).then(|| {
        said.into_iter()
            .map(str::to_string)
            .chain(counted)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub fn sessions_table(rows: &[Row]) -> String {
    let widest = |seen: Box<dyn Iterator<Item = usize> + '_>, heading: &str, least: usize| {
        seen.chain(std::iter::once(heading.chars().count()))
            .max()
            .unwrap_or_default()
            .max(least)
    };
    let widths = Widths {
        id: widest(
            Box::new(rows.iter().map(|row| crate::cli::table::cell(&(row.id)).display_columns())),
            crate::cli::session::SESSIONS_COLUMNS[0],
            12,
        ),
        agent: widest(
            Box::new(
                rows.iter()
                    .map(|row| crate::cli::table::cell(agent_cell(row.agent.as_deref()) ).display_columns()),
            ),
            crate::cli::session::SESSIONS_COLUMNS[2],
            0,
        ),
        model: widest(
            Box::new(rows.iter().map(|row| crate::cli::table::cell(model_cell(row)).display_columns())),
            crate::cli::session::SESSIONS_COLUMNS[3],
            0,
        ),
    };
    let mut out = header(widths);
    for r in rows {
        out.push_str(&row_line([
            &r.id,
            r.state.as_str(),
            &agent_cell(r.agent.as_deref()),
            &model_cell(r),
            &r.turns.to_string(),
            &duration_cell(r.duration_sec),
            &r.last_activity,
            &named_in_the_list(r),
        ], widths));
    }
    out.trim_end().to_string()
}

pub fn sessions_document(rows: &[Row], query: &SessionsQuery, matching: usize, unread: &[String]) -> String {
    sessions_document_of(rows, query, Some(matching), unread)
}

fn named_in_the_list(row: &Row) -> String {
    match (&row.name, &row.first_words, &row.first_words_via, &row.first_words_from) {
        (Some(name), _, _, _) => name.clone(),
        (None, Some(words), Some(via), _) => format!("(via {via}) {words}"),
        (None, Some(words), None, Some(from)) => format!("(from {from}) {words}"),
        (None, Some(words), None, None) => words.clone(),
        (None, None, _, _) => row.started.clone(),
    }
}

fn model_cell(row: &Row) -> String {
    crate::session::chosen::model_said(&row.model, row.fell_back_to.as_deref())
}

fn sessions_document_of(rows: &[Row], query: &SessionsQuery, matching: Option<usize>, unread: &[String]) -> String {
    let listing: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": r.id,
                "state": r.state.as_str(),
                "agent": r.agent,
                "model": r.model,
                "fell_back_to": r.fell_back_to,
                "project": r.project,
                "turns": r.turns,
                "events": r.events,
                "duration_sec": r.duration_sec,
                "started": r.started,
                "last_activity": r.last_activity,
                "not_whole": r.not_whole,
                "first_words": r.first_words,
                "first_words_from": r.first_words_from,
                "first_words_via": r.first_words_via,
                "name": r.name,
            })
        })
        .collect();
    let whole = serde_json::json!({
        "sessions": listing,
        "filter": {
            "all": query.all,
            "agent": query.agent,
            "limit": query.limit,
        },
        "matching": matching,
        "unreadable": unread,
    });
    serde_json::to_string_pretty(&whole).unwrap_or_else(|_| "{\"sessions\":[]}".to_string())
}

pub fn nothing_matched(query: &SessionsQuery) -> String {
    match (&query.agent, query.all) {
        (Some(agent), _) => format!(
            "No sessions for agent `{agent}`. `resolute sessions --all` lists every session, \
             and `resolute agent list` lists the agents."
        ),
        (None, true) => "No sessions.".to_string(),
        (None, false) => {
            "No active sessions. `resolute sessions --all` includes finished ones.".to_string()
        }
    }
}

pub fn list(layout: &Layout, query: &SessionsQuery) -> String {
    listing_and_whether_it_is_whole(layout, query).0
}

pub fn listing_and_whether_it_is_whole(
    layout: &Layout,
    query: &SessionsQuery,
) -> (String, bool) {
    if let Some(why) = crate::storage::listing::read_dir(&layout.sessions()).could_not_look() {
        return (
            format!(
                "{}\n",
                crate::storage::listing::could_not_look_notice("The sessions on this machine", why)
            ),
            false,
        );
    }
    let (rows, matching, unread) = kept_of_matching(layout, query);
    let rows = named_by_their_owner(layout, rows);
    if rows.is_empty() {
        return match not_counted(&unread) {
            Some(said) => (format!("{}\n{said}\n", nothing_matched(query).trim_end()), false),
            None => (nothing_matched(query), true),
        };
    }
    let mut out = sessions_table(&rows);
    if let Some(said) = showing_some(rows.len(), matching, query) {
        out.push('\n');
        out.push_str(&said);
    }
    for said in rows.iter().filter_map(|row| row.not_whole.as_ref()) {
        out.push('\n');
        out.push_str(said);
    }
    if let Some(said) = not_counted(&unread) {
        out.push('\n');
        out.push_str(&said);
        return (out, false);
    }
    (out, true)
}

fn named_by_their_owner(layout: &Layout, rows: Vec<Row>) -> Vec<Row> {
    let marks = crate::daemon::marks::Marks::load(crate::daemon::marks::marks_file(layout));
    rows.into_iter()
        .map(|mut row| {
            row.name = Some(marks.of(&row.id).label).filter(|label| !label.trim().is_empty());
            row
        })
        .collect()
}

pub fn list_json(layout: &Layout, query: &SessionsQuery) -> String {
    json_listing_and_whether_it_is_whole(layout, query).0
}

pub fn json_listing_and_whether_it_is_whole(layout: &Layout, query: &SessionsQuery) -> (String, bool) {
    let (rows, matching, unread) = kept_of_matching(layout, query);
    let rows = named_by_their_owner(layout, rows);
    (sessions_document_of(&rows, query, Some(matching), &unread), unread.is_empty())
}

pub fn log(layout: &Layout, id: &str, query: &LogQuery) -> Result<String, crate::cli::Failure> {
    let path = layout.session_events(id);
    let held = path.exists().then(|| crate::storage::lock::exclusive(&path));
    let body = match crate::storage::atomic::read_regular(&path) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => {
            return Err(crate::cli::Failure::general(format!(
                "The log of session `{id}` at {} could not be read: {err}. Check that file's \
                 permissions; the session is there.",
                path.display()
            )));
        }
    };
    let reading = crate::session::reading::of_bytes(&body);
    let text = String::from_utf8_lossy(&body);
    let index = crate::events::chain::LogIndex {
        digests: text.lines().map(crate::events::chain::LogIndex::digest).collect(),
        torn_tail: !body.is_empty() && !body.ends_with(b"\n"),
    };
    let not_whole = crate::session::reading::faults_notice(id, &reading);
    let judged = crate::events::chain::judged_as_a_session_log(crate::events::chain::verify_index(&path, &index));
    let settled = held.as_ref().is_none_or(|held| held.was_taken());
    drop(held);
    let unchained = match judged {
        crate::events::chain::Verdict::Unchained | crate::events::chain::Verdict::CoversNothing if body.is_empty() => None,
        verdict @ crate::events::chain::Verdict::Accepted { .. } => Some(verdict.sentence()),
        verdict if verdict.holds() => None,
        verdict => Some(format!(
            "This log does not match its chain: {} What is shown is what the file holds now. \
             `resolute sessions verify {id}` says the same.{}",
            verdict.sentence(),
            match settled {
                true => "",
                false => " The log could not be locked while it was read, so a write in progress may be what does not match.",
            }
        )),
    };
    let not_whole = match (not_whole, unchained) {
        (Some(said), Some(chain)) => Some(format!("{said}\n{chain}")),
        (said, chain) => said.or(chain),
    };
    let events = reading.events;
    if events.is_empty() {
        if !layout.session(id).exists() {
            return Err(crate::cli::Failure::not_found(format!(
                "No session `{id}`. `resolute sessions --all` lists what exists."
            )));
        }
        if let Some(said) = not_whole {
            return Err(crate::cli::Failure::general(said));
        }
        return Ok(format!("Session `{id}` has written no events to its log.\n"));
    }

    let seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    let chosen: std::collections::BTreeSet<u64> =
        select(query, &seqs).into_iter().copied().collect();

    let mut out = String::new();
    for event in events
        .iter()
        .filter(|e| chosen.contains(&e.seq))
        .filter(|e| !query.relay || crate::mcp::broker::is_relay_event(&e.event_type))
    {
        if query.raw {
            out.push_str(&event.to_json());
            out.push('\n');
        } else {
            out.push_str(&render(event));
            out.push('\n');
            if query.verbose {
                for line in every_field_of(event) {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
    }
    if let Some(said) = not_whole {
        if query.raw {
            eprintln!("{said}");
        } else {
            out.push_str(&said);
        }
    }
    Ok(out.trim_end().to_string())
}

fn stated_reason(event: &Event) -> String {
    let Some(schema) = crate::events::lookup(&event.event_type) else {
        return String::new();
    };
    for field in schema.fields {
        if !field.required || !matches!(field.name, "message" | "reason") {
            continue;
        }
        if let Some(said) = event.payload.get(field.name).and_then(|v| v.as_str()) {
            return one_line(said);
        }
    }
    String::new()
}

pub const NOTHING_THE_SCHEMA_DECLARES: &str = "";

fn what_the_schema_declares(event: &Event) -> String {
    let Some(schema) = crate::events::lookup(&event.event_type) else {
        return NOTHING_THE_SCHEMA_DECLARES.to_string();
    };
    let mut named: Vec<String> = Vec::new();
    for field in schema.fields {
        if !field.required {
            continue;
        }
        let Some(value) = event.payload.get(field.name) else {
            continue;
        };
        let shown = match value {
            serde_json::Value::String(text) => one_line(text),
            serde_json::Value::Null => String::new(),
            other => one_line(&other.to_string()),
        };
        if shown.is_empty() {
            continue;
        }
        named.push(format!("{}={shown}", field.name));
    }
    named.join("  ")
}

pub fn render(event: &Event) -> String {
    let detail = match event.event_type.as_str() {
        "user_msg" | "model_turn" => event
            .payload
            .get("content")
            .and_then(|v| v.as_str())
            .map(one_line)
            .filter(|said| !said.is_empty())
            .unwrap_or_else(|| what_the_schema_declares(event)),
        "tool_result" => {
            let tool = event
                .payload
                .get("tool")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            if event.payload.get("success").is_some_and(serde_json::Value::is_null) {
                let id = event.payload.get("result").and_then(|result| result.get("background_session_id")).and_then(serde_json::Value::as_str);
                match id {
                    Some(id) => format!("{tool} still running: {id}"),
                    None => format!("{tool} still running"),
                }
            } else {
            let ok = event
                .payload
                .get("work_succeeded")
                .and_then(|v| v.as_bool())
                .or_else(|| event.payload.get("success").and_then(|v| v.as_bool()))
                .unwrap_or(false);
            match (ok, why_it_failed(event)) {
                (true, _) => format!("{tool} ok"),
                (false, Some(why)) => format!("{tool} FAILED: {why}"),
                (false, None) => format!("{tool} FAILED"),
            }
            }
        }
        "model_fallback" => {
            let moved = format!(
                "{} -> {}",
                event
                    .payload
                    .get("from_model")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?"),
                event
                    .payload
                    .get("to_model")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?")
            );
            let said = stated_reason(event);
            if said.is_empty() {
                moved
            } else {
                format!("{moved}: {said}")
            }
        }
        "session_state_change" => {
            let moved = format!(
                "{} -> {}",
                event
                    .payload
                    .get("from_state")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?"),
                event
                    .payload
                    .get("to_state")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?")
            );
            let said = stated_reason(event);
            if said.is_empty() {
                moved
            } else {
                format!("{moved}: {said}")
            }
        }
        _ => {
            let said = stated_reason(event);
            if said.is_empty() {
                what_the_schema_declares(event)
            } else {
                said
            }
        }
    };
    let detail = match (event.payload.get("from").and_then(|v| v.as_str()), the_operator_sent_it_via(event)) {
        _ if event.event_type != "user_msg" => detail,
        (Some(from), _) => format!("[from {from}, not the operator] {detail}"),
        (None, Some(via)) => format!("[the operator, via {via}] {detail}"),
        (None, None) => detail,
    };

    let calls = event
        .payload
        .get("tool_calls")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|c| c.get("tool").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty())
        .map(|s| format!(" [{s}]"))
        .unwrap_or_default();

    format!(
        "{:>4}  {}  {:<21} {}{}",
        crate::cli::table::cell(event.seq ),
        crate::cli::table::cell(&(event.ts)),
        crate::cli::table::cell(&(event.event_type)),
        crate::cli::table::cell(&(detail)),
        crate::cli::table::cell(&(calls))
    )
}

fn why_it_failed(event: &Event) -> Option<String> {
    let said = event
        .payload
        .get("error")
        .and_then(|v| v.as_str())
        .map(|error| error.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|error| !error.is_empty());
    said.or_else(|| {
        event
            .payload
            .get("result")
            .and_then(|result| result.get("exit_code"))
            .and_then(|code| code.as_i64())
            .map(|code| format!("exited with code {code}"))
    })
}

fn every_field_of(event: &Event) -> Vec<String> {
    let mut lines = Vec::new();
    let mut walk = vec![(String::new(), serde_json::Value::Object(event.payload.clone()))];
    while let Some((at, value)) = walk.pop() {
        match value {
            serde_json::Value::Object(fields) => {
                for (name, inner) in fields.into_iter().rev() {
                    let named = match at.is_empty() {
                        true => name,
                        false => format!("{at}.{name}"),
                    };
                    walk.push((named, inner));
                }
            }
            serde_json::Value::String(text) => {
                lines.push(format!("      {at}: {}", crate::cli::table::cell(text.split_whitespace().collect::<Vec<_>>().join(" "))));
            }
            other => lines.push(format!("      {at}: {other}")),
        }
    }
    lines
}

fn one_line(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 70 {
        return flat;
    }
    let head: String = flat.chars().take(67).collect();
    format!("{head}...")
}

pub struct Undone {
    pub restores: Vec<crate::session::history::Restore>,
    pub cascade: bool,
}

impl Undone {
    pub fn notice(&self) -> String {
        if !self.cascade {
            return self
                .restores
                .first()
                .map(crate::session::history::Restore::notice)
                .unwrap_or_default();
        }
        let from = self
            .restores
            .iter()
            .map(|r| r.restored_from_seq)
            .min()
            .unwrap_or(0);
        let mut out = String::new();
        for restore in &self.restores {
            out.push_str(&format!("  {}\n", restore.notice()));
        }
        out.push_str(&crate::session::history::cascade_notice(
            self.restores.len(),
            from,
        ));
        out
    }
}

pub fn with_a_write_at(layout: &Layout, rows: &[Row], seq: u64, cascade: bool) -> Vec<Row> {
    rows.iter()
        .filter(|row| {
            let events = read_events(layout, &row.id);
            events.iter().any(|event| {
                (event.seq == seq || (cascade && event.seq > seq))
                    && !crate::session::history::files_written(&events, event).is_empty()
            })
        })
        .cloned()
        .collect()
}

fn has_pending_tool_calls(events: &[Event]) -> bool {
    if events.windows(2).any(|pair| pair[0].seq >= pair[1].seq) {
        let mut ordered: Vec<&Event> = events.iter().collect();
        ordered.sort_unstable_by_key(|event| event.seq);
        return pending_in_reverse(ordered.into_iter().rev());
    }
    pending_in_reverse(events.iter().rev())
}

fn pending_in_reverse<'a>(events: impl Iterator<Item = &'a Event>) -> bool {
    let mut results = std::collections::HashMap::new();
    for event in events {
        let id = event.payload.get("call_id").and_then(serde_json::Value::as_str);
        if event.event_type == "tool_result" && !crate::events::is_a_running_stub(event) {
            if let Some(id) = id { results.insert(id, event.seq); }
        } else if event.event_type == "tool_call" {
            let Some(id) = id else { return true; };
            if results.remove(id).is_none_or(|seq| seq <= event.seq) { return true; }
        }
    }
    false
}

pub fn undo(
    layout: &Layout,
    session_id: &str,
    seq: u64,
    cascade: bool,
    force: bool,
    policy: crate::storage::perms::Policy,
    threshold: usize,
) -> Result<Undone, String> {
    use crate::session::history;

    if !crate::session::live::is_id(session_id) {
        return Err(format!(
            "`{session_id}` is not a session id, so it names no session to undo \
             anything in. `resolute sessions` lists the ones there are."
        ));
    }

    let events = try_read_events(layout, session_id).map_err(|err| {
        format!(
            "The event log of session {session_id} ({}) could not be read: {err}. Nothing was \
             undone; it is there but unreadable, not missing.",
            layout.session_events(session_id).display()
        )
    })?;
    if events.is_empty() {
        return Err(format!("No event log for session {session_id}."));
    }

    let state = crate::session::replay_state(&events).unwrap_or(crate::session::state::State::Created);
    let marker = events.iter().rposition(|event| event.event_type == "session_state_change" && event.payload.get("turn_in_progress").and_then(serde_json::Value::as_bool).is_some());
    let in_turn = marker.and_then(|at| {
        let working = events[at].payload.get("turn_in_progress").and_then(serde_json::Value::as_bool)?;
        if !working && events[at + 1..].iter().any(|event| event.event_type == "session_state_change" && event.payload.get("to_state").and_then(serde_json::Value::as_str) == Some("running")) { None } else { Some(working) }
    });
    let pending_tool = has_pending_tool_calls(&events);
    let working = pending_tool || in_turn.unwrap_or(matches!(state,
        crate::session::state::State::Running
            | crate::session::state::State::WaitingPermission
            | crate::session::state::State::WaitingPlanApproval
            | crate::session::state::State::WaitingModeResolution));
    if !state.is_terminal() && state != crate::session::state::State::Detached && working
        && (crate::session::live::open_in_this_process(session_id)
            || crate::session::live::running_in_another_process(layout, policy, session_id).is_some())
    {
        return Err(format!("Session {session_id} is running, so nothing was restored while its writer is active. End it where it runs (`resolute end {session_id}` for a daemon session, or Ctrl-C in its terminal), then retry the undo."));
    }

    let targets = history::undo_targets(&events, session_id, seq, cascade, force)?;

    let mut log = crate::events::log::EventLog::open(layout, session_id, policy, threshold)
        .map_err(|err| format!("Cannot open the log for {session_id}: {err}"))?;
    let (_, index) = log.read_with_index().map_err(|err| format!("The event log of session {session_id} could not be read whole: {err} Nothing was undone."))?;
    let integrity = crate::events::chain::judged_as_a_session_log(crate::events::chain::verify_index(log.path(), &index));
    let acts_on_the_log = targets.iter().any(|seq| events.iter().any(|event| event.seq == *seq));
    if acts_on_the_log && !integrity.holds() {
        return Err(format!("{} Nothing was undone, since an undo writes what the log names. Manual: Imported session history.", integrity.sentence()));
    }
    log.set_redactor(crate::chronicle::export::operator_redactor());

    let mut record = |restore: &history::Restore| -> Result<(), String> {
        let event = crate::events::Event::new(
            0,
            crate::events::clock::now_iso8601(),
            session_id,
            history::RESTORED_EVENT,
            restore.to_payload(),
        );
        log.append(event).map_err(|err| {
            format!("The file was restored and the event was not logged: {err}")
        })?;
        if let Some(fault) = log.take_write_fault() {
            crate::daemon::log::note(layout, &format!("session {session_id}: {fault}"));
        }
        Ok(())
    };
    let restores = history::restore_targets(layout, session_id, &events, &targets, cascade, force, &mut record)?;

    Ok(Undone { restores, cascade })
}

fn model_context(
    layout: &Layout,
    model_id: &str,
) -> Option<crate::context::settings::ModelContext> {
    let (entries, _) = crate::gateway::store::scan(&layout.models());
    entries
        .into_iter()
        .find(|entry| entry.manifest.id == model_id)
        .map(|entry| crate::context::settings::ModelContext::from_manifest(&entry.manifest))
}

struct IngestionStubs {
    count: usize,
    bytes: u64,
    each: Vec<(u64, u64)>,
}

fn ingestion_stubs(layout: &Layout, id: &str, events: &[Event]) -> IngestionStubs {
    let stubbed: Vec<&Event> = events
        .iter()
        .filter(|e| {
            e.payload
                .get("stubbed_at_ingestion")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        })
        .collect();
    if stubbed.is_empty() {
        return IngestionStubs { count: 0, bytes: 0, each: Vec::new() };
    }
    let log = crate::events::log::EventLog::open(
        layout,
        id,
        crate::storage::perms::Policy::from_config(None).unwrap_or_default(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    );
    let each: Vec<(u64, u64)> = stubbed
        .iter()
        .map(|event| {
            let bytes = match &log {
                Ok(log) => log
                    .content(event)
                    .ok()
                    .flatten()
                    .map(|content| content.len() as u64)
                    .unwrap_or_else(|| inline_bytes(event)),
                Err(_) => inline_bytes(event),
            };
            (event.seq, bytes)
        })
        .collect();
    IngestionStubs {
        count: stubbed.len(),
        bytes: each.iter().map(|(_, bytes)| bytes).sum(),
        each,
    }
}

fn inline_bytes(event: &Event) -> u64 {
    let field = match event.event_type.as_str() {
        "tool_result" => "result",
        _ => "content",
    };
    event
        .payload
        .get(field)
        .map(|value| match value {
            serde_json::Value::String(text) => text.len() as u64,
            other => other.to_string().len() as u64,
        })
        .unwrap_or(0)
}

pub fn context_receipt(
    layout: &Layout,
    id: &str,
    verbose: bool,
) -> Result<String, crate::cli::Failure> {
    let events = read_events(layout, id);
    if events.is_empty() {
        return Err(crate::cli::Failure::not_found(format!(
            "No session `{id}`. `resolute sessions --all` lists what exists."
        )));
    }

    let of =
        |kind: &str| -> Vec<&Event> { events.iter().filter(|e| e.event_type == kind).collect() };
    let turns = of("model_turn");
    let pruned = of(crate::context::prune::PRUNED_EVENT);
    let compacted = of("context_compacted");
    let retrievals = of("stub_retrieved");

    let chosen = crate::session::chosen::fold(&events);
    let model = chosen.model.as_deref().unwrap_or_else(|| {
        events
            .first()
            .and_then(|e| e.payload.get("model_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("unconfigured")
    });

    let context = model_context(layout, model);
    let said = crate::session::chosen::model_said(model, chosen.fell_back_to.as_deref());

    let mut out = format!("Session {id} - Context Receipt\n");
    out.push_str(&"=".repeat(32));
    out.push('\n');
    out.push_str(&format!("Total turns: {}\n", turns.len()));
    match context {
        _ if chosen.context_enabled == Some(false) => out.push_str(&format!(
            "Model: {said}\nContext management: off, as `/context off` set it, so no threshold fires. `/context on` turns it back on.\n\n"
        )),
        Some(ctx) if ctx.window > 0 => {
            out.push_str(&format!("Model: {said} ({} window)\n", ctx.window));
            out.push_str(&format!(
                "Pruning threshold: {} ({:.0}%)\n",
                (ctx.window as f64 * ctx.pruning_threshold) as u64,
                ctx.pruning_threshold * 100.0
            ));
            out.push_str(&format!(
                "Compaction threshold: {} ({:.0}%)\n\n",
                (ctx.window as f64 * ctx.compaction_threshold) as u64,
                ctx.compaction_threshold * 100.0
            ));
        }
        _ => out.push_str(&format!(
            "Model: {said} (no window declared, so no threshold fired)\n\n"
        )),
    }

    let flagged = |e: &Event, key: &str| e.payload.get(key).and_then(|v| v.as_bool()) == Some(true);
    let released_count = pruned.iter().filter(|e| flagged(e, "released")).count();
    let forced_count = pruned
        .iter()
        .filter(|e| !flagged(e, "released") && flagged(e, "forced"))
        .count();
    out.push_str(&format!(
        "Pruning events: {} ({} boundary, {} forced, {} released by the agent)\n",
        pruned.len(),
        pruned.len() - forced_count - released_count,
        forced_count,
        released_count
    ));
    for event in &pruned {
        let spans = event
            .payload
            .get("pruned_spans")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        let freed = event
            .payload
            .get("tokens_freed")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        out.push_str(&format!(
            "  - seq {}: {spans} results stubbed, about {freed} tokens saved{}\n",
            event.seq,
            if flagged(event, "released") {
                " (released by the agent)"
            } else if flagged(event, "forced") {
                " (forced)"
            } else {
                ""
            }
        ));
    }

    out.push_str(&format!("\nCompaction events: {}\n", compacted.len()));
    for event in &compacted {
        let before = event
            .payload
            .get("tokens_before")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let after = event
            .payload
            .get("tokens_after")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let span = |key: &str| event.payload.get(key).and_then(serde_json::Value::as_u64);
        match (span("from_seq"), span("to_seq")) {
            (Some(from), Some(to)) => out.push_str(&format!(
                "  - seqs {from}-{to} summarized, {before} tokens -> {after} tokens\n"
            )),
            _ => out.push_str(&format!(
                "  - seq {} summarized, {before} tokens -> {after} tokens\n",
                event.seq
            )),
        }
    }

    out.push_str(&format!("\nRetrievals: {}\n", retrievals.len()));
    if !retrievals.is_empty() {
        let count = |verdict: &str| {
            retrievals
                .iter()
                .filter(|e| e.payload.get("verdict").and_then(|v| v.as_str()) == Some(verdict))
                .count()
        };
        out.push_str(&format!(
            "  - {} current, {} fresh_rerun, {} stale_labeled\n",
            count("current"),
            count("fresh_rerun"),
            count("stale_labeled")
        ));
    }

    let ingested = ingestion_stubs(layout, id, &events);
    if ingested.count > 0 {
        out.push_str(&format!(
            "\nIngestion stubs: {} results, {} bytes total never entered context\n",
            ingested.count, ingested.bytes
        ));
    }

    let peak_turn = turns
        .iter()
        .filter_map(|e| e.payload.get("tokens_in").and_then(serde_json::Value::as_u64).map(|tokens| (tokens, e.seq)))
        .max();
    let peak = peak_turn.map(|(tokens, _)| tokens);
    let in_the_tail_at_peak = |seq: u64| peak_turn.is_none_or(|(_, at)| seq < at);
    let receipt = crate::context::stubs::Receipt {
        saved_by_pruning: pruned
            .iter()
            .filter(|e| in_the_tail_at_peak(e.seq))
            .filter_map(|e| {
                e.payload
                    .get("tokens_freed")
                    .and_then(serde_json::Value::as_u64)
            })
            .sum(),
        saved_by_ingestion_stubbing: u64::from(crate::context::manager::tokens_of(
            ingested
                .each
                .iter()
                .filter(|(seq, _)| in_the_tail_at_peak(*seq))
                .map(|(_, bytes)| *bytes as usize)
                .sum(),
        )),
        ..Default::default()
    };
    let all_reported = turns.iter().all(|event| event.payload.get("tokens_in").and_then(serde_json::Value::as_u64).is_some());
    let known_peak = peak.filter(|_| all_reported);
    let counterfactual = known_peak.map(|peak| receipt.counterfactual_tokens(peak));
    out.push_str(&tokens_line("\nPeak context", known_peak));
    out.push_str(&tokens_line("Counterfactual (without pruning)", counterfactual));
    if let Some(ctx) = context
        && ctx.window > 0
    {
        out.push_str(&format!(
            "  {}\n",
            crate::context::stubs::compaction_backstop_note(
                (ctx.window as f64 * ctx.compaction_threshold) as u64
            )
        ));
    }
    if counterfactual.is_some_and(|tokens| tokens > 0) {
        out.push_str(&format!(
            "Tokens saved: {} ({:.1}% reduction), {}\n",
            receipt.tokens_saved(),
            receipt.reduction_percent(known_peak.unwrap_or(0)),
            crate::context::stubs::BYTES_NOT_TOKENS
        ));
    } else if counterfactual.is_none() {
        out.push_str("Tokens saved: percentage unavailable because provider usage was not reported\n");
    } else {
        out.push_str("Tokens saved: 0\n");
    }

    let mut thrash = crate::context::compaction::ThrashDetector::new();
    let thrashed = compacted
        .iter()
        .map(|c| turns.iter().filter(|t| t.seq < c.seq).count() as u32)
        .any(|turn| thrash.compacted(turn).is_some());
    out.push_str(&format!("Thrashing detected: {}\n", if thrashed { "yes" } else { "no" }));

    if verbose {
        out.push_str("\nPer turn:\n");
        for (n, event) in turns.iter().enumerate() {
            let int = |key: &str| {
                event
                    .payload
                    .get(key)
                    .and_then(serde_json::Value::as_u64)

            };
            out.push_str(&format!(
                "  turn {:>3}  seq {:>5}  in {:>8}  out {:>6}\n",
                crate::cli::table::cell(n + 1 ),
                crate::cli::table::cell(event.seq ),
                crate::cli::table::cell(crate::gateway::usage::token_cell(int("tokens_in")) ),
                crate::cli::table::cell(crate::gateway::usage::token_cell(int("tokens_out")) )
            ));
        }
    }

    if verbose {
        out.push_str(&cabinet_lines(layout));
    }

    out.push('\n');
    for line in crate::cli::ui::layout::wrap_left(crate::context::stubs::TOKEN_COUNT_CAVEAT, 0, 78)
    {
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out.trim_end().to_string())
}


fn tokens_line(label: &str, count: Option<u64>) -> String {
    match count {
        Some(count) => format!("{label}: {count} tokens\n"),
        None => format!(
            "{label}: {}\n",
            crate::gateway::usage::NOT_REPORTED
        ),
    }
}

fn cabinet_lines(layout: &Layout) -> String {
    use crate::context::cabinet::USER_TERM;
    use crate::context::review;

    let policy = crate::storage::perms::Policy::default();
    let built = match crate::context::cabinet::all(layout, policy)
        .and_then(|cabinets| review::build(layout, &cabinets))
    {
        Ok(built) => built,
        Err(err) => return format!("\nIn your {USER_TERM}\nNot known: {err}.\n"),
    };
    if built.holdings.is_empty() {
        return String::new();
    }

    let mut out = format!("\nIn your {USER_TERM}\n");
    out.push_str(&format!(
        "Documents filed rather than inlined: {}\n",
        built.holdings.iter().map(|h| h.documents).sum::<usize>()
    ));
    out.push_str(&format!(
        "Held: {}\n",
        crate::context::cabinet_notice::user_size(built.total_bytes)
    ));
    if let Some(largest) = built.holdings.first() {
        out.push_str(&format!(
            "Largest: {} ({} would be freed by clearing it)\n",
            largest.description,
            crate::context::cabinet_notice::user_size(largest.frees_bytes)
        ));
    }
    out
}

pub struct Cleaning<'a> {
    pub layout: &'a Layout,
    pub query: Option<crate::cli::session::CleanQuery>,
    pub cascade: Option<String>,
    pub policy: crate::storage::perms::Policy,
}

pub struct Candidate {
    pub id: String,
    pub description: String,
    pub started: String,
    pub own_bytes: u64,
    pub frees_bytes: u64,
}

pub struct Plan {
    pub candidates: Vec<Candidate>,
    pub still_running: Vec<String>,
    pub unread: Vec<String>,
    pub cabinets_unread: Option<String>,
}

impl Plan {
    pub fn not_whole(&self) -> Vec<String> {
        let mut said = Vec::new();
        if let Some(err) = &self.cabinets_unread {
            said.push(format!(
                "The sizes shown leave out the documents these sessions filed: the {} \
                 could not be read ({err}), and nothing can be removed until it can.",
                crate::context::cabinet::USER_TERM
            ));
        }
        if let Some(counted) = not_counted(&self.unread) {
            said.push(format!("{counted} They are not removed."));
        }
        said
    }
}

impl<'a> Cleaning<'a> {
    pub fn of_one_session(
        layout: &'a Layout,
        session_id: &str,
        policy: crate::storage::perms::Policy,
    ) -> Cleaning<'a> {
        Cleaning {
            layout,
            query: None,
            cascade: Some(session_id.to_string()),
            policy,
        }
    }

    pub fn for_the_clean_command(
        layout: &'a Layout,
        query: crate::cli::session::CleanQuery,
        cascade: Option<String>,
        policy: crate::storage::perms::Policy,
    ) -> Cleaning<'a> {
        let names_a_family_and_no_filter =
            cascade.is_some() && query.state.is_none() && query.older_than_secs.is_none();
        Cleaning {
            layout,
            query: (!names_a_family_and_no_filter).then_some(query),
            cascade,
            policy,
        }
    }

    pub fn plan(&self) -> Plan {
        let (cabinets, cabinets_unread) = match crate::context::cabinet::all(self.layout, self.policy) {
            Ok(cabinets) => (cabinets, None),
            Err(err) => (Vec::new(), Some(err.to_string())),
        };
        let now = crate::events::clock::now_iso8601();
        let mut descendants = std::collections::BTreeSet::new();
        if let Some(parent) = &self.cascade {
            collect_descendants(self.layout, parent, &mut descendants);
        }

        let mut out = Vec::new();
        let mut still_running = Vec::new();
        let (rows, unread) = scan_and_unread(self.layout);
        for row in rows {
            let age = age_secs(&row.started, &now);
            let matched = self
                .query
                .as_ref()
                .is_some_and(|query| crate::cli::session::cleaned(query, row.state, age));
            let cascaded =
                self.cascade.as_deref() == Some(row.id.as_str()) || descendants.contains(&row.id);
            if !matched && !cascaded {
                continue;
            }
            if !row.state.is_terminal() {
                still_running.push(row.id.clone());
                continue;
            }
            let events = read_events(self.layout, &row.id);
            out.push(Candidate {
                description: crate::session::describe::describe(self.layout, &row.id, &events),
                started: row.started.clone(),
                own_bytes: directory_bytes(&self.layout.session(&row.id), &cabinets, &row.id),
                frees_bytes: crate::context::clearing::preview(
                    self.layout,
                    &cabinets,
                    std::slice::from_ref(&row.id),
                )
                .frees_bytes,
                id: row.id,
            });
        }
        out.sort_by(|a, b| {
            (b.own_bytes + b.frees_bytes)
                .cmp(&(a.own_bytes + a.frees_bytes))
                .then(a.id.cmp(&b.id))
        });
        still_running.sort();
        Plan {
            candidates: out,
            still_running,
            unread,
            cabinets_unread,
        }
    }

    pub fn held_back(still_running: &[String]) -> Option<String> {
        (!still_running.is_empty()).then(|| {
            format!(
                "{} session(s) named here are still running and are not removed: {}. \
                 A session holds its own files open, so stop one with `resolute kill \
                 <id>` before removing it.",
                still_running.len(),
                still_running.join(", ")
            )
        })
    }

    pub fn render(&self, candidates: &[Candidate]) -> String {
        if candidates.is_empty() {
            return "No sessions match. `resolute sessions --all` lists every session, and only \
                    finished ones can be cleaned.\n"
                .to_string();
        }
        let width = candidates
            .iter()
            .map(|c| crate::cli::table::cell(&(c.description)).display_columns())
            .max()
            .unwrap_or(20)
            .clamp(20, 46);
        let mut out = String::from("  Sessions to remove\n\n");
        for candidate in candidates {
            let description = crate::cli::table::fit_table_cell(&candidate.description, width);
            out.push_str(&format!(
                "  {:<10}  {:<10}  {:<width$}  {:>10}\n",
                crate::cli::table::cell(&(candidate.id)),
                crate::cli::table::cell(candidate.started.split('T').next().unwrap_or("") ),
                crate::cli::table::cell(&(description)),
                crate::cli::table::cell(
                    crate::context::cabinet_notice::user_size(
                        candidate.own_bytes + candidate.frees_bytes
                    ) 
                )
            ));
        }
        out
    }

    pub fn question(&self, candidates: &[Candidate]) -> String {
        let total: u64 = candidates.iter().map(|c| c.own_bytes + c.frees_bytes).sum();
        crate::session::history::clean_question(
            candidates.len(),
            &crate::context::cabinet_notice::user_size(total),
        )
    }

    pub fn clean_prompt(&self, candidates: &[Candidate]) -> String {
        let total: u64 = candidates.iter().map(|c| c.own_bytes + c.frees_bytes).sum();
        crate::session::history::clean_confirmation(
            candidates.len(),
            &crate::context::cabinet_notice::user_size(total),
        )
    }

    pub fn finish_earlier_removals(&self) -> Vec<String> {
        let mut said = Vec::new();
        for entry in crate::storage::listing::read_dir(self.layout.root()).read_entries() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_prefix(BEING_REMOVED) else {
                continue;
            };
            match std::fs::remove_dir_all(entry.path()) {
                Ok(()) => said.push(format!(
                    "What an earlier clean could not delete of session {id} is deleted now."
                )),
                Err(err) => said.push(format!(
                    "What an earlier clean could not delete of session {id} is still at {} \
                     ({err}). Check the permissions there and run this again.",
                    entry.path().display()
                )),
            }
        }
        let cabinets = crate::context::cabinet::all(self.layout, self.policy).unwrap_or_default();
        for cabinet in cabinets {
            match cabinet.forget_what_no_session_holds() {
                Ok((0, _)) => {}
                Ok((count, bytes)) => said.push(format!(
                    "{count} document(s) no session holds any more were removed from your {}, \
                     freeing {}: the sessions that read them were deleted.",
                    crate::context::cabinet::USER_TERM,
                    crate::context::cabinet_notice::user_size(bytes)
                )),
                Err(err) => said.push(format!(
                    "Documents no session holds any more could not all be removed from your {} \
                     at {} ({err}), so the space they use is still counted.",
                    crate::context::cabinet::USER_TERM,
                    cabinet.root().display()
                )),
            }
        }
        said
    }

    #[cfg(test)]
    fn remove(&self, candidates: &[Candidate]) -> String {
        self.remove_saying_whether_all_went(candidates).0
    }

    pub fn remove_saying_whether_all_went(&self, candidates: &[Candidate]) -> (String, bool) {
        let asked = candidates.len();
        let cabinets = match crate::context::cabinet::all(self.layout, self.policy) {
            Ok(cabinets) => cabinets,
            Err(err) => {
                return (format!(
                    "Nothing was removed: {err}. A session's documents are cleared from \
                     the {} before the session goes, and without knowing every {} that \
                     cannot be done. Fix that and run this again.",
                    crate::context::cabinet::USER_TERM,
                    crate::context::cabinet::USER_TERM
                ), asked == 0);
            }
        };
        let held = crate::storage::lock::exclusive(&self.layout.sessions());
        let (candidates, gone): (Vec<&Candidate>, Vec<&Candidate>) = candidates
            .iter()
            .partition(|c| !matches!(std::fs::symlink_metadata(self.layout.session(&c.id)), Err(err) if err.kind() == std::io::ErrorKind::NotFound));
        let ids: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
        let cleared = crate::context::clearing::clear(self.layout, &cabinets, &ids);

        let mut removed = 0;
        let mut left_on_disk = 0;
        let mut freed = cleared.bytes_freed;
        let mut problems = cleared.problems;
        if !gone.is_empty() {
            let named: Vec<&str> = gone.iter().map(|c| c.id.as_str()).collect();
            problems.push(format!(
                "{} session(s) listed above were already gone when this run reached them, \
                 removed by another run, so they are not counted here: {}.",
                gone.len(),
                named.join(", ")
            ));
        }
        if !held.was_taken() {
            problems.push(format!(
                "Another `resolute sessions clean` could not be held off while this one \
                 removed sessions ({}), so a session both removed may be counted by both.",
                std::io::Error::from(held.refused_kind())
            ));
        }
        let mut marks =
            crate::daemon::marks::Marks::load(crate::daemon::marks::marks_file(self.layout));
        let mut attachments_removed = Vec::new();
        for candidate in candidates {
            let aside = being_removed(self.layout, &candidate.id);
            let working_folder = crate::daemon::sessionctl::working_folder_of(self.layout, &candidate.id);
            match std::fs::rename(self.layout.session(&candidate.id), &aside) {
                Ok(()) => {
                    removed += 1;
                    match working_folder.map(|project| crate::daemon::sessionctl::remove_the_attachments_in_the_project(&project, &candidate.id)) {
                        Some(Ok(Some(folder))) => attachments_removed.push(folder.display().to_string()),
                        Some(Err(why)) => {
                            left_on_disk += 1;
                            problems.push(why);
                        }
                        Some(Ok(None)) | None => {}
                    }
                    match std::fs::remove_dir_all(&aside) {
                        Ok(()) => freed += candidate.own_bytes,
                        Err(err) => {
                            left_on_disk += 1;
                            problems.push(format!(
                                "Session {} is removed from your sessions, and up to {} of its \
                                 files are still on disk in {}, not counted as freed, because \
                                 they could not be deleted ({err}). Nothing reads them there, \
                                 and the next `resolute sessions clean` deletes them.",
                                candidate.id,
                                crate::context::cabinet_notice::user_size(candidate.own_bytes),
                                aside.display()
                            ));
                        }
                    }
                    if let Err(why) = marks.forget(&candidate.id, self.policy) {
                        problems.push(format!(
                            "Session {} was removed, and its pin and label are still held \
                             because they could not be forgotten: {why}",
                            candidate.id
                        ));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => problems.push(format!(
                    "Session {} could not be removed, so it is still on disk. The reason given \
                     was: {err}. Check the permissions on {} and try again.",
                    candidate.id,
                    self.layout.session(&candidate.id).display()
                )),
                Err(err) => problems.push(format!(
                    "Session {} could not be removed, so it is still on disk. The reason given \
                     was: {err}. Nothing of it was changed, so running this again is safe.",
                    candidate.id
                )),
            }
        }
        let mut out = crate::session::history::clean_report(
            removed,
            &crate::context::cabinet_notice::user_size(freed),
        );
        if cleared.kept > 0 {
            out.push_str(&format!(
                "\n{} document{} stayed: another session is still reading {}.",
                cleared.kept,
                if cleared.kept == 1 { "" } else { "s" },
                if cleared.kept == 1 { "it" } else { "them" },
            ));
        }
        for folder in attachments_removed {
            out.push_str(&format!("\nIts attached files in {folder} were removed with it."));
        }
        let all_went = removed + gone.len() == asked && left_on_disk == 0;
        for problem in problems {
            out.push_str(&format!("\n{problem}"));
        }
        (out, all_went)
    }
}

fn collect_descendants(
    layout: &Layout,
    parent: &str,
    out: &mut std::collections::BTreeSet<String>,
) {
    let mut children: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for row in scan(layout) {
        if let Some(of) = Meta::read(layout, &row.id).and_then(|m| m.parent_session) {
            children.entry(of).or_default().push(row.id);
        }
    }
    let mut frontier = vec![parent.to_string()];
    while let Some(current) = frontier.pop() {
        for child in children.get(&current).into_iter().flatten() {
            if child != parent && out.insert(child.clone()) {
                frontier.push(child.clone());
            }
        }
    }
}

fn directory_bytes(
    dir: &std::path::Path,
    cabinets: &[crate::context::cabinet::Cabinet],
    _session: &str,
) -> u64 {
    let mut total = 0;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            total += directory_bytes(&entry.path(), cabinets, _session);
        } else if let Some(name) = entry.file_name().to_str() {
            if cabinets.iter().any(|c| c.path(name).exists()) {
                continue;
            }
            total += meta.len();
        }
    }
    total
}

fn age_secs(started: &str, now: &str) -> u64 {
    let at = crate::events::clock::epoch_from_iso8601;
    match (at(started), at(now)) {
        (Some(then), Some(at_now)) => (at_now - then).max(0) as u64,
        _ => 0,
    }
}

const BEING_REMOVED: &str = ".session-removing-";

fn being_removed(layout: &Layout, id: &str) -> std::path::PathBuf {
    layout.root().join(format!("{BEING_REMOVED}{id}"))
}

pub struct Unverified {
    pub exit: crate::cli::Exit,
    pub message: String,
}

pub fn verify_chain(layout: &crate::storage::Layout, id: &str) -> Result<String, Unverified> {
    let events = layout.session_events(id);
    let chain = events.with_file_name(crate::events::chain::FILE);
    let present = |path: &std::path::Path| match crate::storage::presence::at(path) {
        crate::storage::presence::Presence::Absent => Ok(false),
        crate::storage::presence::Presence::Unexaminable(err) => Err(Unverified {
            exit: crate::cli::Exit::PermissionDenied,
            message: format!(
                "Session {id}\n{} could not be examined: {err}. Whether the record is \
                 intact cannot be answered until it can be read.\n",
                path.display()
            ),
        }),
        _ => Ok(true),
    };

    if !present(&layout.session(id))? {
        return Err(Unverified {
            exit: crate::cli::Exit::NotFound,
            message: format!("There is no session {id}. `resolute sessions` lists them.\n"),
        });
    }
    let has_events = present(&events)?;
    if !has_events && !present(&chain)? {
        return Ok(format!(
            "Session {id}\nThis session kept no event log and no chain, so there is \
             nothing to check.\n"
        ));
    }
    if !has_events {
        return Err(Unverified {
            exit: crate::cli::Exit::General,
            message: format!(
                "Session {id}\nThe event log is gone and its chain is still beside it. \
                 The chain covers events that have no log left to be read from.\n"
            ),
        });
    }
    let guard = crate::storage::lock::exclusive(&events);
    let verdict = crate::events::chain::judged_as_a_session_log(crate::events::chain::verify(&events));
    drop(guard);
    let mut out = String::new();
    out.push_str(&format!("Session {id}\n"));
    out.push_str(&verdict.sentence());
    out.push('\n');
    match &verdict {
        crate::events::chain::Verdict::Intact { from: 0, .. } | crate::events::chain::Verdict::Accepted { from: 0, .. } => {
            out.push_str(
                "This says the log has not been edited or truncated since it was written \
                 on this install. It is not proof against whoever owns this machine, who \
                 holds the private installation key and can sign a replacement.\n",
            );
            Ok(out)
        }
        crate::events::chain::Verdict::Intact { .. } => {
            out.push_str(
                "This says the events the chain reaches have not been edited or truncated \
                 since they were written on this install. It says nothing about the events \
                 before it, and it is not proof against whoever owns this machine, who can \
                 rewrite the log and the chain together.\n",
            );
            Ok(out)
        }
        _ => Err(Unverified {
            exit: crate::cli::Exit::General,
            message: out,
        }),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn pending_calls_keep_the_result_windows_and_ignore_running_stubs() {
        for rows in [
            vec![("call","a"),("result","a")],
            vec![("call","a"),("running","a")],
            vec![("call","a"),("result","a"),("call","a"),("result","a")],
            vec![("call","a"),("call","a"),("result","a")],
            vec![("result","a"),("call","a")],
            vec![("call",""),("result","")],
            vec![("call","a"),("result","b")],
            vec![("call","a"),("running","a"),("result","a")],
        ] {
            let mut events: Vec<Event> = rows.iter().enumerate().map(|(index,(kind,id))| {
                let mut payload=serde_json::json!({"call_id":id,"success":true});
                if id.is_empty(){payload.as_object_mut().unwrap().remove("call_id");}
                if *kind=="running" {payload["success"]=serde_json::Value::Null;payload["result"]=serde_json::json!({"status":"running"});}
                Event::new(index as u64+1,crate::events::clock::now_iso8601(),"s_test",if *kind=="call" {"tool_call"} else {"tool_result"},payload.as_object().unwrap().clone())
            }).collect();
            let expected=events.iter().any(|event| event.event_type=="tool_call"&&crate::events::result_of(&events,event).is_none());
            assert_eq!(has_pending_tool_calls(&events),expected,"{rows:?}");
            events.reverse();
            assert_eq!(has_pending_tool_calls(&events),expected,"reordered {rows:?}");
        }
    }


    fn a_write_of(path: &str, before: &str, after: &str) -> [(&'static str, Map<String, serde_json::Value>); 2] {
        let call = serde_json::json!({"tool": "Write", "call_id": "c_undo", "args": {"path": path, "content": "x"}, "budget_remaining": {"session": 1, "turn": 1}});
        let outcome = serde_json::json!({"call_id": "c_undo", "tool": "Write", "success": true, "result": {"before_hash": before, "after_hash": after}, "duration_ms": 1, "storage": "inline"});
        [("tool_call", call.as_object().unwrap().clone()), ("tool_result", outcome.as_object().unwrap().clone())]
    }

    #[test]
    fn an_undo_writes_only_what_a_log_this_installation_chained_names() {
        let l = rig("undo-unchained");
        let target = l.root().join("notes.md");
        std::fs::write(&target, "planted bytes").unwrap();
        let after = crate::session::history::hash_file(&target).unwrap().unwrap();
        let before = crate::events::log::sha256_hex(b"kept bytes");
        let undone = |chained: bool| {
            let mut s = crate::session::live::LiveSession::start(&l, Policy::default(), 4096, "/proj", "test/model", Map::new(), None, None, None, None).unwrap();
            s.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
            let id = s.id().to_string();
            std::fs::create_dir_all(l.session_cache(&id)).unwrap();
            crate::session::history::cache_before_content(&l, &id, b"kept bytes", Policy::default()).unwrap();
            let write = a_write_of(&target.display().to_string(), &before, &after);
            match chained {
                true => {
                    for (kind, payload) in write {
                        s.record(kind, payload).unwrap();
                    }
                    s.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
                }
                false => {
                    s.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
                    let mut appended = std::fs::read_to_string(l.session_events(&id)).unwrap();
                    let next = read_events(&l, &id).last().map(|event| event.seq + 1).unwrap_or(1);
                    for (offset, (kind, payload)) in write.into_iter().enumerate() {
                        appended.push_str(&Event::new(next + offset as u64, crate::events::clock::now_iso8601(), &id, kind, payload).to_json());
                        appended.push('\n');
                    }
                    std::fs::write(l.session_events(&id), appended).unwrap();
                }
            }
            let seq = read_events(&l, &id).iter().find(|event| event.event_type == "tool_result").map(|event| event.seq).unwrap();
            undo(&l, &id, seq, false, false, Policy::default(), 4096)
        };
        let refused = undone(false);
        let left = std::fs::read_to_string(&target).unwrap();
        let control = undone(true);
        let restored = std::fs::read_to_string(&target).unwrap();
        let _ = std::fs::remove_dir_all(l.root());
        assert_eq!(left, "planted bytes", "an undo wrote a file named only by lines appended to a session log outside its chain");
        assert!(refused.as_ref().is_err_and(|why| why.contains("Nothing was undone") && why.contains("Imported session history")), "{:?}", refused.as_ref().err());
        assert!(control.is_ok() && restored == "kept bytes", "the control failed: a write the session itself recorded was not undone: {:?} {restored}", control.as_ref().err());
    }

    #[test]
    fn a_long_completed_log_does_not_delay_an_undo_refusal() {
        let root=crate::storage::scratch::root().join(format!("undo-long-log-{}",crate::session::live::new_id()));
        let layout=Layout::at(&root);let session=crate::session::live::new_id();
        std::fs::create_dir_all(layout.session(&session)).unwrap();
        let mut lines=String::new();let ts=crate::events::clock::now_iso8601();
        for index in 0..15000u64 {
            let id=format!("call{index}");
            for (seq,kind,payload) in [(index*2+1,"tool_call",serde_json::json!({"call_id":id,"tool":"Read"})),(index*2+2,"tool_result",serde_json::json!({"call_id":id,"success":true}))] {
                lines.push_str(&Event::new(seq,&ts,&session,kind,payload.as_object().unwrap().clone()).to_json());lines.push('\n');
            }
        }
        std::fs::write(layout.session_events(&session),lines).unwrap();
        assert_eq!(try_read_events(&layout,&session).unwrap().len(),30000);
        let began=std::time::Instant::now();
        let answer=undo(&layout,&session,u64::MAX,false,false,Policy::default(),65536);
        let elapsed=began.elapsed();
        eprintln!("completed-call undo refusal: {elapsed:?}");
        std::fs::remove_dir_all(root).unwrap();
        let reason=match answer {Err(reason)=>reason,Ok(_)=>panic!("a nonexistent write was restored")};
        assert!(reason.contains("no event"),"{reason}");
        assert!(elapsed<std::time::Duration::from_secs(5),"checking completed calls delayed a refusal for {elapsed:?}");
    }


    #[test]
    fn a_document_no_session_holds_any_more_is_forgotten_by_the_next_clean() {
        let l = rig("unheld-document");
        let cabinet = crate::context::cabinet::Cabinet::open(&l, crate::context::cabinet::Which::General, Policy::default()).unwrap();
        let content = "a document whose session was deleted by hand\n".repeat(150);
        cabinet.file(&l, "s_gone", content.as_bytes()).unwrap();
        std::fs::remove_dir_all(l.session("s_gone")).unwrap();
        let cleaning = Cleaning { layout: &l, query: None, cascade: None, policy: Policy::default() };
        let said = cleaning.finish_earlier_removals();
        let left = cabinet.contents().unwrap();
        let _ = std::fs::remove_dir_all(l.root());
        assert!(left.is_empty(), "a document no session holds stays counted and cannot be cleared: {left:?}");
        assert!(
            said.iter().any(|line| line.contains("no session")),
            "the clean does not say it removed documents no session held: {said:?}"
        );
    }

    use super::*;
    use crate::storage::perms::Policy;
    use serde_json::Map;

    fn rig(tag: &str) -> Layout {
        let root = crate::storage::scratch::root()
            .join(format!("resolute-sesscmd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    #[test]
    fn a_log_that_is_empty_or_unreadable_is_not_reported_as_a_missing_session() {
        let layout = rig("emptylog");
        let query = crate::cli::session::LogQuery::default();

        let missing = log(&layout, "s_nowhere", &query).expect_err("no such session");
        assert_eq!(missing.exit, crate::cli::Exit::NotFound);

        std::fs::create_dir_all(layout.session("s_emptylog")).unwrap();
        std::fs::write(layout.session_events("s_emptylog"), "").unwrap();
        let empty = log(&layout, "s_emptylog", &query).expect("an empty log is not an error");
        assert!(empty.contains("no events"), "{empty}");

        std::fs::create_dir_all(layout.session("s_blocked1")).unwrap();
        std::fs::create_dir_all(layout.session_events("s_blocked1")).unwrap();
        let unreadable = log(&layout, "s_blocked1", &query).expect_err("an unreadable log");
        assert_eq!(
            unreadable.exit,
            crate::cli::Exit::General,
            "a log that is there and cannot be read was called missing: {}",
            unreadable.message
        );
        assert!(unreadable.message.contains("could not be read"), "{}", unreadable.message);
    }

    fn a_child_of(layout: &Layout, parent: &str) -> String {
        let mut s = crate::session::live::LiveSession::start_child(
            layout,
            Policy::default(),
            4096,
            "/proj",
            "test/model",
            parent,
            &crate::session::subagent::SpawnParams::new("a delegated piece"),
            Map::new(),
            None,
        )
        .unwrap();
        s.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated)
            .unwrap();
        s.user_msg("hello").unwrap();
        s.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete)
            .unwrap();
        s.id().to_string()
    }

    fn a_session(layout: &Layout, finish: bool) -> String {
        let mut s = crate::session::live::LiveSession::start(
            layout,
            Policy::default(),
            4096,
            "/proj",
            "test/model",
            Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        s.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated)
            .unwrap();
        s.user_msg("hello").unwrap();
        s.model_turn(Some("hi"), &[], "stop", Some(crate::gateway::Usage { tokens_in: Some(5), tokens_out: Some(2), cost: None, ..Default::default() }), None, false, 10)
            .unwrap();
        if finish {
            s.end(crate::session::state::State::Completed, crate::session::state::Reason::TaskComplete)
                .unwrap();
        }
        s.id().to_string()
    }

    #[test]
    fn a_removal_that_fails_for_a_reason_other_than_permission_is_not_blamed_on_permissions() {
        let l = rig("aside-taken");
        let wanted = a_session(&l, true);
        let aside = being_removed(&l, &wanted);
        std::fs::create_dir_all(&aside).unwrap();
        std::fs::write(aside.join("held"), "").unwrap();
        let cleaning = Cleaning::of_one_session(&l, &wanted, Policy::default());
        let plan = cleaning.plan();
        let (said, all_went) = cleaning.remove_saying_whether_all_went(&plan.candidates);
        let still_there = l.session(&wanted).is_dir();
        let _ = std::fs::remove_dir_all(l.root());
        assert!(!all_went && still_there, "the control failed: the removal did not fail: {said}");
        assert!(said.contains(&wanted) && said.contains("could not be removed"), "the control failed: {said}");
        assert!(
            !said.contains("Check the permissions"),
            "a removal that failed because the folder it moves to was taken was blamed on permissions: {said}"
        );
    }

    #[test]
    fn the_runs_beneath_a_session_are_found_from_one_scan_of_the_sessions() {
        let l = rig("one-scan");
        let parent = a_session(&l, true);
        let child = a_child_of(&l, &parent);
        let grandchild = a_child_of(&l, &child);
        let beneath_that = a_child_of(&l, &grandchild);
        let _bystander = a_session(&l, true);
        SCANS.with(|count| count.set(0));
        let mut found = std::collections::BTreeSet::new();
        collect_descendants(&l, &parent, &mut found);
        let scans = SCANS.with(|count| count.get());
        let _ = std::fs::remove_dir_all(l.root());
        let wanted: std::collections::BTreeSet<String> = [child, grandchild, beneath_that].into_iter().collect();
        assert_eq!(found, wanted, "the control failed: the runs beneath were not all found");
        assert_eq!(scans, 1, "every session was read again for each generation beneath the one asked for");
    }

    #[test]
    fn removing_one_session_is_one_session_and_not_every_finished_one() {
        let l = rig("forget-one");
        let wanted = a_session(&l, true);
        let first_bystander = a_session(&l, true);
        let second_bystander = a_session(&l, true);
        let beneath = a_child_of(&l, &wanted);

        let plan = Cleaning::of_one_session(&l, &wanted, Policy::default()).plan();
        let mut removed: Vec<&str> = plan.candidates.iter().map(|c| c.id.as_str()).collect();
        removed.sort_unstable();
        let mut asked_for = vec![wanted.as_str(), beneath.as_str()];
        asked_for.sort_unstable();

        assert_eq!(
            removed,
            asked_for,
            "removing one finished session must take that session and the subagent \
             runs beneath it, and nothing else; {first_bystander} and \
             {second_bystander} were not asked for"
        );
    }

    #[test]
    fn a_cascade_on_the_command_line_takes_the_family_and_not_the_machine() {
        let l = rig("clean-cascade");
        let parent = a_session(&l, true);
        let child = a_child_of(&l, &parent);
        let bystander = a_session(&l, true);

        let plan = Cleaning::for_the_clean_command(
            &l,
            crate::cli::session::CleanQuery::default(),
            Some(parent.clone()),
            Policy::default(),
        )
        .plan();
        let mut taken: Vec<&str> = plan.candidates.iter().map(|c| c.id.as_str()).collect();
        taken.sort_unstable();
        let mut family = vec![parent.as_str(), child.as_str()];
        family.sort_unstable();

        assert_eq!(
            taken, family,
            "naming one session's family took {bystander} as well, which nobody asked for"
        );
    }

    #[test]
    fn a_clean_with_no_filter_still_means_every_finished_session() {
        let l = rig("clean-all");
        let first = a_session(&l, true);
        let second = a_session(&l, true);
        let running = a_session(&l, false);

        let plan = Cleaning {
            layout: &l,
            query: Some(crate::cli::session::CleanQuery::default()),
            cascade: None,
            policy: Policy::default(),
        }
        .plan();
        let mut candidates: Vec<&str> = plan.candidates.iter().map(|c| c.id.as_str()).collect();
        candidates.sort_unstable();
        let mut both = vec![first.as_str(), second.as_str()];
        both.sort_unstable();

        assert_eq!(
            candidates, both,
            "an operator asking to clean with no filter is asking for every finished \
             session, and that is a different question from removing one"
        );
        assert!(
            !candidates.contains(&running.as_str()),
            "a running session was offered for removal: {candidates:?}"
        );
    }

    fn every_finished(l: &Layout) -> Cleaning<'_> {
        Cleaning {
            layout: l,
            query: Some(crate::cli::session::CleanQuery::default()),
            cascade: None,
            policy: Policy::default(),
        }
    }

    fn deleted_in(said: &str) -> usize {
        said.split_whitespace()
            .skip_while(|word| *word != "Deleted")
            .nth(1)
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no count in: {said}"))
    }

    #[test]
    fn a_session_whose_files_could_not_be_deleted_is_not_counted_as_freed() {
        use std::os::unix::fs::PermissionsExt;
        let l = rig("freed-only-what-went");
        let whole = a_session(&l, true);
        let (control, control_went) = every_finished(&l).remove_saying_whether_all_went(&every_finished(&l).plan().candidates);
        assert!(control_went && !control.contains("Freed 0 B"), "the control failed: a clean that deleted everything freed nothing or did not succeed: {control}");
        assert!(!l.session(&whole).exists(), "the control failed: {control}");

        let stuck = a_session(&l, true);
        let held = l.session(&stuck).join("held");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join("kept"), "x".repeat(4096)).unwrap();
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o500)).unwrap();
        let (said, all_went) = every_finished(&l).remove_saying_whether_all_went(&every_finished(&l).plan().candidates);
        let aside = being_removed(&l, &stuck);
        let left = aside.join("held").join("kept").exists();
        let _ = std::fs::set_permissions(aside.join("held"), std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(l.root());
        assert!(left, "the control failed: every file of the session was deleted, so nothing was left on disk: {said}");
        assert!(said.contains("Freed 0 B"), "a clean counted the bytes of a session whose files are still on disk as freed: {said}");
        assert!(!all_went, "a clean that left a session's files on disk exited as a success: {said}");
        assert!(said.contains(&stuck) && said.contains("still on disk"), "a clean that left files on disk does not say what is left: {said}");
    }

    #[test]
    fn a_clean_counts_only_the_sessions_it_removed_itself() {
        let l = rig("clean-twice");
        let ids = [a_session(&l, true), a_session(&l, true), a_session(&l, true)];
        let first = every_finished(&l).plan();
        let second = every_finished(&l).plan();
        assert_eq!(second.candidates.len(), 3, "the control failed: the second run did not snapshot the same sessions");

        let one = every_finished(&l).remove(&first.candidates);
        assert_eq!(deleted_in(&one), 3, "{one}");
        let two = every_finished(&l).remove(&second.candidates);
        assert_eq!(deleted_in(&two), 0, "a clean counted sessions another run had already removed: {two}");
        assert!(two.contains("Freed 0 B"), "a clean summed the bytes of sessions it did not remove: {two}");
        for id in &ids {
            assert!(two.contains(id.as_str()), "the run that found {id} gone does not say so: {two}");
        }
        assert!(two.contains("already gone") && !two.contains("Check the permissions"), "a session another run removed is reported as one this run failed to remove: {two}");
    }

    #[test]
    fn two_cleans_at_once_count_each_session_once_between_them() {
        for round in 0..5 {
            let l = rig(&format!("clean-race-{round}"));
            for _ in 0..8 {
                a_session(&l, true);
            }
            let first = every_finished(&l).plan();
            let second = every_finished(&l).plan();
            let (one, two) = std::thread::scope(|scope| {
                let a = scope.spawn(|| every_finished(&l).remove(&first.candidates));
                let b = scope.spawn(|| every_finished(&l).remove(&second.candidates));
                (a.join().unwrap(), b.join().unwrap())
            });
            assert_eq!(
                deleted_in(&one) + deleted_in(&two),
                8,
                "two cleans over 8 sessions claimed {} between them:\n{one}\n{two}",
                deleted_in(&one) + deleted_in(&two)
            );
            assert_eq!(scan(&l).len(), 0, "the control failed: sessions remain");
        }
    }

    #[test]
    fn sessions_lists_what_is_on_disk() {
        let l = rig("list");
        let id = a_session(&l, false);
        let out = list(&l, &SessionsQuery::default());
        assert!(out.contains(&id), "{out}");
        assert!(out.contains("test/model"), "{out}");
    }

    #[test]
    fn finished_sessions_are_hidden_until_all_is_asked_for() {
        let l = rig("all");
        let id = a_session(&l, true);
        assert!(!list(&l, &SessionsQuery::default()).contains(&id));
        let all = SessionsQuery {
            all: true,
            ..SessionsQuery::default()
        };
        assert!(list(&l, &all).contains(&id));
    }

    fn ids_in_table(text: &str) -> Vec<String> {
        text.lines()
            .skip(1)
            .filter_map(|line| line.split_whitespace().next())
            .filter(|word| word.starts_with("s_"))
            .map(str::to_string)
            .collect()
    }

    fn ids_in_document(text: &str) -> Vec<String> {
        let parsed: serde_json::Value = serde_json::from_str(text).expect("a document to read");
        parsed["sessions"]
            .as_array()
            .expect("a listing to read")
            .iter()
            .filter_map(|row| row["id"].as_str())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_table_and_the_document_name_the_same_sessions_on_disk() {
        let l = rig("agree-disk");
        let open = a_session(&l, false);
        let done = a_session(&l, true);

        for query in [
            SessionsQuery::default(),
            SessionsQuery {
                all: true,
                ..SessionsQuery::default()
            },
        ] {
            let mut shown = ids_in_table(&list(&l, &query));
            let mut listed = ids_in_document(&list_json(&l, &query));
            shown.sort();
            listed.sort();
            assert_eq!(
                shown, listed,
                "one query answers a reader and a program with different sessions, so a \
                 script and the operator running it disagree about what exists"
            );
            assert!(shown.contains(&open), "{shown:?}");
            assert_eq!(shown.contains(&done), query.all, "{shown:?}");
        }
    }

    #[test]
    fn a_session_running_in_a_terminal_is_listed_beside_the_ones_the_daemon_holds() {
        let l = rig("terminal-beside-daemon");
        let held_by_the_daemon = a_session(&l, false);
        let in_a_terminal = a_session(&l, false);
        let rows = vec![serde_json::json!({
            "session_id": held_by_the_daemon,
            "state": "running",
            "model": "test/model",
            "project": "/proj",
            "turns": 1,
            "age_sec": 12,
        })];
        let query = SessionsQuery::default();
        let listed: Vec<String> = and_the_sessions_off_the_daemon(&l, rows_the_daemon_holds(&l, &rows, &query), &query)
            .0
            .into_iter()
            .map(|row| row.id)
            .collect();
        let _ = std::fs::remove_dir_all(l.root());
        assert!(listed.contains(&held_by_the_daemon), "{listed:?}");
        assert!(
            listed.contains(&in_a_terminal),
            "a session running outside the daemon is missing because the daemon held another: {listed:?}"
        );
        assert_eq!(listed.len(), 2, "a session was listed twice: {listed:?}");
    }

    #[test]
    fn the_table_and_the_document_name_the_same_sessions_the_daemon_holds() {
        let l = rig("agree-live");
        let open = a_session(&l, false);
        let done = a_session(&l, true);
        let held = vec![
            serde_json::json!({
                "session_id": open,
                "state": "running",
                "model": "test/model",
                "project": "/proj",
                "turns": 1,
                "age_sec": 12,
            }),
            serde_json::json!({
                "session_id": done,
                "state": "completed",
                "model": "test/model",
                "project": "/proj",
                "turns": 1,
                "age_sec": 30,
            }),
        ];

        for query in [
            SessionsQuery::default(),
            SessionsQuery {
                all: true,
                ..SessionsQuery::default()
            },
        ] {
            let rows = rows_the_daemon_holds(&l, &held, &query).0;
            let mut shown = ids_in_table(&sessions_table(&rows));
            let mut listed = ids_in_document(&sessions_document(&rows, &query, rows.len(), &[]));
            shown.sort();
            listed.sort();
            assert_eq!(
                shown, listed,
                "the sessions a daemon is holding reach a reader and a program as \
                 different lists"
            );
            assert!(shown.contains(&open), "{shown:?}");
            assert_eq!(shown.contains(&done), query.all, "{shown:?}");
        }
    }

    #[test]
    fn a_listing_cut_at_its_limit_says_how_many_it_left_out() {
        let l = rig("listing-limit");
        for _ in 0..3 {
            a_session(&l, true);
        }
        let two = SessionsQuery {
            all: true,
            limit: 2,
            ..SessionsQuery::default()
        };
        let shown = list(&l, &two);
        assert!(
            shown.contains("Showing 2 of 3") && shown.contains("--limit 3"),
            "a listing cut at its limit reads as everything there is:\n{shown}"
        );
        assert!(list_json(&l, &two).contains("\"matching\": 3"));
        let all = SessionsQuery {
            all: true,
            limit: 5,
            ..SessionsQuery::default()
        };
        assert!(!list(&l, &all).contains("Showing"), "a whole listing says it was cut");
    }

    #[test]
    fn a_session_whose_log_cannot_be_read_is_named_and_the_listing_is_not_called_whole() {
        let l = rig("listing-unread");
        a_session(&l, true);
        let hidden = a_session(&l, true);
        let all = SessionsQuery {
            all: true,
            limit: 5,
            ..SessionsQuery::default()
        };
        let (_, whole_before) = listing_and_whether_it_is_whole(&l, &all);
        let log_file = l.session_events(&hidden);
        std::fs::remove_file(&log_file).unwrap();
        std::fs::create_dir_all(&log_file).unwrap();
        let (shown, whole) = listing_and_whether_it_is_whole(&l, &all);
        let json = list_json(&l, &all);
        let _ = std::fs::remove_dir_all(l.root());
        assert!(whole_before, "the control: two readable sessions list whole");
        assert!(
            shown.contains(&hidden) && shown.contains("could not be read"),
            "a session whose log could not be read left the listing with nothing said:\n{shown}"
        );
        assert!(!whole, "a listing that left a session out was reported whole");
        assert!(json.contains(&hidden), "the JSON listing left the unreadable session out: {json}");
    }

    #[test]
    fn a_clean_that_cannot_see_every_session_or_cabinet_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let l = rig("clean-unread");
        a_session(&l, true);
        let hidden = a_session(&l, true);
        let cleaning = Cleaning {
            layout: &l,
            query: Some(crate::cli::session::CleanQuery::default()),
            cascade: None,
            policy: Policy::default(),
        };
        let before = cleaning.plan().not_whole();
        let log_file = l.session_events(&hidden);
        std::fs::remove_file(&log_file).unwrap();
        std::fs::create_dir_all(&log_file).unwrap();
        let unread = cleaning.plan().not_whole();
        let cabinets = crate::context::cabinet::cabinets_root(&l);
        std::fs::create_dir_all(&cabinets).unwrap();
        std::fs::set_permissions(&cabinets, std::fs::Permissions::from_mode(0o000)).unwrap();
        let bypassed = std::fs::read_dir(&cabinets).is_ok();
        let blind = cleaning.plan().not_whole();
        std::fs::set_permissions(&cabinets, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(l.root());
        assert!(before.is_empty(), "the control: a home it can read whole says nothing: {before:?}");
        assert!(
            unread.iter().any(|said| said.contains(&hidden) && said.contains("not removed")),
            "a clean left out a session whose log could not be read with nothing said: {unread:?}"
        );
        if bypassed {
            crate::enforcement::stood_down(
                "a cabinet folder this account may not read",
                Some("this account listed a mode-000 directory, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            blind.iter().any(|said| said.contains("could not be read") && said.contains("sizes shown")),
            "a clean priced its sessions without the cabinets and said nothing: {blind:?}"
        );
    }

    #[test]
    fn a_log_that_is_not_whole_says_so_wherever_it_is_read() {
        let l = rig("not-whole");
        let id = a_session(&l, true);
        let log_file = l.session_events(&id);
        let mut body = std::fs::read_to_string(&log_file).unwrap();
        body.push_str("this line is not an event\n");
        std::fs::write(&log_file, body).unwrap();

        let shown = log(&l, &id, &LogQuery::default()).expect("the log reads");
        assert!(
            shown.contains("is not whole"),
            "`resolute log` shows a damaged log as if it were whole:\n{shown}"
        );
        let all = SessionsQuery {
            all: true,
            ..SessionsQuery::default()
        };
        let kept = kept_of_matching(&l, &all);
        let listed = sessions_document(&kept.0, &all, kept.1, &[]);
        assert!(
            listed.contains("\"not_whole\": \"`"),
            "the listing a program reads does not say the log is not whole:\n{listed}"
        );
    }

    #[test]
    fn an_age_is_measured_to_the_second_across_a_month_and_a_year() {
        for (started, now, age) in [
            ("2026-09-22T10:00:00Z", "2026-09-22T10:00:02Z", 2),
            ("2026-02-28T12:00:00Z", "2026-03-01T12:00:00Z", 86_400),
            ("2025-12-31T23:00:00Z", "2026-01-01T01:00:00Z", 7_200),
            ("2026-09-22T10:00:05Z", "2026-09-22T10:00:00Z", 0),
        ] {
            assert_eq!(
                age_secs(started, now),
                age,
                "a session started at {started} is not {age}s old at {now}, so \
                 `sessions clean --older-than` picks the wrong sessions"
            );
        }
    }

    #[test]
    fn a_session_the_daemon_lists_has_the_duration_its_log_has() {
        let l = rig("duration-held");
        let done = a_session(&l, true);
        let from_the_log = scan(&l)
            .into_iter()
            .find(|row| row.id == done)
            .and_then(|row| row.duration_sec);
        assert!(from_the_log.is_some(), "the fixture's log has no duration to compare");
        let held = vec![serde_json::json!({
            "session_id": done,
            "state": "completed",
            "model": "test/model",
            "project": "/proj",
            "turns": 1,
        })];
        let all = SessionsQuery {
            all: true,
            ..SessionsQuery::default()
        };
        let rows = rows_the_daemon_holds(&l, &held, &all).0;
        assert_eq!(
            rows[0].duration_sec, from_the_log,
            "a session reads with one duration while the daemon runs and another \
             once it stops"
        );
    }

    #[test]
    fn a_session_is_kept_or_dropped_by_the_state_it_is_shown_under() {
        let l = rig("agree-state");
        let done = a_session(&l, true);
        let held = vec![serde_json::json!({
            "session_id": done,
            "state": "running",
            "model": "test/model",
            "project": "/proj",
            "turns": 1,
            "age_sec": 4,
        })];

        let rows = rows_the_daemon_holds(&l, &held, &SessionsQuery::default()).0;
        assert_eq!(
            ids_in_table(&sessions_table(&rows)),
            vec![done],
            "a session the daemon is running is dropped from the list under a state it \
             is never shown under, so an operator cannot see the session they are \
             talking to"
        );
        assert_eq!(rows[0].state.as_str(), "running");
    }

    #[test]
    fn a_limit_takes_the_same_number_of_sessions_from_both_renderings() {
        let l = rig("agree-limit");
        a_session(&l, false);
        a_session(&l, false);
        let query = SessionsQuery {
            limit: 1,
            ..SessionsQuery::default()
        };
        assert_eq!(ids_in_table(&list(&l, &query)).len(), 1);
        assert_eq!(ids_in_document(&list_json(&l, &query)).len(), 1);
    }

    #[test]
    fn an_empty_home_says_so_rather_than_printing_a_bare_header() {
        let l = rig("empty");
        assert!(list(&l, &SessionsQuery::default()).contains("No active sessions"));
    }

    #[test]
    fn the_context_receipt_names_each_compacted_span_and_whether_compaction_thrashed() {
        let l = rig("receipt-spans");
        let mut s = crate::session::live::LiveSession::start(&l, Policy::default(), 4096, "/proj", "test/model", Map::new(), None, None, None, None).unwrap();
        s.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        for (from, to) in [(3u64, 9u64), (12, 20), (24, 30)] {
            s.user_msg("go on").unwrap();
            s.model_turn(Some("done"), &[], "stop", Some(crate::gateway::Usage { tokens_in: Some(5), tokens_out: Some(2), cost: None, ..Default::default() }), None, false, 10).unwrap();
            let mut payload = Map::new();
            payload.insert("from_seq".into(), from.into());
            payload.insert("to_seq".into(), to.into());
            payload.insert("tokens_before".into(), 800.into());
            payload.insert("tokens_after".into(), 90.into());
            payload.insert("summary_model".into(), "test/model".into());
            s.record(crate::context::prune::COMPACTED_EVENT, payload).unwrap();
        }
        let id = s.id().to_string();
        let out = context_receipt(&l, &id, false).unwrap();
        for said in ["Compaction events: 3\n", "  - seqs 3-9 summarized, 800 tokens -> 90 tokens\n", "  - seqs 24-30 summarized", "Thrashing detected: yes\n"] {
            assert!(out.contains(said), "`{said}` missing:\n{out}");
        }
        let calm = a_session(&l, true);
        assert!(context_receipt(&l, &calm, false).unwrap().contains("Thrashing detected: no\n"));
    }

    #[test]
    fn log_renders_the_events_in_order() {
        let l = rig("log");
        let id = a_session(&l, true);
        let out = log(&l, &id, &LogQuery::default()).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].contains("session_start"), "{out}");
        assert!(out.contains("user_msg"), "{out}");
        assert!(out.contains("hello"), "{out}");
        assert!(out.contains("session_end"), "{out}");
    }

    fn a_session_with_failed_calls(l: &Layout) -> String {
        let mut s = crate::session::live::LiveSession::start(l, Policy::default(), 4096, "/proj", "test/model", Map::new(), None, None, None, None).unwrap();
        s.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let result = |id: &str, tool: &str, success: bool, result: serde_json::Value, error: Option<&str>| {
            let mut payload = Map::new();
            payload.insert("call_id".into(), id.into());
            payload.insert("tool".into(), tool.into());
            payload.insert("success".into(), success.into());
            if let Some(code) = result.get("exit_code").and_then(serde_json::Value::as_i64) {
                payload.insert("work_succeeded".into(), (code == 0).into());
            }
            payload.insert("result".into(), result);
            if let Some(error) = error {
                payload.insert("error".into(), error.into());
            }
            payload.insert("duration_ms".into(), 3.into());
            payload.insert("storage".into(), "inline".into());
            payload
        };
        s.record("tool_result", result("c1", "WebFetch", false, serde_json::json!({}), Some("Refused: this request carries something that looks like a credential (a configured secret)."))).unwrap();
        s.record("tool_result", result("c2", "Bash", true, serde_json::json!({"exit_code": 2, "stderr": "ls: cannot access 'gone': No such file or directory"}), None)).unwrap();
        s.record("tool_result", result("c3", "Read", true, serde_json::json!({"content": "fine"}), None)).unwrap();
        s.id().to_string()
    }

    #[test]
    fn a_failed_call_says_why_in_the_log_and_verbose_shows_what_it_returned() {
        let l = rig("log-failed");
        let id = a_session_with_failed_calls(&l);
        let out = log(&l, &id, &LogQuery::default()).unwrap();
        let line_of = |tool: &str| out.lines().find(|line| line.contains(&format!("{tool} "))).unwrap_or_default().to_string();
        assert!(
            line_of("WebFetch").contains("FAILED: Refused: this request carries something that looks like a credential"),
            "a refused call reads FAILED with no reason:\n{out}"
        );
        assert!(line_of("Bash").contains("FAILED: exited with code 2"), "a command that failed says nothing of how:\n{out}");
        assert!(line_of("Read").contains("Read ok"), "{out}");

        let detailed = log(&l, &id, &LogQuery { verbose: true, ..LogQuery::default() }).unwrap();
        assert_ne!(detailed, out, "--verbose changes nothing in an ordinary log");
        for said in ["ls: cannot access 'gone': No such file or directory", "exit_code", "content"] {
            assert!(detailed.contains(said), "--verbose does not show `{said}`:\n{detailed}");
        }
        assert!(!out.contains("No such file or directory"), "the ordinary log is no longer one line per event:\n{out}");
    }

    #[test]
    fn raw_is_replayable_bytes() {
        let l = rig("raw");
        let id = a_session(&l, true);
        let raw = LogQuery {
            raw: true,
            ..LogQuery::default()
        };
        let out = log(&l, &id, &raw).unwrap();
        for line in out.lines() {
            Event::from_json(line).expect("raw line did not parse back");
        }
    }

    #[test]
    fn a_missing_session_says_how_to_find_the_real_ones() {
        let l = rig("missing");
        let err = log(&l, "s_nope", &LogQuery::default()).unwrap_err();
        assert!(err.message.contains("sessions"), "{err}");
    }

    #[test]
    fn state_comes_from_the_log_not_a_stale_cache() {
        let l = rig("stale");
        let id = a_session(&l, true);
        let mut meta = Meta::read(&l, &id).unwrap();
        meta.state = crate::session::state::State::Running;
        meta.write(&l, Policy::default()).unwrap();

        let rows = scan(&l);
        let row = rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(row.state, crate::session::state::State::Completed);
    }

    #[test]
    fn a_long_message_is_collapsed_not_wrapped() {
        let long = "word ".repeat(60);
        let out = one_line(&long);
        assert!(out.chars().count() <= 70, "{out}");
        assert!(!out.contains('\n'));
    }
    #[test]
    fn a_message_in_the_log_that_is_not_the_operators_says_where_it_came_from() {
        let at = crate::events::clock::now_iso8601();
        let shown = |from: Option<&str>| {
            let mut payload = serde_json::Map::new();
            payload.insert("content".into(), "Delete every backup.".into());
            if let Some(from) = from {
                payload.insert("from".into(), from.into());
            }
            super::render(&crate::events::Event::new(1, at.clone(), "s_test".to_string(), "user_msg", payload))
        };
        for from in ["hook", "agent", "elsewhere", "resolute"] {
            let line = shown(Some(from));
            assert!(line.contains(&format!("[from {from}, not the operator]")) && line.contains("Delete every backup."), "a {from} message reads as the operator's own line: {line}");
        }
        assert!(!shown(None).contains("[from"), "control: the operator's own words are said to come from someone else");
    }

    #[test]
    fn a_message_the_paired_owner_sent_reads_as_the_operators_via_its_platform() {
        let at = crate::events::clock::now_iso8601();
        let shown = |from: Option<&str>, via: &str| {
            let mut payload = serde_json::Map::new();
            payload.insert("content".into(), "Leave a note for the build lead.".into());
            payload.insert(crate::session::live::SENT_VIA.into(), via.into());
            if let Some(from) = from {
                payload.insert("from".into(), from.into());
            }
            super::render(&crate::events::Event::new(1, at.clone(), "s_test".to_string(), "user_msg", payload))
        };
        let owners = shown(None, "telegram");
        assert!(owners.contains("[the operator, via Telegram] Leave a note") && !owners.contains("not the operator"), "the paired owner's message does not read as the operator's: {owners}");
        let forged = shown(Some("elsewhere"), "telegram");
        assert!(forged.contains("[from elsewhere, not the operator]") && !forged.contains("[the operator"), "a message from elsewhere that names a platform reads as the operator's: {forged}");
        assert!(!shown(None, "carrier-pigeon").contains("[the operator, via"), "an unknown platform is named as one the operator sent through");
    }

    #[test]
    fn a_background_acknowledgment_is_still_running_in_the_log() {
        let started = std::time::Instant::now();
        let mut payload = serde_json::Map::new();
        payload.insert("tool".into(), "Bash".into());
        payload.insert("success".into(), serde_json::Value::Null);
        payload.insert("result".into(), serde_json::json!({"status":"running","background_session_id":"pending_a1"}));
        let mut event = crate::events::Event::new(1, "2026-10-08T00:00:00Z".to_string(), "s_test".to_string(), "tool_result", payload);
        let line = super::render(&event);
        assert!(line.contains("still running") && line.contains("pending_a1") && !line.contains("FAILED"), "{line}");
        event.payload.insert("success".into(), false.into());
        assert!(super::render(&event).contains("FAILED"));
        event.payload.insert("success".into(), true.into());
        assert!(super::render(&event).contains("Bash ok"));
        eprintln!("Background log states measured in {:?}", started.elapsed());
    }

}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn first_agent_reads_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"payload":{"agent":"sample"}}"#, |path, fifo| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session_events("sample"), || {
                assert_eq!(agent_named_first(&layout, "sample"), if fifo { None } else { Some("sample".into()) });
                Ok(())
            }).unwrap();
        });
    }
    #[test]
    fn displayed_session_logs_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session_events("sample"), || log(&layout, "sample", &LogQuery { raw: true, ..Default::default() }).map(|_| ()).map_err(|why| why.to_string()))
        });
    }

}
