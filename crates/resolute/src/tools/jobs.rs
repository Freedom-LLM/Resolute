use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Running {
    pub alive: bool,
    pub runtime_sec: u64,
}

impl Running {
    pub(crate) fn since(alive: bool, started: Instant) -> Running {
        Running { alive, runtime_sec: started.elapsed().as_secs() }
    }
}

enum Watched {
    ChildSession { home: PathBuf },
    Container { pid: u32, started: Option<u64> },
    Call { done: Arc<AtomicBool> },
    EndedContainer { runtime_sec: u64 },
}

struct Entry {
    paused: bool,
    owner: String,
    started: Instant,
    watched: Watched,
}

fn kept_jobs() -> &'static Mutex<HashMap<String, Entry>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn keep(id: &str, owner: &str, watched: Watched) {
    kept_jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_string(), Entry { paused: false, owner: owner.to_string(), started: Instant::now(), watched });
}

pub(crate) fn a_child_session(id: &str, owner: &str, home: &std::path::Path) {
    keep(id, owner, Watched::ChildSession { home: home.to_path_buf() });
}

pub(crate) fn a_container(id: &str, owner: &str, pid: u32) {
    let started = crate::sandbox::kill::start_time_of(pid);
    keep(id, owner, Watched::Container { pid, started });
}

#[derive(Debug)]
pub struct EndsWithThis(Arc<AtomicBool>);

impl Drop for EndsWithThis {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn a_call(id: &str, owner: &str) -> EndsWithThis {
    let done = Arc::new(AtomicBool::new(false));
    keep(id, owner, Watched::Call { done: done.clone() });
    EndsWithThis(done)
}

fn still_ticking(watched: &Watched, id: &str) -> bool {
    match watched {
        Watched::ChildSession { home } => {
            let layout = crate::storage::Layout::at(home.clone());
            crate::session::Meta::read(&layout, id).is_some_and(|meta| !meta.state.is_terminal())
        }
        Watched::Container { pid, started } => {
            let now = crate::sandbox::kill::start_time_of(*pid);
            now.is_some() && now == *started
        }
        Watched::Call { done } => !done.load(Ordering::SeqCst),
        Watched::EndedContainer { .. } => false,
    }
}

pub(crate) fn forget_the_containers_of(session_id: &str) {
    kept_jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|id, entry| entry.owner != session_id || match entry.watched {
            Watched::EndedContainer { .. } => false,
            Watched::Container { .. } => still_ticking(&entry.watched, id),
            _ => true,
        });
}

pub(crate) fn unknown_since_a_restart(id: &str) -> bool {
    super::orchestrate::a_container_id(id) && !kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
}

pub fn running_now(id: &str) -> Option<Running> {
    if id.starts_with("bg_") {
        return super::process::bg_job_running_now(id);
    }
    if id.starts_with("pending_") {
        return super::pending::moved_call_running_now(id);
    }
    let table = kept_jobs().lock().unwrap_or_else(|e| e.into_inner());
    let entry = table.get(id)?;
    Some(match entry.watched {
        Watched::EndedContainer { runtime_sec } => Running { alive: false, runtime_sec },
        _ => Running::since(still_ticking(&entry.watched, id), entry.started),
    })
}

pub fn job_owned_by(id: &str, session_id: &str) -> bool {
    if id.starts_with("bg_") {
        return super::process::bg_job_owned_by(id, session_id);
    }
    if id.starts_with("pending_") {
        return super::pending::moved_call_owned_by(id, session_id);
    }
    kept_jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .is_some_and(|entry| entry.owner == session_id)
}

pub(crate) enum Kept {
    ChildSession(PathBuf),
    Container,
}

pub(crate) fn kept_job_of(id: &str, session_id: &str) -> Option<Kept> {
    let table = kept_jobs().lock().unwrap_or_else(|e| e.into_inner());
    let entry = table.get(id).filter(|entry| entry.owner == session_id)?;
    match &entry.watched {
        Watched::ChildSession { home } => Some(Kept::ChildSession(home.clone())),
        Watched::Container { .. } | Watched::EndedContainer { .. } => Some(Kept::Container),
        Watched::Call { .. } => None,
    }
}

pub(crate) fn a_call_that_ends_with_its_answer(id: &str) -> bool {
    kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).get(id).is_some_and(|entry| matches!(entry.watched, Watched::Call { .. }))
}

pub(crate) fn stop_a_kept_job(session_id: &str, id: &str, cwd: &std::path::Path, because: Option<&str>) -> Option<Result<serde_json::Map<String, serde_json::Value>, String>> {
    let kept = kept_job_of(id, session_id)?;
    let mut out = serde_json::Map::new();
    out.insert("session_id".into(), serde_json::json!(id));
    Some(match kept {
        Kept::ChildSession(home) => match crate::daemon::registry::Registry::in_this_process(&home) {
            Some(registry) => match registry.kill_saying(id, false, because) {
                Ok(_) => {
                    out.insert("killed".into(), serde_json::json!(true));
                    Ok(out)
                }
                Err(why) => Err(format!("child session `{id}` could not be stopped: {why}")),
            },
            None => Err(format!("child session `{id}` is not running in this daemon, so it cannot be stopped from here. Call `list` to see what is running. The manual explains this under \"When a session or worker cannot start\".")),
        },
        Kept::Container => {
            let asked: serde_json::Map<String, serde_json::Value> = [("action".to_string(), serde_json::json!("stop")), ("container_id".to_string(), serde_json::json!(id))].into_iter().collect();
            match super::orchestrate::run(&asked, cwd, Some(session_id)) {
                Ok(produced) => {
                    out.insert("killed".into(), produced.result.get("stopped").cloned().unwrap_or(serde_json::json!(false)));
                    out.extend(produced.result);
                    Ok(out)
                }
                Err(why) => Err(format!("container `{id}` could not be stopped: {why}")),
            }
        }
    })
}

pub(crate) fn kept_rows(session_id: &str) -> Vec<serde_json::Value> {
    let table = kept_jobs().lock().unwrap_or_else(|e| e.into_inner());
    table
        .iter()
        .filter(|(_, entry)| entry.owner == session_id)
        .filter_map(|(id, entry)| {
            let kind = match entry.watched {
                Watched::ChildSession { .. } => "child session",
                Watched::Container { .. } | Watched::EndedContainer { .. } => "container",
                Watched::Call { .. } => return None,
            };
            let status = if still_ticking(&entry.watched, id) { "running" } else { "ended" };
            Some(serde_json::json!({"session_id": id, "command": kind, "status": status, "age_sec": entry.started.elapsed().as_secs(), "error": null}))
        })
        .collect()
}

pub(crate) fn unwatched_background(owner: Option<&str>, watched: impl Fn(&str) -> bool) -> usize {
    let mut running = super::pending::running_moved_calls();
    running.extend(
        kept_jobs()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(id, entry)| matches!(entry.watched, Watched::Call { .. }) && still_ticking(&entry.watched, id))
            .map(|(id, entry)| (Some(entry.owner.clone()), id.clone())),
    );
    running
        .iter()
        .filter(|(held_by, id)| owner.is_none_or(|owner| held_by.as_deref() == Some(owner)) && !watched(id))
        .count()
}

fn seen_unwatched() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static SEEN: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn unwatched_a_turn_later(session_id: &str, unwatched: &[String]) -> Vec<String> {
    let mut seen = seen_unwatched().lock().unwrap_or_else(|e| e.into_inner());
    let before = seen.remove(session_id).unwrap_or_default();
    let later: Vec<String> = unwatched.iter().filter(|id| before.contains(id)).cloned().collect();
    let first_seen: Vec<String> = unwatched.iter().filter(|id| !later.contains(id)).cloned().collect();
    if !first_seen.is_empty() {
        seen.insert(session_id.to_string(), first_seen);
    }
    later
}

pub(crate) fn asked_and_still_unwatched(session_id: &str, unwatched: &[String]) -> Vec<String> {
    let mut seen = seen_unwatched().lock().unwrap_or_else(|e| e.into_inner());
    let Some(asked) = seen.get_mut(session_id) else {
        return Vec::new();
    };
    let still: Vec<String> = unwatched.iter().filter(|id| asked.contains(id)).cloned().collect();
    asked.retain(|id| !still.contains(id));
    if asked.is_empty() {
        seen.remove(session_id);
    }
    still
}

pub(crate) fn is_paused(id: &str) -> bool {
    if id.starts_with("bg_") { return super::process::bg_job_is_paused(id); }
    kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).get(id).is_some_and(|entry| entry.paused)
}

pub(crate) fn container_stopped(id: &str) {
    if let Some(entry) = kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
        entry.watched = Watched::EndedContainer { runtime_sec: entry.started.elapsed().as_secs() };
        entry.paused = false;
    }
}

pub(crate) fn container_paused(id: &str, paused: bool) {
    if let Some(entry) = kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).get_mut(id)
        && matches!(entry.watched, Watched::Container { .. })
    {
        entry.paused = paused;
    }
}

pub fn still_running_for(session_id: &str) -> Vec<String> {
    let mut ids = super::process::bg_jobs_of(session_id);
    ids.extend(super::pending::moved_calls_of(session_id));
    {
        let mut table = kept_jobs().lock().unwrap_or_else(|e| e.into_inner());
        table.retain(|id, entry| matches!(entry.watched, Watched::Container { .. } | Watched::EndedContainer { .. }) || still_ticking(&entry.watched, id) || entry.started.elapsed().as_secs() < 60);
        for (id, entry) in table.iter_mut() {
            if matches!(entry.watched, Watched::Container { .. }) && entry.started.elapsed().as_secs() >= 60 && !still_ticking(&entry.watched, id) {
                entry.watched = Watched::EndedContainer { runtime_sec: entry.started.elapsed().as_secs() };
            }
        }
        ids.extend(table.iter().filter(|(_, entry)| entry.owner == session_id).map(|(id, _)| id.clone()));
    }
    ids.retain(|id| running_now(id).is_some_and(|now| now.alive));
    ids.sort();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aged(id: &str, owner: &str, watched: Watched) {
        let long_ago = Instant::now().checked_sub(std::time::Duration::from_secs(61)).expect("a minute ago");
        kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), Entry { owner: owner.to_string(), started: long_ago, watched, paused: false });
    }

    fn held(id: &str) -> bool {
        kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
    }

    #[test]
    fn calls_and_child_sessions_that_ended_over_a_minute_ago_leave_the_table() {
        let owner = format!("s_left_the_table_{}", std::process::id());
        let calls: Vec<String> = (0..8).map(|n| format!("mcp_ended_{n}_{owner}")).collect();
        for id in &calls {
            aged(id, &owner, Watched::Call { done: Arc::new(AtomicBool::new(true)) });
        }
        let child = format!("s_child_ended_{owner}");
        aged(&child, &owner, Watched::ChildSession { home: crate::storage::scratch::root().join(format!("no-home-{owner}")) });
        let fresh = format!("mcp_fresh_{owner}");
        let _running = a_call(&fresh, &owner);
        let _ = still_running_for(&owner);
        let left: Vec<&String> = calls.iter().chain([&child]).filter(|id| held(id)).collect();
        let fresh_held = held(&fresh);
        kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&fresh);
        assert!(fresh_held, "the control failed: a call still running left the table");
        assert!(left.is_empty(), "calls and child sessions that ended over a minute ago stay in the table for the daemon's life: {left:?}");
    }

    #[test]
    fn a_sessions_ended_containers_leave_the_table_when_the_session_ends() {
        let owner = format!("s_ends_{}", std::process::id());
        let other = format!("s_goes_on_{}", std::process::id());
        let ended = format!("{:064x}", std::process::id() as u128 * 104729);
        let elsewhere = format!("{:064x}", std::process::id() as u128 * 1299709);
        aged(&ended, &owner, Watched::EndedContainer { runtime_sec: 61 });
        aged(&elsewhere, &other, Watched::EndedContainer { runtime_sec: 61 });
        forget_the_containers_of(&owner);
        let (ended_held, elsewhere_held) = (held(&ended), held(&elsewhere));
        kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).retain(|id, _| *id != ended && *id != elsewhere);
        assert!(elsewhere_held, "the control failed: another session's ended container left the table");
        assert!(!ended_held, "an ended container stays in the table after its session ended");
    }

    #[test]
    fn a_container_job_that_ended_long_ago_is_still_known_to_have_ended() {
        let owner = format!("s_ended_long_ago_{}", std::process::id());
        let id = format!("{:064x}", std::process::id() as u128 * 7919);
        let long_ago = Instant::now().checked_sub(std::time::Duration::from_secs(61)).expect("a minute ago");
        kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Entry { owner: owner.clone(), started: long_ago, watched: Watched::Container { pid: 4294967290, started: None }, paused: false });
        let still = still_running_for(&owner);
        assert!(still.is_empty(), "the control failed: an ended container job was listed as running: {still:?}");
        let now = running_now(&id);
        kept_jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        assert_eq!(now.map(|now| now.alive), Some(false), "a container job that ended over a minute ago was forgotten, so its canary would read it as unknown instead of ended");
    }
}
