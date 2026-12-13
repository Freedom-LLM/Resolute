use std::collections::HashSet;
use std::path::Path;

use serde_json::{Map, Value};

use super::team::{TaskAssignment, TaskCompletion, TaskState};
use crate::storage::atomic;
use crate::storage::perms::{Class, Policy};

pub const INDEX_FILE: &str = "tasks.jsonl";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
    Urgent,
}

impl Priority {
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
            Priority::Urgent => "urgent",
        }
    }

    pub fn parse(raw: &str) -> Option<Priority> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Priority::Low),
            "normal" => Some(Priority::Normal),
            "high" => Some(Priority::High),
            "urgent" => Some(Priority::Urgent),
            _ => None,
        }
    }

    pub fn rank(self) -> i64 {
        match self {
            Priority::Low => -1,
            Priority::Normal => 0,
            Priority::High => super::scheduler::URGENT_PRIORITY,
            Priority::Urgent => super::scheduler::URGENT_PRIORITY + 1,
        }
    }

    pub fn from_rank(rank: i64) -> Priority {
        match rank {
            r if r >= Priority::Urgent.rank() => Priority::Urgent,
            r if r >= Priority::High.rank() => Priority::High,
            r if r < Priority::Normal.rank() => Priority::Low,
            _ => Priority::Normal,
        }
    }

    pub const ALL: [Priority; 4] = [
        Priority::Low,
        Priority::Normal,
        Priority::High,
        Priority::Urgent,
    ];
}

pub const DEADLINE_FORMS: &str = "a date, written YYYY-MM-DD, which is due at the end of that \
     day UTC, or a date and time, written YYYY-MM-DDTHH:MM, which is UTC unless it ends in an \
     offset such as +02:00";

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn parse_deadline(raw: &str) -> Result<i64, String> {
    let said = raw.trim();
    let refuse = || format!("`{said}` is not a deadline this reads. Give {DEADLINE_FORMS}.");
    let digits = |text: &str| -> Option<i64> {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
    };
    let date = said.get(..10).ok_or_else(refuse)?;
    let rest = said.get(10..).ok_or_else(refuse)?;
    let mut parts = date.split('-');
    let (Some(year), Some(month), Some(day), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(refuse());
    };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return Err(refuse());
    }
    let (year, month, day) = (
        digits(year).ok_or_else(refuse)?,
        digits(month).ok_or_else(refuse)?,
        digits(day).ok_or_else(refuse)?,
    );
    if !(1..=12).contains(&month) || day < 1 || day > i64::from(days_in_month(year, month as u32)) {
        return Err(refuse());
    }
    let midnight = crate::events::clock::days_from_civil(year, month as u32, day as u32) * 86_400;
    if rest.is_empty() {
        return Ok(midnight + 86_399);
    }
    let rest = rest
        .strip_prefix('T')
        .or_else(|| rest.strip_prefix(' '))
        .ok_or_else(refuse)?;
    let (clock, zone) = match rest.find(['Z', '+', '-']) {
        Some(zone_at) => rest.split_at(zone_at),
        None => (rest, ""),
    };
    let mut fields = clock.split(':');
    let hour = fields.next().filter(|f| f.len() == 2).and_then(digits).ok_or_else(refuse)?;
    let minute = fields.next().filter(|f| f.len() == 2).and_then(digits).ok_or_else(refuse)?;
    let second = match fields.next() {
        None => 0,
        Some(f) => (f.len() == 2).then(|| digits(f)).flatten().ok_or_else(refuse)?,
    };
    if fields.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return Err(refuse());
    }
    let offset = match zone {
        "" | "Z" => 0,
        _ => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (h, m) = zone[1..].split_once(':').ok_or_else(refuse)?;
            let (h, m) = (
                (h.len() == 2).then(|| digits(h)).flatten().ok_or_else(refuse)?,
                (m.len() == 2).then(|| digits(m)).flatten().ok_or_else(refuse)?,
            );
            if h > 14 || m > 59 {
                return Err(refuse());
            }
            sign * (h * 3600 + m * 60)
        }
    };
    Ok(midnight + hour * 3600 + minute * 60 + second - offset)
}

pub fn new_task_id(taken: &HashSet<String>) -> Result<String, String> {
    let already: Vec<String> = taken.iter().cloned().collect();
    super::orchestration::allocate_task_id(std::iter::repeat_with(random_u32).take(64), &already)
        .ok_or_else(|| "could not generate an unused task id in 64 attempts".to_string())
}

fn random_u32() -> u32 {
    let bytes = crate::session::live::entropy();
    u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRecord {
    pub task_id: String,
    pub assigner: String,
    pub assignee: String,
    pub description: String,
    pub priority: Priority,
    pub deadline: Option<i64>,
    pub assigned_ts: String,
    pub completed_ts: Option<String>,
    pub success: Option<bool>,
    pub result: Option<String>,
    pub results_after_cancel: Vec<Value>,
    pub team: Option<String>,
    pub expired: bool,
    pub assigner_session: Option<String>,
    pub assignee_session: Option<String>,
}

impl TaskRecord {
    pub fn assigned(
        assignment: &TaskAssignment,
        team: Option<&str>,
        assigned_ts: &str,
    ) -> TaskRecord {
        TaskRecord {
            task_id: assignment.task_id.clone(),
            assigner: assignment.assigner.clone(),
            assignee: assignment.assignee.clone(),
            description: assignment.description.clone(),
            priority: Priority::from_rank(assignment.priority),
            deadline: assignment
                .deadline
                .as_deref()
                .and_then(|said| parse_deadline(said).ok()),
            assigned_ts: assigned_ts.to_string(),
            completed_ts: None,
            success: None,
            result: None,
            results_after_cancel: Vec::new(),
            team: team.map(str::to_string),
            expired: false,
            assigner_session: None,
            assignee_session: None,
        }
    }

    pub fn complete(&mut self, completion: &TaskCompletion, completed_ts: &str) {
        if self.success == Some(false) && self.result.as_deref() == Some("canceled by operator") {
            if completion.success || completion.result != "canceled by operator" {
                let result = serde_json::json!({"completed_ts": completed_ts, "agent": completion.agent, "success": completion.success, "result": completion.result});
                if !self.results_after_cancel.contains(&result) { self.results_after_cancel.push(result); }
            }
            return;
        }
        self.completed_ts = Some(completed_ts.to_string());
        self.success = Some(completion.success);
        self.result = Some(completion.result.clone());
        self.expired = false;
    }

    pub fn state(&self, now: &str) -> TaskState {
        let completion = self.success.map(|success| TaskCompletion {
            task_id: self.task_id.clone(),
            agent: self.assignee.clone(),
            success,
            result: self.result.clone().unwrap_or_default(),
        });
        super::team::task_state(completion.as_ref(), self.deadline_passed(now))
    }

    pub fn deadline_passed(&self, now: &str) -> bool {
        match (self.deadline, crate::events::clock::epoch_from_iso8601(now)) {
            (Some(deadline), Some(now)) => now > deadline,
            _ => false,
        }
    }

    pub fn to_json(&self) -> String {
        let mut map = Map::new();
        map.insert("task_id".into(), Value::from(self.task_id.clone()));
        map.insert("assigner".into(), Value::from(self.assigner.clone()));
        map.insert("assignee".into(), Value::from(self.assignee.clone()));
        map.insert("description".into(), Value::from(self.description.clone()));
        map.insert("priority".into(), Value::from(self.priority.as_str()));
        map.insert(
            "deadline".into(),
            self.deadline.map(Value::from).unwrap_or(Value::Null),
        );
        map.insert("assigned_ts".into(), Value::from(self.assigned_ts.clone()));
        map.insert("completed_ts".into(), opt(self.completed_ts.clone()));
        map.insert(
            "success".into(),
            self.success.map(Value::from).unwrap_or(Value::Null),
        );
        map.insert("result".into(), opt(self.result.clone()));
        map.insert("results_after_cancel".into(), Value::Array(self.results_after_cancel.clone()));
        map.insert("team".into(), opt(self.team.clone()));
        map.insert("expired".into(), Value::from(self.expired));
        map.insert(
            "assigner_session".into(),
            opt(self.assigner_session.clone()),
        );
        map.insert(
            "assignee_session".into(),
            opt(self.assignee_session.clone()),
        );
        Value::Object(map).to_string()
    }

    pub fn from_json(line: &str) -> Option<TaskRecord> {
        let value: Value = serde_json::from_str(line).ok()?;
        let map = value.as_object()?;
        let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_string);
        Some(TaskRecord {
            task_id: text("task_id")?,
            assigner: text("assigner")?,
            assignee: text("assignee")?,
            description: text("description").unwrap_or_default(),
            priority: match map.get("priority") {
                None | Some(Value::Null) => Priority::Normal,
                Some(Value::String(raw)) => Priority::parse(raw)?,
                Some(_) => return None,
            },
            deadline: match map.get("deadline") {
                None | Some(Value::Null) => None,
                Some(Value::Number(at)) => Some(at.as_i64()?),
                Some(_) => return None,
            },
            assigned_ts: text("assigned_ts").unwrap_or_default(),
            completed_ts: text("completed_ts"),
            success: map.get("success").and_then(Value::as_bool),
            result: text("result"),
            results_after_cancel: map.get("results_after_cancel").and_then(Value::as_array).cloned().unwrap_or_default(),
            team: text("team"),
            expired: map
                .get("expired")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            assigner_session: text("assigner_session"),
            assignee_session: text("assignee_session"),
        })
    }
}

fn opt(value: Option<String>) -> Value {
    value.map(Value::from).unwrap_or(Value::Null)
}

pub struct Reading {
    pub records: Vec<TaskRecord>,
    pub unread: Vec<String>,
}

impl Reading {
    pub fn every_line_read(&self) -> bool {
        self.unread.is_empty()
    }
}

pub fn read_for_query(index: &Path) -> std::io::Result<Reading> {
    let read = atomic::read_record_lines(index)?;
    let mut records = Vec::with_capacity(read.lines.len());
    let mut unread = Vec::new();
    for (at, line) in read.lines.iter().enumerate() {
        match TaskRecord::from_json(line) {
            Some(record) => records.push(record),
            None => unread.push(format!("line {} is not a task record", at + 1)),
        }
    }
    if read.torn_tail {
        unread.push(format!(
            "line {} ends mid-line, so its record cannot be read whole",
            read.lines.len() + 1
        ));
    }
    Ok(Reading { records, unread })
}

pub fn try_load(index: &Path) -> std::io::Result<Vec<TaskRecord>> {
    let read = atomic::read_record_lines(index)?;
    if read.torn_tail {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!(
            "{path} ends mid-line, so its last record cannot be read whole; repair or \
             remove it, then run the command again. Removing it discards what only the \
             index holds - the session each task was worked in, and any completion its \
             own log never received.",
            path = index.display()
        )));
    }
    let mut out = Vec::with_capacity(read.lines.len());
    for (at, line) in read.lines.iter().enumerate() {
        match TaskRecord::from_json(line) {
            Some(record) => out.push(record),
            None => {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!(
                    "{path} line {line} is not a task record; repair or remove it, then \
                     run the command again. Removing it discards what only the index \
                     holds - the session each task was worked in, and any completion its \
                     own log never received.",
                    path = index.display(),
                    line = at + 1
                )));
            }
        }
    }
    Ok(out)
}

pub fn try_ids(index: &Path) -> std::io::Result<HashSet<String>> {
    Ok(try_load(index)?
        .into_iter()
        .map(|record| record.task_id)
        .collect())
}

pub fn hold_index(index: &Path) -> std::io::Result<crate::storage::lock::Guard> {
    if let Some(parent) = index.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let held = crate::storage::lock::exclusive(index);
    if !held.was_taken() {
        return Err(std::io::Error::new(
            held.refused_kind(),
            format!(
                "{} could not be opened or claimed for an assignment. Marking a task \
                 complete reads every record and writes them all back, so an assignment \
                 appended beside it is overwritten and the task is never seen. Nothing was \
                 written.",
                index.display()
            ),
        ));
    }
    repair_tail(index)?;
    Ok(held)
}

pub fn record_assigned_held(index: &Path, record: &TaskRecord, policy: Policy) -> std::io::Result<()> {
    repair_tail(index)?;
    let line = record.to_json();
    let _kept_free = crate::sandbox::disk::reserve_write(index, line.len() as u64 + 1, None)?;
    atomic::append_record_line(index, &line, policy)
}

pub fn record_completed(
    index: &Path,
    completion: &TaskCompletion,
    completed_ts: &str,
    policy: Policy,
) -> std::io::Result<bool> {
    let held = crate::storage::lock::exclusive(index);
    if !held.was_taken() {
        return Err(std::io::Error::new(
            held.refused_kind(),
            format!(
                "{} could not be opened or claimed while task `{}` was marked complete. This \
             reads every task, marks one and writes them all back, and nothing would hold \
             a second completion off, so one of the two would be dropped and its task \
             would read as still open. The task index was not updated.",
                index.display(),
                completion.task_id
            ),
        ));
    }
    repair_tail(index)?;
    let mut records = try_load(index)?;
    let Some(found) = records
        .iter_mut()
        .find(|record| record.task_id == completion.task_id)
    else {
        return Ok(false);
    };
    found.complete(completion, completed_ts);
    write_all(index, &records, policy)?;
    Ok(true)
}

pub fn record_assignee_session(
    index: &Path,
    task_id: &str,
    session: &str,
    policy: Policy,
) -> std::io::Result<bool> {
    let held = crate::storage::lock::exclusive(index);
    if !held.was_taken() {
        return Err(std::io::Error::new(
            held.refused_kind(),
            format!(
                "{index} could not be opened or claimed while the session `{session}` that \
             worked task `{task_id}` was written to it. This reads every task, marks one and \
             writes them all back, so an assignment or a completion appended beside it is \
             overwritten and its task is never seen. The task index was not updated.",
                index = index.display()
            ),
        ));
    }
    repair_tail(index)?;
    let mut records = try_load(index)?;
    let Some(found) = records.iter_mut().find(|record| record.task_id == task_id) else {
        return Ok(false);
    };
    found.assignee_session = Some(session.to_string());
    write_all(index, &records, policy)?;
    Ok(true)
}

pub fn close_for_uninstalled_agent(index: &Path, agent: &str, policy: Policy) -> std::io::Result<usize> {
    let _held = hold_index(index)?;
    repair_tail(index)?;
    let mut records = try_load(index)?;
    let now = crate::events::clock::now_iso8601();
    let mut closed = 0;
    for record in &mut records {
        if record.assignee == agent && record.completed_ts.is_none() {
            record.complete(&TaskCompletion {
                task_id: record.task_id.clone(),
                agent: agent.to_string(),
                success: false,
                result: "The assigned agent was uninstalled; this task was closed without completion.".to_string(),
            }, &now);
            closed += 1;
        }
    }
    if closed != 0 { write_all(index, &records, policy)?; }
    Ok(closed)
}

pub fn sweep_expired(index: &Path, now: &str, policy: Policy) -> std::io::Result<Vec<String>> {
    let held = crate::storage::lock::exclusive(index);
    if !held.was_taken() {
        return Err(std::io::Error::new(
            held.refused_kind(),
            format!(
                "{} could not be opened or claimed while tasks past their deadline were marked. \
             This reads every task, marks the ones past their deadline and writes them all \
             back, so an assignment or a completion appended beside it is overwritten and its \
             task is never seen. No task was marked.",
                index.display()
            ),
        ));
    }
    repair_tail(index)?;
    let mut records = try_load(index)?;
    let mut marked = Vec::new();
    for record in &mut records {
        if record.completed_ts.is_none() && record.deadline_passed(now) && !record.expired {
            record.expired = true;
            marked.push(record.task_id.clone());
        }
    }
    if !marked.is_empty() {
        write_all(index, &records, policy)?;
    }
    Ok(marked)
}

pub fn pending_wakes(
    index: &Path,
    agent: &str,
    now: &str,
) -> std::io::Result<Vec<super::scheduler::Pending>> {
    let reading = read_for_query(index)?;
    report_unread(index, &reading);
    Ok(reading.records
        .into_iter()
        .filter(|record| record.assignee == agent)
        .filter(|record| record.state(now) == TaskState::Assigned)
        .map(|record| super::scheduler::Pending {
            wake: super::schedule::Wake::TaskAssigned { by: record.assigner.clone(), depth: 0 },
            priority: record.priority.rank(),
            timestamp_ms: crate::events::clock::epoch_from_iso8601(&record.assigned_ts)
                .unwrap_or_default()
                .saturating_mul(1000) as u64,
        })
        .collect())
}

fn repair_tail(index: &Path) -> std::io::Result<()> {
    if let atomic::TornTail::Cut { bytes, not_kept } = atomic::cut_a_torn_tail(index)? {
        crate::output::tell_whoever_acted(&format!("warning: {} ended mid-line; {bytes} trailing bytes were removed before writing. {}", index.display(), match not_kept {
            Some(why) => format!("The fragment could not be kept: {why}."),
            None => format!("The fragment is kept in {}.", atomic::torn_tail_path(index).display()),
        }));
    }
    Ok(())
}

fn report_unread(index: &Path, reading: &Reading) {
    for why in &reading.unread {
        crate::output::tell_whoever_acted(&format!("warning: {}: {why}; only readable task records were used. Run `resolute doctor --fix` to rebuild the index.", index.display()));
    }
}

fn preserve_unread(index: &Path, policy: Policy) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut source = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(index)?;
    let parent = index.parent().unwrap_or_else(|| Path::new("."));
    let saved = index.with_file_name(format!("{}.unread-{}-{}", index.file_name().unwrap_or_default().to_string_lossy(), std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let temporary = atomic::write_temp_from(parent, &saved, &mut source, policy, Class::Data)?;
    let linked = std::fs::hard_link(&temporary, &saved);
    let _ = std::fs::remove_file(&temporary);
    linked?;
    std::fs::File::open(parent)?.sync_all()?;
    crate::output::tell_whoever_acted(&format!("warning: the task index containing unreadable lines was kept in {} before rebuilding.", saved.display()));
    Ok(())
}

fn write_all(index: &Path, records: &[TaskRecord], policy: Policy) -> std::io::Result<()> {
    let mut body = String::new();
    for record in records {
        body.push_str(&record.to_json());
        body.push('\n');
    }
    if let Some(parent) = index.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic::record_file_size(index, body.len() as u64, "replaced")?;
    let grows = std::fs::metadata(index).map_or(true, |held| body.len() as u64 > held.len());
    let _kept_free = match grows {
        true => Some(crate::sandbox::disk::reserve_write(index, body.len() as u64, None)?),
        false => None,
    };
    atomic::write_replace(index, body.as_bytes(), policy, Class::Data)
}

pub fn rebuild(
    index: &Path,
    events: &[crate::events::Event],
    team_of: impl Fn(&str) -> Option<String>,
    policy: Policy,
) -> std::io::Result<usize> {
    let held = crate::storage::lock::exclusive(index);
    if !held.was_taken() {
        return Err(std::io::Error::new(
            held.refused_kind(),
            format!(
                "{} could not be opened or claimed while the task index was rebuilt. A rebuild \
             reads every session log and writes the whole index back, so an assignment or a \
             completion appended beside it is overwritten and its task is never seen. The \
             index was not rewritten.",
                index.display()
            ),
        ));
    }
    repair_tail(index)?;
    let reading = read_for_query(index)?;
    if !reading.every_line_read() {
        preserve_unread(index, policy)?;
        report_unread(index, &reading);
    }
    let records = derived(events, team_of, &reading.records);
    let count = records.len();
    write_all(index, &records, policy)?;
    Ok(count)
}

pub fn derived(
    events: &[crate::events::Event],
    team_of: impl Fn(&str) -> Option<String>,
    carried: &[TaskRecord],
) -> Vec<TaskRecord> {
    let field = |event: &crate::events::Event, key: &str| {
        event
            .payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
    };

    let mut records: Vec<TaskRecord> = Vec::new();
    for event in events
        .iter()
        .filter(|event| event.event_type == super::team::TASK_ASSIGNED_EVENT)
    {
        let Some(task_id) = field(event, "task_id") else {
            continue;
        };
        if records.iter().any(|record| record.task_id == task_id) {
            continue;
        }
        let assignee = field(event, "assignee");
        let held = carried.iter().find(|record| record.task_id == task_id);
        let mut record = held.cloned().unwrap_or_else(|| TaskRecord {
            task_id: task_id.clone(),
            assigner: String::new(),
            assignee: String::new(),
            description: String::new(),
            priority: Priority::Normal,
            deadline: None,
            assigned_ts: event.ts.clone(),
            completed_ts: None,
            success: None,
            result: None,
            results_after_cancel: Vec::new(),
            team: field(event, "team")
                .or_else(|| team_of(assignee.as_deref().unwrap_or_default())),
            expired: false,
            assigner_session: None,
            assignee_session: None,
        });
        record.task_id = task_id;
        record.assigner = field(event, "assigner").unwrap_or(record.assigner);
        record.assignee = assignee.unwrap_or(record.assignee);
        record.description = field(event, "description").unwrap_or(record.description);
        record.priority = field(event, "priority")
            .and_then(|raw| Priority::parse(&raw))
            .unwrap_or(record.priority);
        record.deadline = field(event, "deadline")
            .and_then(|said| parse_deadline(&said).ok())
            .or(record.deadline);
        record.assigner_session = Some(event.session.clone());
        records.push(record);
    }

    for record in carried {
        if !records.iter().any(|have| have.task_id == record.task_id) {
            records.push(record.clone());
        }
    }

    for event in events
        .iter()
        .filter(|event| event.event_type == super::team::TASK_COMPLETED_EVENT)
    {
        let Some(task_id) = field(event, "task_id") else {
            continue;
        };
        let Some(found) = records.iter_mut().find(|r| r.task_id == task_id) else {
            continue;
        };
        let success = event.payload.get("success").and_then(Value::as_bool);
        let result = field(event, "result");
        let same =
            found.completed_ts.is_some() && found.success == success && found.result == result;
        if !same {
            if found.success == Some(false)
                && found.result.as_deref() == Some("canceled by operator")
                && found.completed_ts.as_ref().is_some_and(|canceled| event.ts < *canceled)
            { continue; }
            if let Some(success) = success {
                found.complete(&TaskCompletion {
                    task_id: task_id.clone(),
                    agent: field(event, "agent").unwrap_or_else(|| found.assignee.clone()),
                    success,
                    result: result.unwrap_or_default(),
                }, &event.ts);
            } else if found.result.as_deref() != Some("canceled by operator") {
                found.completed_ts = Some(event.ts.clone());
                found.success = success;
                found.result = result;
            }
        }
        found.expired = false;
    }

    records
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuilding_a_cancel_keeps_the_late_result_separate() {
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        let completion = |seq, stamp, success, result| event(seq, stamp, "s_worker", super::super::team::TASK_COMPLETED_EVENT, &[
            ("task_id", Value::from(record.task_id.clone())), ("success", Value::from(success)), ("result", Value::from(result))]);
        let events = vec![completion(1, &crate::events::clock::iso8601(1_594_995_120), false, "canceled by operator"), completion(2, &crate::events::clock::iso8601(1_594_995_180), true, "late result")];
        let back = derived(&events, no_teams, &[record]);
        assert_eq!(back[0].success, Some(false), "rebuild overwrote the cancellation");
        let value: Value = serde_json::from_str(&back[0].to_json()).unwrap();
        assert_eq!(value["results_after_cancel"][0]["result"], "late result");
        let again = derived(&events, no_teams, &back);
        assert_eq!(again[0].to_json(), back[0].to_json(), "rebuild duplicated the late result");
    }

    #[test]
    fn a_late_completion_preserves_the_operator_cancel() {
        let index = scratch("late-after-cancel");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).unwrap();
        record_completed(&index, &super::super::team::cancellation(&record.task_id, &record.assignee), &crate::events::clock::iso8601(1_594_995_120), policy).unwrap();
        let late = TaskCompletion { task_id: record.task_id.clone(), agent: record.assignee.clone(), success: true, result: "late worker result".into() };
        record_completed(&index, &late, &crate::events::clock::iso8601(1_594_995_180), policy).unwrap();
        let back = try_load(&index).unwrap();
        assert_eq!(back[0].success, Some(false), "a late worker completion overwrote the operator cancel");
        assert_eq!(back[0].result.as_deref(), Some("canceled by operator"));
        assert_eq!(back[0].completed_ts.as_deref(), Some(crate::events::clock::iso8601(1_594_995_120).as_str()));
        let value: Value = serde_json::from_str(&back[0].to_json()).unwrap();
        assert_eq!(value["results_after_cancel"][0]["result"], "late worker result");
        let earlier_stamped = TaskCompletion { result: "finished before cancel, recorded after cancel".into(), ..late };
        record_completed(&index, &earlier_stamped, &crate::events::clock::iso8601(1_594_995_119), policy).unwrap();
        let back = try_load(&index).unwrap();
        assert_eq!(back[0].success, Some(false));
        assert_eq!(back[0].results_after_cancel.len(), 2, "arrival after cancel was lost because the worker stamped its result earlier");
        std::fs::remove_dir_all(index.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_completion_that_grows_the_task_index_is_not_kept_past_the_disk_reserve() {
        let dir = crate::storage::scratch::root().join(format!("resolute-tasks-reserve-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let index = dir.join("tasks.jsonl");
        let policy = Policy::default();
        for id in ["t-1", "t-2"] {
            record_assigned_held(&index, &TaskRecord::assigned(&assignment(id), None, &crate::events::clock::iso8601(1_599_123_600)), policy).expect("the task is assigned");
        }
        let completion = |id: &str| TaskCompletion { task_id: id.to_string(), agent: "scout".to_string(), success: true, result: "a long answer from the agent ".repeat(64) };
        assert!(record_completed(&index, &completion("t-1"), &crate::events::clock::iso8601(1_599_127_200), policy).expect("the control failed: a completion was refused with space to spare"));
        let held = std::fs::read(&index).unwrap();
        let space = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024));
        let refused = record_completed(&index, &completion("t-2"), &crate::events::clock::iso8601(1_599_127_200), policy).expect_err("a completion grew the task index past the disk reserve").to_string();
        let unassigned = record_assigned_held(&index, &TaskRecord::assigned(&assignment("t-3"), None, &crate::events::clock::iso8601(1_599_123_600)), policy).expect_err("a task was assigned past the disk reserve").to_string();
        drop(space);
        assert!(refused.contains("free space") && unassigned.contains("free space"), "a refusal does not say how to fix it: {refused} / {unassigned}");
        assert_eq!(std::fs::read(&index).unwrap(), held, "a refused completion or assignment changed the task index");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_completion_is_refused_rather_than_dropping_one_arriving_beside_it() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-tasks-unlocked-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let index = dir.join("tasks.jsonl");
        let policy = Policy::default();

        let assigned = TaskRecord::assigned(&assignment("t-1"), None, &crate::events::clock::iso8601(1_599_123_600));
        record_assigned_held(&index, &assigned, policy).expect("the task is assigned");
        assert_eq!(try_load(&index).expect("the index reads").len(), 1);

        let blocked = index.with_file_name("tasks.jsonl.lock");
        let _ = std::fs::remove_file(&blocked);
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&index).was_taken(),
            "the lock was taken anyway, so this measures nothing"
        );

        let completion = TaskCompletion {
            task_id: "t-1".to_string(),
            agent: "scout".to_string(),
            success: true,
            result: "done".to_string(),
        };
        let refused = record_completed(&index, &completion, &crate::events::clock::iso8601(1_599_127_200), policy)
            .expect_err("a completion was written without the lock");
        let said = refused.to_string();
        assert!(said.contains("could not be opened or claimed"), "{said}");
        assert!(
            said.contains("t-1"),
            "the refusal does not name the task: {said}"
        );
        assert!(
            said.contains("The task index was not updated"),
            "the refusal does not say what did not land: {said}"
        );

        let after = try_load(&index).expect("the index reads");
        assert_eq!(after.len(), 1);
        assert!(
            after[0].completed_ts.is_none(),
            "a refused completion was written anyway"
        );

        std::fs::remove_dir_all(&blocked).unwrap();
        assert!(
            record_completed(&index, &completion, &crate::events::clock::iso8601(1_599_127_200), policy)
                .expect("the completion lands once the lock can be held"),
            "the task was not there to complete"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-taskidx-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        at.join(INDEX_FILE)
    }

    fn assignment(id: &str) -> TaskAssignment {
        TaskAssignment {
            task_id: id.to_string(),
            assigner: "operator".to_string(),
            assignee: "scout".to_string(),
            description: "Research competitor pricing".to_string(),
            priority: Priority::High.rank(),
            deadline: Some(crate::events::clock::iso8601(1_595_091_600)),
        }
    }

    #[test]
    fn a_priority_survives_the_round_trip_through_its_rank() {
        for priority in Priority::ALL {
            assert_eq!(Priority::from_rank(priority.rank()), priority);
            assert_eq!(Priority::parse(priority.as_str()), Some(priority));
        }
    }

    #[test]
    fn high_and_urgent_are_the_two_that_wake_an_agent_first() {
        let line = super::super::scheduler::URGENT_PRIORITY;
        assert!(Priority::Urgent.rank() >= line);
        assert!(Priority::High.rank() >= line);
        assert!(Priority::Normal.rank() < line);
        assert!(Priority::Low.rank() < line);
    }

    #[test]
    fn a_task_id_has_the_declared_shape() {
        let id = new_task_id(&HashSet::new()).unwrap();
        assert!(id.starts_with("t_"), "{id}");
        assert_eq!(id.len(), 10, "t_ plus 8 hex: {id}");
        assert!(id[2..].chars().all(|c| c.is_ascii_hexdigit()), "{id}");
    }

    #[test]
    fn a_taken_id_is_never_handed_out_twice() {
        let mut taken: HashSet<String> = HashSet::new();
        let free = new_task_id(&taken).unwrap();
        for _ in 0..200 {
            let id = new_task_id(&taken).unwrap();
            assert!(!taken.contains(&id));
            taken.insert(id);
        }
        assert!(!taken.contains(&free) || taken.len() == 200);
    }

    #[test]
    fn an_assignment_round_trips_through_the_index() {
        let index = scratch("roundtrip");
        let record = TaskRecord::assigned(
            &assignment("t_4a2b3c9d"),
            Some("research"),
            &crate::events::clock::iso8601(1_594_995_090),
        );
        record_assigned_held(&index, &record, Policy::default()).unwrap();

        let back = try_load(&index).expect("the index reads");
        assert_eq!(back.len(), 1);
        assert_eq!(back[0], record);
        assert_eq!(back[0].priority, Priority::High);
        assert_eq!(back[0].team.as_deref(), Some("research"));
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_completion_updates_the_line_rather_than_adding_one() {
        let index = scratch("complete");
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, Policy::default()).unwrap();

        let completion = TaskCompletion {
            task_id: "t_4a2b3c9d".to_string(),
            agent: "scout".to_string(),
            success: true,
            result: "3 pricing models documented".to_string(),
        };
        assert!(
            record_completed(
                &index,
                &completion,
                &crate::events::clock::iso8601(1_594_995_600),
                Policy::default()
            )
            .unwrap()
        );

        let back = try_load(&index).expect("the index reads");
        assert_eq!(
            back.len(),
            1,
            "the completion must not append a second line"
        );
        assert_eq!(back[0].success, Some(true));
        assert_eq!(back[0].state(&crate::events::clock::iso8601(1_594_998_000)), TaskState::Completed);
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_completion_for_an_unknown_task_is_reported_not_invented() {
        let index = scratch("unknown");
        let completion = TaskCompletion {
            task_id: "t_deadbeef".to_string(),
            agent: "scout".to_string(),
            success: true,
            result: "done".to_string(),
        };
        assert!(
            !record_completed(
                &index,
                &completion,
                &crate::events::clock::iso8601(1_594_995_600),
                Policy::default()
            )
            .unwrap()
        );
        assert!(
            try_load(&index).expect("the index reads").is_empty(),
            "nothing may be invented"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_deadline_is_compared_as_a_time_not_as_text() {
        let mut record = TaskRecord::assigned(&assignment("t_1a2b3c4d"), None, "2126-09-29T10:00:00Z");
        record.deadline = Some(parse_deadline("2126-09-30").unwrap());
        assert!(!record.deadline_passed("2126-09-30T08:00:00Z"), "a task due on a date expired on the morning of it");
        assert!(record.deadline_passed("2126-10-01T00:00:00Z"));
        record.deadline = Some(parse_deadline("2126-09-30T17:00:00+02:00").unwrap());
        assert!(record.deadline_passed("2126-09-30T15:00:01Z"), "the offset was ignored");
        assert!(!record.deadline_passed("2126-09-30T15:00:00Z"));
        for refused in ["tomorrow", "2126-9-30", "2126-02-29", "2126-09-30T17", "2126-09-30T17:00+2", "2126-09-30Tnoon"] {
            let why = parse_deadline(refused).expect_err(refused);
            assert!(why.contains(refused) && why.contains("YYYY-MM-DDTHH:MM"), "{why}");
        }
        assert!(parse_deadline("2128-02-29").is_ok(), "a leap day was refused");
        assert_eq!(TaskRecord::from_json(&record.to_json()).unwrap().deadline, record.deadline);
    }

    #[test]
    fn a_deadline_that_passes_expires_the_task_but_a_completion_outvotes_it() {
        let index = scratch("expiry");
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, Policy::default()).unwrap();

        assert!(
            sweep_expired(&index, &crate::events::clock::iso8601(1_595_062_800), Policy::default())
                .unwrap()
                .is_empty()
        );
        let marked = sweep_expired(&index, &crate::events::clock::iso8601(1_595_149_200), Policy::default()).unwrap();
        assert_eq!(marked, vec!["t_4a2b3c9d".to_string()]);
        assert!(
            sweep_expired(&index, &crate::events::clock::iso8601(1_595_152_800), Policy::default())
                .unwrap()
                .is_empty(),
            "an already-expired task must not be reported again"
        );
        assert_eq!(
            try_load(&index).expect("the index reads")[0].state(&crate::events::clock::iso8601(1_595_149_200)),
            TaskState::Expired
        );

        let completion = TaskCompletion {
            task_id: "t_4a2b3c9d".to_string(),
            agent: "scout".to_string(),
            success: true,
            result: "late but done".to_string(),
        };
        record_completed(
            &index,
            &completion,
            &crate::events::clock::iso8601(1_595_160_000),
            Policy::default(),
        )
        .unwrap();
        let back = try_load(&index).expect("the index reads");
        assert!(
            !back[0].expired,
            "the flag must be cleared by the completion"
        );
        assert_eq!(back[0].state(&crate::events::clock::iso8601(1_595_203_200)), TaskState::Completed);
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    fn event(
        seq: u64,
        ts: &str,
        session: &str,
        ty: &str,
        pairs: &[(&str, Value)],
    ) -> crate::events::Event {
        let mut map = Map::new();
        for (key, value) in pairs {
            map.insert((*key).to_string(), value.clone());
        }
        crate::events::Event::new(seq, ts, session, ty, map)
    }

    fn no_teams(_agent: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_rebuild_keeps_every_field_the_session_logs_do_not_state() {
        let index = scratch("carry");
        let policy = Policy::default();
        let mut record = TaskRecord::assigned(
            &assignment("t_4a2b3c9d"),
            Some("research"),
            &crate::events::clock::iso8601(1_594_995_089),
        );
        record.assignee_session = Some("s_bbbbbbbb".to_string());
        record.expired = true;
        record.completed_ts = Some(crate::events::clock::iso8601(1_594_995_599));
        record.success = Some(true);
        record.result = Some("eleven filings".to_string());
        record_assigned_held(&index, &record, policy).expect("the task is assigned");

        let events = vec![event(
            1,
            &crate::events::clock::iso8601(1_594_995_090),
            "s_aaaaaaaa",
            super::super::team::TASK_ASSIGNED_EVENT,
            &[
                ("task_id", Value::from("t_4a2b3c9d")),
                ("assigner", Value::from("operator")),
                ("assignee", Value::from("scout")),
                ("description", Value::from("Read the filings instead")),
                ("priority", Value::from("urgent")),
                ("deadline", Value::from(crate::events::clock::iso8601(1_595_091_600))),
            ],
        )];
        rebuild(&index, &events, no_teams, policy).expect("the index rebuilds");

        let back = try_load(&index).expect("the index reads");
        assert_eq!(back.len(), 1);
        assert_eq!(
            back[0].description, "Read the filings instead",
            "the event states the description and the index kept its own, so the rebuild \
             read nothing from the logs at all"
        );
        assert_eq!(back[0].priority, Priority::Urgent);
        assert_eq!(
            back[0].assignee_session.as_deref(),
            Some("s_bbbbbbbb"),
            "a cancellation writes its completion from the operator's own session, so no \
             event says which session the assignee worked in"
        );
        assert!(
            back[0].expired,
            "the mark says this deadline has already been swept, and clearing it makes the \
             next sweep rewrite the whole index again"
        );
        assert_eq!(
            back[0].completed_ts.as_deref(),
            Some(crate::events::clock::iso8601(1_594_995_599).as_str()),
            "no log holds this completion, so the index is the only record of it"
        );
        assert_eq!(back[0].success, Some(true));
        assert_eq!(back[0].result.as_deref(), Some("eleven filings"));
        assert_eq!(
            back[0].team.as_deref(),
            Some("research"),
            "a team that is no longer installed still names the team the task was done under"
        );
        assert_eq!(
            back[0].assigned_ts, crate::events::clock::iso8601(1_594_995_089),
            "the record and its event are stamped by two clocks, so replacing the \
             record's own stamp with the event's reports drift on a sound index"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_deadline_or_priority_that_does_not_read_is_an_unreadable_line_not_none() {
        let now = crate::events::clock::now_iso8601();
        let today = &now[..10];
        let mut record = TaskRecord::assigned(&assignment("t_5a2b3c9d"), None, &now);
        record.deadline = Some(parse_deadline(today).unwrap());
        let line = record.to_json();
        let control = TaskRecord::from_json(&line).expect("the control failed: a sound line did not read");
        assert_eq!(control.deadline, record.deadline, "the control failed");
        let mut as_said: Value = serde_json::from_str(&line).unwrap();
        as_said["deadline"] = Value::from(today);
        assert!(TaskRecord::from_json(&as_said.to_string()).is_none(), "a text deadline was accepted");

        for (key, value) in [("deadline", Value::from(u64::MAX)), ("deadline", Value::from(true)), ("priority", Value::from("urgentish"))] {
            let mut bent: Value = serde_json::from_str(&line).unwrap();
            bent[key] = value.clone();
            let read = TaskRecord::from_json(&bent.to_string());
            assert!(
                read.is_none(),
                "a {key} of {value} was read as {:?} rather than as a line that does not read",
                read.map(|r| (r.deadline, r.priority))
            );
        }
    }

    #[test]
    fn a_rebuild_preserves_fragments_and_readable_records_before_replacement() {
        let index = scratch("unreadable");
        let policy = Policy::default();
        let mut record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record.assignee_session = Some("s_bbbbbbbb".to_string());
        record_assigned_held(&index, &record, policy).unwrap();
        let whole = std::fs::read_to_string(&index).unwrap();
        std::fs::write(&index, whole.trim_end_matches('\n')).unwrap();
        assert_eq!(rebuild(&index, &[], no_teams, policy).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(atomic::torn_tail_path(&index)).unwrap(), whole);
        let damaged = format!("{whole}this is not a task record\n");
        std::fs::write(&index, &damaged).unwrap();
        assert_eq!(rebuild(&index, &[], no_teams, policy).unwrap(), 1);
        let records = try_load(&index).unwrap();
        assert_eq!(records[0].assignee_session.as_deref(), Some("s_bbbbbbbb"));
        let preserved = std::fs::read_dir(index.parent().unwrap()).unwrap().filter_map(Result::ok).map(|entry| entry.path()).find(|path| path.file_name().unwrap().to_string_lossy().starts_with("tasks.jsonl.unread-")).unwrap();
        assert_eq!(std::fs::read_to_string(preserved).unwrap(), damaged);
        std::fs::remove_dir_all(index.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_completion_reaches_a_task_whose_assignment_log_is_gone() {
        let index = scratch("assignlogcleaned");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");
        assert_eq!(try_load(&index).expect("the index reads")[0].success, None);

        let events = vec![event(
            1,
            &crate::events::clock::iso8601(1_594_995_600),
            "s_bbbbbbbb",
            super::super::team::TASK_COMPLETED_EVENT,
            &[
                ("task_id", Value::from("t_4a2b3c9d")),
                ("success", Value::from(true)),
                ("result", Value::from("eleven filings")),
            ],
        )];
        rebuild(&index, &events, no_teams, policy).expect("the index rebuilds");

        let back = try_load(&index).expect("the index reads");
        assert_eq!(back.len(), 1);
        assert_eq!(
            back[0].success,
            Some(true),
            "an assignment and its completion are written in different sessions, so \
             cleaning the assigner's leaves a completion whose assignment event is gone"
        );
        assert_eq!(back[0].result.as_deref(), Some("eleven filings"));
        assert_eq!(
            back[0].completed_ts.as_deref(),
            Some(crate::events::clock::iso8601(1_594_995_600).as_str())
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_new_task_id_is_drawn_from_a_whole_reading_of_the_index() {
        let index = scratch("idcollision");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");
        assert_eq!(
            try_ids(&index).expect("a sound index answers"),
            HashSet::from(["t_4a2b3c9d".to_string()])
        );

        let good = std::fs::read_to_string(&index).expect("the index is readable");
        std::fs::write(&index, format!("{good}not a task record\n")).unwrap();
        let refused =
            try_ids(&index).expect_err("ids were drawn from a partial reading of the index");
        assert!(
            refused.to_string().contains("is not a task record"),
            "{refused}"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_mutation_that_is_not_a_rebuild_refuses_unreadable_whole_records() {
        let index = scratch("strictreads");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");
        let good = std::fs::read_to_string(&index).expect("the index is readable");
        let body = format!("{good}this line is not a task record\n");
        std::fs::write(&index, &body).unwrap();
        assert_eq!(
            read_for_query(&index)
                .expect("the index opens")
                .records
                .len(),
            1,
            "the lenient read every query uses keeps the good line, which is what makes \
             the refusals below the thing being measured"
        );

        let completion = TaskCompletion {
            task_id: "t_4a2b3c9d".to_string(),
            agent: "scout".to_string(),
            success: true,
            result: "done".to_string(),
        };
        for (what, refused) in [
            (
                "sweep_expired",
                sweep_expired(&index, &crate::events::clock::iso8601(1_595_149_200), policy).err(),
            ),
            (
                "record_completed",
                record_completed(&index, &completion, &crate::events::clock::iso8601(1_594_995_600), policy).err(),
            ),
            (
                "record_assignee_session",
                record_assignee_session(&index, "t_4a2b3c9d", "s_bbbbbbbb", policy).err(),
            ),
        ] {
            let said = refused
                .unwrap_or_else(|| panic!("{what} rewrote an index it could not read whole"));
            assert!(
                said.to_string().contains("is not a task record"),
                "{what}: {said}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(&index).expect("the index is still readable"),
            body,
            "one of them rewrote the file, dropping the line the others refused over"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_team_installed_after_the_task_does_not_restamp_it() {
        let index = scratch("teamlater");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        assert_eq!(record.team, None);
        record_assigned_held(&index, &record, policy).expect("the task is assigned");

        let events = vec![event(
            1,
            &crate::events::clock::iso8601(1_594_995_090),
            "s_aaaaaaaa",
            super::super::team::TASK_ASSIGNED_EVENT,
            &[
                ("task_id", Value::from("t_4a2b3c9d")),
                ("assigner", Value::from("operator")),
                ("assignee", Value::from("scout")),
            ],
        )];
        let joined_later = |agent: &str| (agent == "scout").then(|| "research".to_string());
        rebuild(&index, &events, joined_later, policy).expect("the index rebuilds");

        assert_eq!(
            try_load(&index).expect("the index reads")[0].team,
            None,
            "no event states the team, so installing one afterwards must not stamp a \
             task with a team it was never done under, nor report a sound index as \
             out of step for ever"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_rebuild_keeps_a_task_whose_session_log_is_gone() {
        let index = scratch("cleaned");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");

        rebuild(&index, &[], no_teams, policy).expect("the index rebuilds");

        let back = try_load(&index).expect("the index reads");
        assert_eq!(
            back.len(),
            1,
            "cleaning a session must not delete the last record of the task worked in it"
        );
        assert_eq!(back[0].task_id, "t_4a2b3c9d");
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_rebuild_puts_back_a_completion_the_index_never_received() {
        let index = scratch("recover");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");
        assert_eq!(try_load(&index).expect("the index reads")[0].success, None);

        let events = vec![
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_090),
                "s_aaaaaaaa",
                super::super::team::TASK_ASSIGNED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("assigner", Value::from("operator")),
                    ("assignee", Value::from("scout")),
                ],
            ),
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_600),
                "s_bbbbbbbb",
                super::super::team::TASK_COMPLETED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("success", Value::from(false)),
                    ("result", Value::from("blocked")),
                ],
            ),
        ];
        rebuild(&index, &events, no_teams, policy).expect("the index rebuilds");

        let back = try_load(&index).expect("the index reads");
        assert_eq!(back[0].success, Some(false));
        assert_eq!(back[0].result.as_deref(), Some("blocked"));
        assert_eq!(
            back[0].completed_ts.as_deref(),
            Some(crate::events::clock::iso8601(1_594_995_600).as_str())
        );
        assert_eq!(
            back[0].state(&crate::events::clock::iso8601(1_594_998_000)),
            TaskState::Failed,
            "an index that never received the completion still reads the task as open"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_completion_in_both_the_log_and_the_index_keeps_the_stamp_the_index_holds() {
        let index = scratch("twostamps");
        let policy = Policy::default();
        let mut record =
            TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record.completed_ts = Some(crate::events::clock::iso8601(1_594_995_599));
        record.success = Some(true);
        record.result = Some("eleven filings".to_string());
        record_assigned_held(&index, &record, policy).expect("the task is assigned");

        let events = vec![
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_090),
                "s_aaaaaaaa",
                super::super::team::TASK_ASSIGNED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("assigner", Value::from("operator")),
                    ("assignee", Value::from("scout")),
                ],
            ),
            event(
                2,
                &crate::events::clock::iso8601(1_594_995_600),
                "s_bbbbbbbb",
                super::super::team::TASK_COMPLETED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("success", Value::from(true)),
                    ("result", Value::from("eleven filings")),
                ],
            ),
        ];
        rebuild(&index, &events, no_teams, policy).expect("the index rebuilds");

        assert_eq!(
            try_load(&index).expect("the index reads")[0]
                .completed_ts
                .as_deref(),
            Some(crate::events::clock::iso8601(1_594_995_599).as_str()),
            "the command and the event stamp one completion from two clocks, so taking the \
             event's reports drift on an index that agrees with the log"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn two_completions_in_the_log_are_never_split_across_one_record() {
        let index = scratch("twocompletions");
        let policy = Policy::default();
        let mut record =
            TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record.completed_ts = Some(crate::events::clock::iso8601(1_594_995_599));
        record.success = Some(false);
        record.result = Some("blocked".to_string());
        record_assigned_held(&index, &record, policy).expect("the task is assigned");

        let completed = |seq: u64, ts: &str, success: bool, result: &str| {
            event(
                seq,
                ts,
                "s_bbbbbbbb",
                super::super::team::TASK_COMPLETED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("success", Value::from(success)),
                    ("result", Value::from(result)),
                ],
            )
        };
        let events = vec![
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_090),
                "s_aaaaaaaa",
                super::super::team::TASK_ASSIGNED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("assigner", Value::from("operator")),
                    ("assignee", Value::from("scout")),
                ],
            ),
            completed(2, &crate::events::clock::iso8601(1_594_995_600), false, "blocked"),
            completed(3, &crate::events::clock::iso8601(1_594_996_500), true, "done"),
        ];
        rebuild(&index, &events, no_teams, policy).expect("the index rebuilds");

        let back = try_load(&index).expect("the index reads");
        assert_eq!(back[0].success, Some(true));
        assert_eq!(back[0].result.as_deref(), Some("done"));
        assert_eq!(
            back[0].completed_ts.as_deref(),
            Some(crate::events::clock::iso8601(1_594_996_500).as_str()),
            "one completion's stamp beside another's result is a record that never happened"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn the_session_that_worked_a_task_is_refused_when_the_index_lock_cannot_be_taken() {
        let index = scratch("assigneesession");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");
        assert!(
            record_assignee_session(&index, "t_4a2b3c9d", "s_bbbbbbbb", policy)
                .expect("the session is written")
        );
        assert_eq!(
            try_load(&index).expect("the index reads")[0]
                .assignee_session
                .as_deref(),
            Some("s_bbbbbbbb")
        );
        assert!(
            !record_assignee_session(&index, "t_nosuchid", "s_bbbbbbbb", policy)
                .expect("an unknown task is reported, not invented"),
        );
        let before = std::fs::read_to_string(&index).expect("the index is readable");

        let blocked = index.with_file_name("tasks.jsonl.lock");
        let _ = std::fs::remove_file(&blocked);
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&index).was_taken(),
            "the lock was taken anyway, so this measures nothing"
        );
        let refused = record_assignee_session(&index, "t_4a2b3c9d", "s_cccccccc", policy)
            .expect_err("the whole index was rewritten without the lock");
        assert!(
            refused
                .to_string()
                .contains("could not be opened or claimed"),
            "{refused}"
        );
        assert_eq!(
            std::fs::read_to_string(&index).expect("the index is still readable"),
            before,
            "a refusal that has already rewritten the file is not a refusal"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_rebuild_and_an_expiry_sweep_refuse_when_the_index_lock_cannot_be_taken() {
        let index = scratch("unlocked-rebuild");
        let policy = Policy::default();
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, policy).expect("the task is assigned");
        let before = std::fs::read_to_string(&index).expect("the index is readable");

        let blocked = index.with_file_name("tasks.jsonl.lock");
        let _ = std::fs::remove_file(&blocked);
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&index).was_taken(),
            "the lock was taken anyway, so this measures nothing"
        );

        let refused = rebuild(&index, &[], no_teams, policy)
            .expect_err("the whole index was rewritten without the lock");
        assert!(
            refused
                .to_string()
                .contains("could not be opened or claimed"),
            "{refused}"
        );
        let swept = sweep_expired(&index, &crate::events::clock::iso8601(1_595_116_800), policy)
            .expect_err("tasks were marked past their deadline without the lock");
        assert!(
            swept.to_string().contains("could not be opened or claimed"),
            "{swept}"
        );
        assert_eq!(
            std::fs::read_to_string(&index).expect("the index is still readable"),
            before,
            "a refusal that has already rewritten the file is not a refusal"
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn the_index_rebuilds_from_events_because_it_is_only_a_cache() {
        let index = scratch("rebuild");
        let events = vec![
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_090),
                "s_aaaaaaaa",
                super::super::team::TASK_ASSIGNED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("assigner", Value::from("coo")),
                    ("assignee", Value::from("scout")),
                    ("description", Value::from("Research pricing")),
                    ("priority", Value::from("urgent")),
                ],
            ),
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_600),
                "s_bbbbbbbb",
                super::super::team::TASK_COMPLETED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("success", Value::from(false)),
                    ("result", Value::from("blocked")),
                ],
            ),
        ];
        assert_eq!(
            rebuild(
                &index,
                &events,
                |agent| (agent == "scout").then(|| "research".to_string()),
                Policy::default()
            )
            .unwrap(),
            1
        );

        let back = try_load(&index).expect("the index reads");
        assert_eq!(back[0].priority, Priority::Urgent);
        assert_eq!(back[0].state(&crate::events::clock::iso8601(1_595_030_400)), TaskState::Failed);
        assert_eq!(back[0].assigned_ts, crate::events::clock::iso8601(1_594_995_090));
        assert_eq!(
            back[0].completed_ts.as_deref(),
            Some(crate::events::clock::iso8601(1_594_995_600).as_str())
        );
        assert_eq!(back[0].assigner_session.as_deref(), Some("s_aaaaaaaa"));
        assert_eq!(back[0].assignee_session, None);
        assert_eq!(back[0].team.as_deref(), Some("research"));
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_completion_in_the_same_second_as_its_assignment_still_lands() {
        let index = scratch("sametick");
        let assigned = event(
            1,
            &crate::events::clock::iso8601(1_594_995_090),
            "s_aaaaaaaa",
            super::super::team::TASK_ASSIGNED_EVENT,
            &[
                ("task_id", Value::from("t_4a2b3c9d")),
                ("assigner", Value::from("operator")),
                ("assignee", Value::from("scout")),
                ("description", Value::from("Research pricing")),
                ("priority", Value::from("normal")),
            ],
        );
        let canceled = event(
            1,
            &crate::events::clock::iso8601(1_594_995_090),
            "s_bbbbbbbb",
            super::super::team::TASK_COMPLETED_EVENT,
            &[
                ("task_id", Value::from("t_4a2b3c9d")),
                ("success", Value::from(false)),
                ("result", Value::from("canceled by operator")),
            ],
        );
        for order in [
            vec![assigned.clone(), canceled.clone()],
            vec![canceled, assigned],
        ] {
            assert_eq!(
                rebuild(&index, &order, no_teams, Policy::default()).unwrap(),
                1
            );
            let back = try_load(&index).expect("the index reads");
            assert_eq!(back[0].success, Some(false));
            assert_eq!(back[0].state(&crate::events::clock::iso8601(1_594_998_000)), TaskState::Failed);
        }
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn the_last_completion_for_a_task_is_the_one_that_stands() {
        let index = scratch("lastwins");
        let events = vec![
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_090),
                "s_aaaaaaaa",
                super::super::team::TASK_ASSIGNED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("assigner", Value::from("operator")),
                    ("assignee", Value::from("scout")),
                    ("description", Value::from("Research pricing")),
                    ("priority", Value::from("normal")),
                ],
            ),
            event(
                1,
                &crate::events::clock::iso8601(1_594_995_600),
                "s_bbbbbbbb",
                super::super::team::TASK_COMPLETED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("success", Value::from(false)),
                    ("result", Value::from("blocked")),
                ],
            ),
            event(
                1,
                &crate::events::clock::iso8601(1_594_996_800),
                "s_cccccccc",
                super::super::team::TASK_COMPLETED_EVENT,
                &[
                    ("task_id", Value::from("t_4a2b3c9d")),
                    ("success", Value::from(true)),
                    ("result", Value::from("done on the retry")),
                ],
            ),
        ];
        rebuild(&index, &events, no_teams, Policy::default()).unwrap();
        let back = try_load(&index).expect("the index reads");
        assert_eq!(back[0].success, Some(true));
        assert_eq!(back[0].result.as_deref(), Some("done on the retry"));
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_completion_for_a_task_no_log_assigned_invents_nothing() {
        let index = scratch("orphan");
        let events = vec![event(
            1,
            &crate::events::clock::iso8601(1_594_995_600),
            "s_bbbbbbbb",
            super::super::team::TASK_COMPLETED_EVENT,
            &[
                ("task_id", Value::from("t_deadbeef")),
                ("success", Value::from(true)),
                ("result", Value::from("done")),
            ],
        )];
        assert_eq!(
            rebuild(&index, &events, no_teams, Policy::default()).unwrap(),
            0
        );
        assert!(try_load(&index).expect("the index reads").is_empty());
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn only_outstanding_tasks_wake_an_agent() {
        let index = scratch("wakes");
        let mut open =
            TaskRecord::assigned(&assignment("t_00000001"), None, &crate::events::clock::iso8601(1_594_995_090));
        open.deadline = None;
        record_assigned_held(&index, &open, Policy::default()).unwrap();

        let mut theirs = open.clone();
        theirs.task_id = "t_00000002".into();
        theirs.assignee = "writer".into();
        record_assigned_held(&index, &theirs, Policy::default()).unwrap();

        let mut done = open.clone();
        done.task_id = "t_00000003".into();
        record_assigned_held(&index, &done, Policy::default()).unwrap();
        let completion = TaskCompletion {
            task_id: "t_00000003".to_string(),
            agent: "scout".to_string(),
            success: true,
            result: "done".to_string(),
        };
        record_completed(
            &index,
            &completion,
            &crate::events::clock::iso8601(1_594_998_000),
            Policy::default(),
        )
        .unwrap();

        let wakes =
            pending_wakes(&index, "scout", &crate::events::clock::iso8601(1_595_001_600)).expect("the index reads");
        assert_eq!(wakes.len(), 1, "only the one outstanding task for scout");
        assert_eq!(wakes[0].priority, Priority::High.rank());
        assert!(
            wakes[0].urgent(),
            "a wake takes high and urgent first, so high must clear the line"
        );
        assert!(
            matches!(&wakes[0].wake, super::super::schedule::Wake::TaskAssigned { by, .. } if by == "operator")
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_wake_timestamp_is_in_the_milliseconds_the_scheduler_batches_on() {
        let index = scratch("units");
        let mut record =
            TaskRecord::assigned(&assignment("t_00000001"), None, &crate::events::clock::iso8601(1_594_995_090));
        record.deadline = None;
        record_assigned_held(&index, &record, Policy::default()).unwrap();

        let wakes =
            pending_wakes(&index, "scout", &crate::events::clock::iso8601(1_595_001_600)).expect("the index reads");
        let seconds = 1_594_995_090;
        assert_eq!(wakes[0].timestamp_ms, seconds as u64 * 1000);
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn an_expired_task_stops_waking_the_agent() {
        let index = scratch("expiredwake");
        let record = TaskRecord::assigned(&assignment("t_00000001"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, Policy::default()).unwrap();
        assert_eq!(
            pending_wakes(&index, "scout", &crate::events::clock::iso8601(1_595_062_800))
                .expect("the index reads")
                .len(),
            1
        );
        assert!(
            pending_wakes(&index, "scout", &crate::events::clock::iso8601(1_595_149_200))
                .expect("the index reads")
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    #[test]
    fn a_torn_line_does_not_stop_the_index_answering() {
        let index = scratch("torn");
        let record = TaskRecord::assigned(&assignment("t_4a2b3c9d"), None, &crate::events::clock::iso8601(1_594_995_090));
        record_assigned_held(&index, &record, Policy::default()).unwrap();
        std::fs::write(&index, format!("{}\n{{not json\n", record.to_json())).unwrap();
        let reading = read_for_query(&index).expect("the index opens");
        assert_eq!(reading.records.len(), 1);
        assert!(
            !reading.every_line_read(),
            "the line that did not read was dropped in silence, which is the answer \
             being wrong rather than partial"
        );
        assert_eq!(
            reading.unread,
            vec!["line 2 is not a task record".to_string()]
        );
        let _ = std::fs::remove_dir_all(index.parent().unwrap());
    }

    fn assigned_under_the_lock(index: &Path, record: &TaskRecord, policy: Policy) -> std::io::Result<()> {
        let _held = hold_index(index)?;
        record_assigned_held(index, record, policy)
    }

    #[test]
    fn a_completion_and_an_assignment_at_once_keep_both() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-taskrace-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let index = dir.join("tasks.jsonl");

        assigned_under_the_lock(
            &index,
            &TaskRecord::assigned(&assignment("t_0001"), None, &crate::events::clock::iso8601(1_597_622_400)),
            Policy::default(),
        )
        .unwrap();

        let mut threads = Vec::new();
        for n in 1..=8 {
            let index = index.clone();
            threads.push(std::thread::spawn(move || {
                assigned_under_the_lock(
                    &index,
                    &TaskRecord::assigned(
                        &assignment(&format!("t_1{n:03}")),
                        None,
                        &crate::events::clock::iso8601(1_597_622_400),
                    ),
                    Policy::default(),
                )
                .unwrap();
            }));
        }
        {
            let index = index.clone();
            threads.push(std::thread::spawn(move || {
                let completion = TaskCompletion {
                    task_id: "t_0001".into(),
                    agent: "scout".into(),
                    success: true,
                    result: "done".into(),
                };
                let _ = record_completed(
                    &index,
                    &completion,
                    &crate::events::clock::iso8601(1_597_622_400),
                    Policy::default(),
                );
            }));
        }
        for thread in threads {
            thread.join().expect("a writer panicked");
        }

        let held = try_load(&index).expect("the index reads");
        assert_eq!(
            held.len(),
            9,
            "a task record was lost to a concurrent write: {:?}",
            held.iter().map(|r| &r.task_id).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod finite_task_record_file {
    #[test]
    fn a_task_record_file_cannot_grow_past_its_read_budget() {
        use std::io::Write;
        let root = crate::storage::scratch::root().join(format!("task-record-budget-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(super::INDEX_FILE);
        let record = super::TaskRecord::from_json(&serde_json::json!({"task_id":"task", "assigner":"owner", "assignee":"worker", "assigned_ts":crate::events::clock::now_iso8601()}).to_string()).unwrap();
        let _held = super::hold_index(&path).unwrap();
        super::record_assigned_held(&path, &record, Default::default()).unwrap();
        let most = 64 * 1024 * 1024;
        let _budget = crate::storage::atomic::record_file_test_budget(most as u64);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&vec![b' '; most - 1]).unwrap(); file.write_all(b"\n").unwrap(); drop(file);
        let appended = super::record_assigned_held(&path, &record, Default::default());
        let length = std::fs::metadata(&path).unwrap().len();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(most as u64 + 1).unwrap();
        let read = super::try_load(&path);
        std::fs::remove_dir_all(root).unwrap();
        assert!(appended.as_ref().is_err_and(|why| why.to_string().contains("byte limit")), "task index kept growing: {appended:?}");
        assert_eq!(length, most as u64);
        assert!(read.as_ref().is_err_and(|why| why.to_string().contains("byte limit")), "an oversized task index was loaded");
    }
}
