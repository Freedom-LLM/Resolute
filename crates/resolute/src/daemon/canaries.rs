use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::storage::Layout;
use crate::storage::perms::Policy;
use crate::tools::canary::actions::{self, Events};
use crate::tools::canary::{sample, state};

use super::log::DaemonLog;

const TICK: std::time::Duration = std::time::Duration::from_secs(1);

pub struct Sampler {
    stop: Arc<AtomicBool>,
}

impl Sampler {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start(layout: Layout, policy: Policy, log: Arc<DaemonLog>) -> std::io::Result<Sampler> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();

    std::thread::Builder::new()
        .name("canary-sampler".to_string())
        .spawn(move || {
            log.write("canary sampler started");
            let mut told = std::collections::HashSet::new();
            while !flag.load(Ordering::SeqCst) {
                say_which_cannot_be_read(&layout, &log, &mut told);
                let checked = sweep(&layout, policy, &log);
                if checked > 0 {
                    log.write(&format!("canary sampler: checked {checked}"));
                }
                std::thread::sleep(TICK);
            }
            log.write("canary sampler stopped");
        })?;

    Ok(Sampler { stop })
}

pub fn say_which_cannot_be_read(layout: &Layout, log: &DaemonLog, told: &mut std::collections::HashSet<String>) {
    let mut unreadable: Vec<(String, String)> = Vec::new();
    if let Some(why) = state::could_not_be_listed(layout) {
        unreadable.push((String::new(), why));
    }
    for entry in crate::storage::listing::read_dir(&layout.canaries()).read_entries() {
        if !entry.path().is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if let Err(why) = state::load(layout, &id) {
            unreadable.push((id, why));
        }
    }
    for (id, why) in &unreadable {
        if !told.insert(id.clone()) {
            continue;
        }
        match id.is_empty() {
            true => log.error(&format!("canaries: {why} None of them is being watched.")),
            false => log.error(&format!(
                "canary {id} cannot be read, so it is not being watched and nothing it would report arrives: {why}"
            )),
        }
    }
    told.retain(|id| unreadable.iter().any(|(held, _)| held == id));
}

type Said = std::collections::HashMap<(std::path::PathBuf, String), String>;

fn said() -> std::sync::MutexGuard<'static, Said> {
    static SAID: std::sync::OnceLock<std::sync::Mutex<Said>> = std::sync::OnceLock::new();
    SAID.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn said_once(layout: &Layout, id: &str, why: &str) -> bool {
    said().insert((layout.root().to_path_buf(), id.to_string()), why.to_string()).as_deref() != Some(why)
}

fn sampled_again(layout: &Layout, id: &str) {
    said().remove(&(layout.root().to_path_buf(), id.to_string()));
}

fn said_only_for(layout: &Layout, active: &std::collections::HashSet<String>) {
    said().retain(|(root, id), _| root != layout.root() || active.contains(id));
}

#[cfg(test)]
fn said_for(layout: &Layout) -> usize {
    said().keys().filter(|(root, _)| root == layout.root()).count()
}

pub fn sweep(layout: &Layout, policy: Policy, log: &DaemonLog) -> usize {
    let now = sample::now_unix();
    let mut checked = 0;
    let mut active = 0;
    let mut watched = std::collections::HashSet::new();

    for canary in state::all(layout) {
        if !canary.active() {
            continue;
        }
        active += 1;
        watched.insert(canary.id.clone());
        let due = match canary.cursor.last_check_unix {
            0 => true,
            last => now.saturating_sub(last) >= canary.interval_sec as u64,
        };
        if !due {
            continue;
        }

        let Ok(mut fresh) = state::load(layout, &canary.id) else {
            continue;
        };
        if !fresh.active() {
            continue;
        }

        match actions::check(layout, policy, &mut fresh) {
            Ok((_, events)) => {
                checked += 1;
                sampled_again(layout, &fresh.id);
                let _ = events;
            }
            Err(why) => {
                if said_once(layout, &fresh.id, &why) {
                    log.error(&format!("canary {}: {why}", fresh.name));
                    let mut payload = serde_json::Map::new();
                    payload.insert("canary_id".into(), fresh.id.clone().into());
                    payload.insert("canary_name".into(), fresh.name.clone().into());
                    payload.insert("alert".into(), "cannot_be_sampled".into());
                    payload.insert("alert_value".into(), format!("This canary could not be sampled, so nothing it watches is being reported: {why}. Kill it and create another, or tell the operator.").into());
                    queue(layout, policy, &mut fresh, vec![("canary_alert".to_string(), payload)], log);
                }
            }
        }
    }

    said_only_for(layout, &watched);
    crate::tools::canary::effects::retry_pending(layout, policy);
    wake_who_is_waiting(layout, policy, log);
    log.debug(&format!(
        "canary sampler: swept {active} active canary(s), {checked} due this pass"
    ));
    checked
}

fn queue(
    layout: &Layout,
    policy: Policy,
    canary: &mut state::Canary,
    events: Events,
    log: &DaemonLog,
) {
    let held = state::lock_canary_state(layout, &canary.id).and_then(|guard| {
        state::load(layout, &canary.id).map(|fresh| (guard, fresh))
    });
    let (_held, fresh) = match held {
        Ok(held) => held,
        Err(why) => { log.error(&format!("canary {}: cannot queue events: {why}", canary.name)); return; }
    };
    *canary = fresh;
    let mut events = events;
    if let Err(err) = sample::save_events(layout, policy, canary, &mut events) {
        log.error(&format!("canary {}: cannot save: {err}", canary.name));
    }
}

fn stop_what_the_ended_session_watched(layout: &Layout, policy: Policy, session: &str, agent: &str) {
    for canary in state::all(layout).into_iter().filter(|canary| canary.session == session && canary.active()) {
        let Ok(_held) = state::lock_canary_state(layout, &canary.id) else { continue };
        let Ok(mut fresh) = state::load(layout, &canary.id) else { continue };
        if !fresh.active() {
            continue;
        }
        fresh.status = state::KILLED.to_string();
        fresh.killed_by = Some("daemon".to_string());
        fresh.reason = Some(format!(
            "Its session {session} had ended, so this canary stopped watching; what that session's canaries had reported is put to agent `{agent}`, and the daemon log says whether it was told."
        ));
        let reason = fresh.reason.clone().unwrap_or_default();
        let payload = sample::killed_payload(&fresh, "daemon", &reason);
        fresh.pending.push(sample::queued("canary_killed", payload));
        if let Err(err) = state::save(layout, policy, &fresh) {
            crate::daemon::log::fault(layout, &format!("canary {}: could not be stopped while its reports were being put to agent `{agent}`: {err}", fresh.name));
        }
    }
}

pub const A_CANARY_REPORTED: &str = "A canary you set has reported, and what it saw comes with this message. Act on it now: say what \
     happened, what you did about it, and what you need from the owner.";

const ONE_WAKE_A_SESSION_IN: std::time::Duration = std::time::Duration::from_secs(60);

fn heard(queued: &serde_json::Value) -> bool {
    match queued.get("type").and_then(|v| v.as_str()) {
        Some("canary_alert" | "canary_complete") => true,
        Some("canary_killed") => queued["payload"]["killed_by"].as_str() == Some("daemon"),
        _ => false,
    }
}

pub fn a_report_waits_for(layout: &Layout, session_id: &str) -> bool {
    state::all(layout).iter().any(|canary| canary.session == session_id && canary.pending.iter().any(heard))
}

#[derive(Default)]
struct Wake {
    at: Option<std::time::Instant>,
    in_flight: bool,
    in_the_last_hour: u32,
    hour_began: Option<std::time::Instant>,
    last_said: String,
}

type Wakes = std::collections::HashMap<(std::path::PathBuf, String), Wake>;

fn canary_wakes() -> std::sync::MutexGuard<'static, Wakes> {
    static WAKES: std::sync::OnceLock<std::sync::Mutex<Wakes>> = std::sync::OnceLock::new();
    WAKES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

const AN_HOUR: std::time::Duration = std::time::Duration::from_secs(3600);

fn may_wake_now(layout: &Layout, session: &str) -> bool {
    let mut held = canary_wakes();
    let wake = held.entry((layout.root().to_path_buf(), session.to_string())).or_default();
    let now = std::time::Instant::now();
    if wake.hour_began.is_none_or(|began| now.duration_since(began) >= AN_HOUR) {
        wake.hour_began = Some(now);
        wake.in_the_last_hour = 0;
    }
    let wait = ONE_WAKE_A_SESSION_IN.saturating_mul(1u32 << wake.in_the_last_hour.min(6)).min(AN_HOUR);
    if wake.in_flight || wake.at.is_some_and(|at| now.duration_since(at) < wait) {
        return false;
    }
    wake.at = Some(now);
    wake.in_flight = true;
    wake.in_the_last_hour = wake.in_the_last_hour.saturating_add(1);
    true
}

fn wake_landed(layout: &Layout, session: &str) {
    if let Some(wake) = canary_wakes().get_mut(&(layout.root().to_path_buf(), session.to_string())) {
        wake.in_flight = false;
    }
}

fn said_again(layout: &Layout, session: &str, said: &str) -> bool {
    let mut held = canary_wakes();
    let wake = held.entry((layout.root().to_path_buf(), session.to_string())).or_default();
    let again = wake.last_said == said;
    wake.last_said = said.to_string();
    again
}

fn note_once(layout: &Layout, session: &str, said: String) {
    if !said_again(layout, session, &said) {
        crate::daemon::log::note(layout, &said);
    }
}

fn wake_who_is_waiting(layout: &Layout, policy: Policy, log: &DaemonLog) {
    let mut waiting: Vec<(state::Canary, Events)> = Vec::new();
    for canary in state::all(layout) {
        let said: Events = canary
            .pending
            .iter()
            .filter(|queued| heard(queued))
            .map(|queued| {
                (
                    queued.get("type").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                    queued.get("payload").and_then(|v| v.as_object()).cloned().unwrap_or_default(),
                )
            })
            .collect();
        if said.is_empty() {
            continue;
        }
        match waiting.iter_mut().find(|(held, _)| held.session == canary.session) {
            Some((_, events)) => events.extend(said),
            None => waiting.push((canary, said)),
        }
    }
    for (canary, events) in waiting {
        if !may_wake_now(layout, &canary.session) {
            continue;
        }
        tell_the_owning_session(layout, policy, &canary, what_it_said(&events).unwrap_or_default(), log);
    }
}

fn what_it_said(events: &Events) -> Option<String> {
    let said: Vec<String> = events
        .iter()
        .filter(|(event_type, _)| matches!(event_type.as_str(), "canary_alert" | "canary_complete" | "canary_killed"))
        .map(|(event_type, payload)| {
            let name = payload.get("canary_name").and_then(|v| v.as_str()).unwrap_or_default();
            match event_type.as_str() {
                "canary_alert" => format!("canary `{name}` alert: {}", crate::tools::canary::alert_detail(payload)),
                "canary_killed" => format!("canary `{name}` was stopped by Resolute: {}", payload.get("reason").and_then(|v| v.as_str()).unwrap_or_default()),
                _ => format!("canary `{name}` finished: {}", payload.get("completed_by").and_then(|v| v.as_str()).unwrap_or("its watch is over")),
            }
        })
        .collect();
    (!said.is_empty()).then(|| said.join("\n"))
}

fn tell_the_owning_session(layout: &Layout, policy: Policy, canary: &state::Canary, said: String, log: &DaemonLog) {
    let Some(registry) = super::registry::Registry::in_this_process(layout.root()) else {
        wake_landed(layout, &canary.session);
        return;
    };
    let (name, session) = (canary.name.clone(), canary.session.clone());
    let (held_layout, canary) = (layout.clone(), canary.clone());
    let started = std::thread::Builder::new().name(format!("canary-{}", canary.id)).spawn(move || {
        match registry.hear_a_canary(&canary.session, A_CANARY_REPORTED) {
            super::registry::CanaryHeard::Woken => note_once(&held_layout, &canary.session, format!(
                "canary {}: session {} was told at once, or as soon as its turn ends",
                canary.name, canary.session
            )),
            super::registry::CanaryHeard::Running => note_once(&held_layout, &canary.session, format!(
                "canary {}: session {} is running elsewhere and takes the report at its next turn",
                canary.name, canary.session
            )),
            super::registry::CanaryHeard::Resumed => note_once(&held_layout, &canary.session, format!(
                "canary {}: session {} was detached and was resumed to hear it",
                canary.name, canary.session
            )),
            super::registry::CanaryHeard::NotResumed(why) => note_once(&held_layout, &canary.session, format!(
                "canary {}: session {} could not be resumed to hear it, so the report waits for the session's next turn: {why}",
                canary.name, canary.session
            )),
            super::registry::CanaryHeard::Ended => the_session_is_gone(&held_layout, policy, &canary, &said),
        }
        wake_landed(&held_layout, &canary.session);
    });
    if let Err(err) = started {
        wake_landed(layout, &session);
        log.error(&format!("canary {name}: no thread could be started to wake the session that set it, so its report waits for that session's next turn: {err}"));
    }
}

fn the_session_is_gone(layout: &Layout, policy: Policy, canary: &state::Canary, said: &str) {
    let Some(agent_name) = canary.agent.as_deref() else {
        note_once(layout, &canary.session, format!(
            "canary {}: session {} has ended, so the owner is told on the dashboard's Canaries view and the next window that opens",
            canary.name, canary.session
        ));
        return;
    };
    stop_what_the_ended_session_watched(layout, policy, &canary.session, agent_name);
    let told = format!(
        "Canary `{}`, set by session {} of agent `{agent_name}`, reported after that session ended: {said}",
        canary.name, canary.session
    );
    for (kind, payload, _) in drain_for_session(layout, policy, &canary.session) {
        let Some(identity) = payload.get("canary_event_id").and_then(serde_json::Value::as_str) else { continue };
        let text = format!("{told}\n{kind}: {}", serde_json::Value::Object(payload.clone()));
        if let Err(why) = crate::agents::notices::file_once_for_held_wake(layout, agent_name, identity, &text, policy)
            .and_then(|()| {
                let mut accepted = payload.clone();
                accepted.remove("control_action");
                acknowledge(layout, policy, &canary.session, &accepted)
            })
        {
            crate::daemon::log::fault(layout, &format!("Canary {}: {why}. The operator repairs the agent notice and canary stores and retries; unaccepted events remain queued.", canary.name));
            return;
        }
    }
    let Some(agent) = crate::agents::identity::installed(layout).into_iter().find(|agent| agent.name == agent_name) else {
        crate::daemon::log::fault(layout, &format!("canary {}: agent `{agent_name}` is not installed, so only the owner is told", canary.name));
        return;
    };
    let cwd = crate::session::Meta::read(layout, &canary.session)
        .map(|meta| std::path::PathBuf::from(meta.project_path))
        .unwrap_or_else(|| layout.root().to_path_buf());
    let outcome = crate::agents::wake::on_canary_report(layout, &cwd, &agent, &canary.session, said);
    let how = match outcome {
        crate::agents::wake::Outcome::Worked { session, .. } | crate::agents::wake::Outcome::Woke { session } => format!("it was woken and worked in session {session}"),
        crate::agents::wake::Outcome::Unworked { session, reason } => format!("session {session} did not answer: {reason}"),
        crate::agents::wake::Outcome::OverBudget { message } => message,
        crate::agents::wake::Outcome::NotArmed { state } => format!("it is {} and was not woken", state.as_str()),
        crate::agents::wake::Outcome::Refused { why } => why,
        crate::agents::wake::Outcome::NoManifest { detail } => detail,
    };
    crate::daemon::log::note(layout, &format!("canary {}: a wake of agent `{agent_name}` was attempted to tell it: {how}", canary.name));
}

pub fn drain_for_session(
    layout: &Layout,
    policy: Policy,
    session_id: &str,
) -> Vec<(String, serde_json::Map<String, serde_json::Value>, Option<String>)> {
    let mut out = Vec::new();
    for canary in state::all(layout).into_iter().filter(|canary| canary.session == session_id && !canary.pending.is_empty()) {
        let result = (|| -> Result<_, String> {
            let _held = state::lock_canary_state(layout, &canary.id)?;
            let mut fresh = state::load(layout, &canary.id)?;
            let mut changed = false;
            for queued in &mut fresh.pending {
                if let Some(payload) = queued.get_mut("payload").and_then(serde_json::Value::as_object_mut)
                    && !payload.contains_key("canary_event_id")
                {
                    payload.insert("canary_event_id".into(), format!("canary_{}", crate::session::live::new_id()).into());
                    changed = true;
                }
            }
            if changed { state::save(layout, policy, &fresh).map_err(|why| why.to_string())?; }
            Ok(fresh.pending)
        })();
        match result {
            Ok(pending) => for queued in pending {
                let Some(kind) = queued.get("type").and_then(serde_json::Value::as_str) else { continue };
                let Some(payload) = queued.get("payload").and_then(serde_json::Value::as_object) else { continue };
                let sampled = queued.get("ts").and_then(serde_json::Value::as_str)
                    .filter(|ts| crate::events::clock::epoch_from_iso8601(ts).is_some()).map(str::to_string);
                out.push((kind.to_string(), payload.clone(), sampled));
            },
            Err(why) => crate::daemon::log::fault(layout, &format!("Canary {} still holds {} event(s): {why}. The operator repairs the canary store permissions or frees its disk space, then retries the handoff.", canary.name, canary.pending.len())),
        }
    }
    out
}

#[cfg(test)]
std::thread_local! { pub(crate) static REFUSED_ACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

pub(crate) fn acknowledge(layout: &Layout, policy: Policy, session: &str, payload: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    let Some(identity) = payload.get("canary_event_id").and_then(serde_json::Value::as_str) else { return Ok(()) };
    let Some(id) = payload.get("canary_id").and_then(serde_json::Value::as_str) else { return Ok(()) };
    #[cfg(test)]
    if REFUSED_ACK.with(std::cell::Cell::get) { return Err("acknowledgment refused".into()); }
    let _held = state::lock_canary_state(layout, id)?;
    let mut fresh = state::load(layout, id)?;
    if fresh.session != session { return Err("The receiving session does not own this canary. The operator must retry from its owning session.".into()); }
    if payload.contains_key("control_action") {
        let reading = crate::session::reading::of_session(layout, session).map_err(|why| format!("The control record could not be read: {why}. The operator repairs the session log and retries."))?;
        if !reading.events.iter().any(|event| event.event_type == "tool_call" && event.payload.get("call_id").and_then(serde_json::Value::as_str) == Some(identity)) { return Ok(()); }
    }
    let before = fresh.pending.len();
    fresh.pending.retain(|queued| queued["payload"]["canary_event_id"].as_str() != Some(identity));
    if fresh.pending.len() != before { state::save(layout, policy, &fresh).map_err(|why| format!("The accepted event is still queued: {why}. The operator repairs the canary store permissions or frees disk space and retries; its identity prevents a duplicate log record."))?; }
    Ok(())
}

const SEEN_FILE: &str = "owner-seen";

const MOST_REPORT_BYTES_READ: u64 = 256 * 1024;

const MOST_ALERTS_SHOWN: usize = 50;

pub const WHAT_TO_DO: &str = "The session that set this canary was told as well. On the dashboard, Canaries shows it with its rules and \
     last sample, stops the canary or its job, and marks its alerts seen; `resolute canary list` lists canaries in a terminal.";

#[derive(Clone, Debug, PartialEq)]
pub struct OwnerAlert {
    pub canary_id: String,
    pub name: String,
    pub session_id: String,
    pub job: Option<String>,
    pub at: String,
    pub alert: String,
    pub alert_value: String,
    pub more: usize,
}

fn recent_reports(layout: &Layout, id: &str) -> Vec<serde_json::Value> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(mut file) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(state::reports_path(layout, id)) else {
        return Vec::new();
    };
    let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let from = size.saturating_sub(MOST_REPORT_BYTES_READ);
    if file.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut held = Vec::new();
    if file.take(MOST_REPORT_BYTES_READ).read_to_end(&mut held).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&held);
    text.lines().skip(usize::from(from > 0)).filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn alerts_in(reports: &[serde_json::Value]) -> Vec<(String, String, String)> {
    reports
        .iter()
        .flat_map(|report| {
            let at = report["ts"].as_str().unwrap_or_default().to_string();
            report["alerts"].as_array().cloned().unwrap_or_default().into_iter().map(move |alert| {
                (at.clone(), alert["alert"].as_str().unwrap_or_default().to_string(), alert["alert_value"].as_str().unwrap_or_default().to_string())
            })
        })
        .collect()
}

fn seen_through(layout: &Layout, id: &str) -> String {
    crate::security::outbound::read_text_within(&state::dir(layout, id).join(SEEN_FILE), 256).map(|text| text.trim().to_string()).unwrap_or_default()
}

fn job_of(canary: &state::Canary) -> Option<String> {
    (canary.target_type == "job").then(|| canary.target.clone())
}

pub fn waiting_for_the_owner(layout: &Layout) -> Vec<OwnerAlert> {
    let mut waiting = Vec::new();
    for canary in state::all(layout).into_iter().filter(state::Canary::active) {
        let seen = seen_through(layout, &canary.id);
        let unseen: Vec<(String, String, String)> = alerts_in(&recent_reports(layout, &canary.id)).into_iter().filter(|(at, _, _)| at.as_str() > seen.as_str()).collect();
        let Some((at, alert, alert_value)) = unseen.last().cloned() else {
            continue;
        };
        waiting.push(OwnerAlert { canary_id: canary.id.clone(), name: canary.name.clone(), session_id: canary.session.clone(), job: job_of(&canary), at, alert, alert_value, more: unseen.len() - 1 });
    }
    waiting.sort_by(|one, other| one.at.cmp(&other.at));
    waiting
}

fn its_session_has_ended(layout: &Layout, session: &str) -> bool {
    crate::session::Meta::read(layout, session).is_none_or(|meta| meta.state.is_terminal())
}

const WITHHELD: &str = "[withheld: the session's redaction settings could not be read, so this is not shown. Run `resolute config check`.]";

const AN_ADDRESS_THAT_HIDES_ITS_HOST: &str = "[withheld: this address carries an `@` past its host, so which part is a password cannot be told. `resolute canary list` on the machine shows it.]";

fn a_url_without_its_credentials(target: &str) -> String {
    let Some((scheme, rest)) = target.split_once("://") else { return target.to_string() };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let tail = rest.strip_prefix(authority).unwrap_or_default();
    if tail.contains('@') {
        return AN_ADDRESS_THAT_HIDES_ITS_HOST.to_string();
    }
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    if tail.is_empty() || tail == "/" { format!("{scheme}://{host}{tail}") } else { format!("{scheme}://{host}/...") }
}

type Redactors = std::collections::HashMap<String, Option<crate::sandbox::redaction::Redactor>>;

#[cfg(test)]
thread_local! {
    static POLICIES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn the_redactor_of<'a>(layout: &Layout, canary: &state::Canary, read: &'a mut Redactors) -> Option<&'a crate::sandbox::redaction::Redactor> {
    read.entry(canary.session.clone())
        .or_insert_with(|| {
            #[cfg(test)]
            POLICIES_READ.with(|count| count.set(count.get() + 1));
            state::report_policy(layout, canary).ok().map(|(redactor, _)| redactor)
        })
        .as_ref()
}

fn shown_to_a_page(layout: &Layout, canary: &state::Canary, rules: Vec<serde_json::Value>, read: &mut Redactors) -> (serde_json::Value, serde_json::Value, serde_json::Value) {
    let target = if canary.target_type == "http" { a_url_without_its_credentials(&canary.target) } else { canary.target.clone() };
    match the_redactor_of(layout, canary, read) {
        Some(redactor) => {
            let shown = crate::session::copies::redact_copy_value(redactor, &serde_json::json!({"target": target, "reason": canary.reason, "rules": rules}));
            (shown["target"].clone(), shown["reason"].clone(), shown["rules"].clone())
        }
        None => (serde_json::json!(WITHHELD), canary.reason.as_ref().map_or(serde_json::Value::Null, |_| serde_json::json!(WITHHELD)), serde_json::json!([])),
    }
}

pub fn the_canaries(layout: &Layout, held: &dyn Fn(&str) -> bool, live: &dyn Fn(&str) -> bool) -> serde_json::Value {
    let mut read = Redactors::new();
    let rows: Vec<serde_json::Value> = state::all(layout)
        .iter()
        .map(|canary| {
            let reports = recent_reports(layout, &canary.id);
            let seen = seen_through(layout, &canary.id);
            let alerts = alerts_in(&reports);
            let shown = alerts.len().saturating_sub(MOST_ALERTS_SHOWN);
            let declared = canary.to_value();
            let rules: Vec<serde_json::Value> = declared["alert_conditions"].as_array().into_iter().chain(declared["completion_criteria"].as_array()).flatten().cloned().collect();
            let state = if canary.active() && !held(&canary.session) && its_session_has_ended(layout, &canary.session) { "ended" } else { canary.status.as_str() };
            let (target, reason, rules) = shown_to_a_page(layout, canary, rules, &mut read);
            serde_json::json!({
                "canary_id": canary.id,
                "name": canary.name,
                "session_id": canary.session,
                "agent": canary.agent,
                "job": job_of(canary),
                "target_type": canary.target_type,
                "target": target,
                "rules": rules,
                "state": state,
                "session_live": live(&canary.session),
                "stopped_by": canary.killed_by,
                "reason": reason,
                "last_check": canary.last_check,
                "last_sample": reports.last().map(|report| serde_json::json!({"at": report["ts"], "metrics": report["metrics"]})),
                "alerts": alerts[shown..].iter().map(|(at, alert, alert_value)| serde_json::json!({"at": at, "alert": alert, "alert_value": alert_value, "seen": at.as_str() <= seen.as_str()})).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::json!({ "canaries": rows, "unreadable": state::unreadable(layout) })
}

pub fn the_session_it_watches_for(layout: &Layout, id: &str) -> Result<String, String> {
    state::load(layout, id).map(|canary| canary.session)
}

pub fn no_canary_is_filed_as(layout: &Layout, id: &str) -> bool {
    let listing = crate::storage::listing::read_dir(&layout.canaries());
    listing.could_not_look().is_none() && !listing.read_entries().iter().any(|entry| entry.path().is_dir() && entry.file_name().to_str() == Some(id))
}

pub fn act_for_the_owner(layout: &Layout, policy: Policy, id: &str, action: &str, through: Option<&str>) -> Result<String, String> {
    if !state::all(layout).iter().any(|canary| canary.id == id) {
        return Err(format!("No canary `{id}` is known here. `resolute canary list`, or the dashboard's Canaries view, lists the ones there are."));
    }
    let canary = state::load(layout, id).map_err(|why| format!("No canary `{id}` could be read: {why} `resolute canary list`, or the dashboard's Canaries view, lists the ones there are."))?;
    match action {
        "seen" => {
            let Some(shown) = through.map(str::trim).filter(|at| !at.is_empty()) else {
                return Err(format!("Mark the alerts of canary `{}` seen through the time of the newest alert you were shown: send `through` with that alert's `at`.", canary.name));
            };
            let newest = alerts_in(&recent_reports(layout, id)).last().map(|(at, _, _)| at.clone()).unwrap_or_default();
            let held = seen_through(layout, id);
            let marked = std::cmp::max(held.as_str(), std::cmp::min(shown, newest.as_str())).to_string();
            crate::storage::atomic::write_replace(&state::dir(layout, id).join(SEEN_FILE), marked.as_bytes(), policy, crate::storage::perms::Class::Data)
                .map_err(|err| format!("Canary `{}`: its alerts could not be marked seen: {err}", canary.name))?;
            Ok(format!("The alerts of canary `{}` up to {marked} are marked seen; a later one still waits for you.", canary.name))
        }
        "stop" => {
            let reason = "stopped by the owner from Canaries".to_string();
            let stopped = {
                let _held = state::lock_canary_state(layout, id)?;
                let mut fresh = state::load(layout, id)?;
                if !fresh.active() {
                    return Err(format!("Canary `{}` is {}, not watching, so there is nothing to stop.", fresh.name, fresh.status));
                }
                fresh.status = state::KILLED.to_string();
                fresh.killed_by = Some(actions::By::Operator.as_str().to_string());
                fresh.reason = Some(reason.clone());
                let payload = sample::killed_payload(&fresh, actions::By::Operator.as_str(), &reason);
                fresh.pending.push(sample::queued("canary_killed", payload));
                state::save(layout, policy, &fresh).map_err(|err| format!("Canary `{}`: cannot save: {err}", fresh.name))?;
                fresh
            };
            let job_still_running = job_of(&stopped).filter(|job| crate::tools::jobs::running_now(job).is_some_and(|now| now.alive));
            Ok(match job_still_running {
                Some(job) => format!(
                    "Canary `{}` is stopped; its report is queued for its session. Its job `{job}` keeps running for now. The session is asked to give it a new canary at its next turn, and the job is stopped at the end of the turn after that if it still has none; a session nobody is using takes no turn, so the job keeps running until it ends. To stop the job now, use Stop the job.",
                    stopped.name
                ),
                None => format!("Canary `{}` is stopped; its report is queued for its session.", stopped.name),
            })
        }
        "stop_job" => {
            let Some(job) = job_of(&canary) else {
                return Err(format!("Canary `{}` watches {} `{}`, not a background job, so there is no job to stop. Stop the canary instead.", canary.name, canary.target_type, canary.target));
            };
            if !canary.active() {
                return Err(format!("Canary `{}` is {}, so its job `{job}` is not watched any more and is not stopped from here.", canary.name, canary.status));
            }
            let project = crate::session::Meta::read(layout, &canary.session).map(|meta| std::path::PathBuf::from(meta.project_path));
            let from = project.clone().unwrap_or_else(|| layout.root().to_path_buf());
            let stopped = crate::tools::process::stop_a_sessions_job(&canary.session, &job, &from).map_err(|why| format!("Job `{job}` of canary `{}` could not be stopped: {why}", canary.name))?;
            if stopped.get("killed").and_then(serde_json::Value::as_bool) != Some(true) {
                return Err(format!("Job `{job}` of canary `{}` was not stopped: {}", canary.name, serde_json::Value::Object(stopped)));
            }
            Ok(match project {
                Some(_) => format!("Job `{job}` is stopped; its canary sees it end and tells its session."),
                None => format!("Job `{job}` is stopped; its canary sees it end and tells its session. The record of session {} could not be read, so the job was stopped from the daemon's home rather than its project.", canary.session),
            })
        }
        other => Err(format!("`{other}` is not something to do to a canary. The actions are seen, stop and stop_job.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_owner_action_names_only_a_canary_it_knows_and_never_a_path() {
        let (root, layout, _log) = rig("owner-act-path");
        let target = root.join("watched.log");
        std::fs::write(&target, "one\n").unwrap();
        create(&layout, "s_1", "watched", &target);
        let real = state::find_by_name(&layout, None, "watched").unwrap().id;
        let planted = root.join("planted");
        std::fs::create_dir_all(&planted).unwrap();
        std::fs::copy(state::dir(&layout, &real).join("state.json"), planted.join("state.json")).unwrap();
        let reaching = format!("../../{}", planted.strip_prefix(&root).unwrap().display());
        assert!(state::dir(&layout, &reaching).join("state.json").exists(), "the fixture does not reach the planted record, so the row measures nothing");
        let refused = act_for_the_owner(&layout, Policy::default(), &reaching, "seen", Some("9999"));
        assert!(refused.as_ref().is_err_and(|said| said.contains("No canary")), "an owner action reached a record outside the canaries: {refused:?}");
        assert!(!planted.join(SEEN_FILE).exists(), "the planted folder was written");
        assert!(act_for_the_owner(&layout, Policy::default(), &real, "seen", Some("9999")).is_ok(), "the control failed: the real canary was refused");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_canaries_view_reads_each_sessions_redaction_settings_once() {
        let (root, layout, _log) = rig("view-one-policy");
        let target = root.join("watched.log");
        std::fs::write(&target, "one\n").unwrap();
        for n in 0..5 {
            create(&layout, "s_1", &format!("same-{n}"), &target);
        }
        create(&layout, "s_2", "other", &target);
        POLICIES_READ.with(|count| count.set(0));
        let shown = the_canaries(&layout, &|_| true, &|_| true);
        let read = POLICIES_READ.with(std::cell::Cell::get);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(shown["canaries"].as_array().map(Vec::len), Some(6), "the control failed: the six canaries are not listed");
        assert_eq!(read, 2, "one Canaries request read a session's redaction settings {read} times for six canaries of two sessions");
    }

    #[test]
    fn the_canaries_view_shows_no_credential_a_path_or_an_awkward_password_carries() {
        let (root, layout, _log) = rig("view-path-redacted");
        let target = root.join("watched.log");
        std::fs::write(&target, "one\n").unwrap();
        let token = ["T0", "B0", "c3VwZXJzZWNyZXRwYXRodG9rZW4"].join("/");
        let password = ["owner", "pa/ss?wo#rd9"].join(":");
        let targets = [
            format!("https://hooks.example:8443/services/{token}"),
            format!("https://{password}@host.example/health"),
            "https://host.example:8443/status?contact=ops@corp.example".to_string(),
            ["https://api.example/v1", "k9Xq2Lm7Rt", "status"].join("/"),
        ];
        for (n, address) in targets.iter().enumerate() {
            create(&layout, "s_1", &format!("probe-{n}"), &target);
            let mut canary = state::find_by_name(&layout, None, &format!("probe-{n}")).unwrap();
            canary.target_type = "http".to_string();
            canary.target = address.clone();
            state::save(&layout, Policy::default(), &canary).unwrap();
        }
        let shown = the_canaries(&layout, &|_| true, &|_| true);
        let _ = std::fs::remove_dir_all(&root);
        let by_name = |name: &str| shown["canaries"].as_array().unwrap().iter().find(|row| row["name"] == name).map(|row| row["target"].as_str().unwrap_or_default().to_string()).unwrap_or_default();
        let (path, awkward, hidden, short) = (by_name("probe-0"), by_name("probe-1"), by_name("probe-2"), by_name("probe-3"));
        assert!(!short.contains("k9Xq2Lm7Rt") && short.starts_with("https://api.example"), "a short token in a canary's path reaches a Read page: {short}");
        assert_eq!(path, "https://hooks.example:8443/...", "a page is shown more of a web canary's address than its scheme, host and port: {path}");
        assert!(!path.contains("c3VwZXJzZWNyZXRwYXRodG9rZW4"), "a webhook secret in a canary's path reaches a Read page: {path}");
        for part in ["pa/ss", "wo#rd9", "owner"] {
            assert!(!awkward.contains(part), "a password with `/`, `?` or `#` in a canary's address reaches a Read page as `{part}`: {awkward}");
        }
        assert!(!hidden.contains("corp.example") && hidden.contains("resolute canary list"), "an address with an `@` past its host is shown as though its host were known: {hidden}");
    }

    #[test]
    fn the_canaries_view_shows_no_credential_a_target_or_reason_carries() {
        let (root, layout, _log) = rig("view-redacted");
        let target = root.join("watched.log");
        std::fs::write(&target, "one\n").unwrap();
        create(&layout, "s_1", "probe", &target);
        let mut canary = state::find_by_name(&layout, None, "probe").unwrap();
        canary.target_type = "http".to_string();
        let userinfo = ["owner", "hunter2pass"].join(":");
        canary.target = format!("https://{userinfo}@host.example:8443/health?session=abcdEFGH1234zz&x=1#frag=qwertyQWERTY99");
        canary.reason = Some("stopped while it read token=supersecretvalue1234".to_string());
        state::save(&layout, Policy::default(), &canary).unwrap();
        let shown = the_canaries(&layout, &|_| true, &|_| true).to_string();
        let _ = std::fs::remove_dir_all(&root);
        assert!(shown.contains("https://host.example:8443/..."), "the control failed: the target's scheme, host and port are not shown: {shown}");
        for secret in ["hunter2pass", "abcdEFGH1234zz", "qwertyQWERTY99", "supersecretvalue1234"] {
            assert!(!shown.contains(secret), "the Canaries view, which a Read page asks for, shows `{secret}` from a canary's target or reason: {shown}");
        }
    }

    fn rig(name: &str) -> (std::path::PathBuf, Layout, Arc<DaemonLog>) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-canary-daemon-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        let layout = Layout::at(&root);
        let log = Arc::new(DaemonLog::open(&root.join("daemon.log"), false).expect("log"));
        (root, layout, log)
    }

    fn create(layout: &Layout, session: &str, name: &str, target: &std::path::Path) {
        let args: serde_json::Map<String, serde_json::Value> = [
            ("action".to_string(), json!("create")),
            ("name".to_string(), json!(name)),
            ("target_type".to_string(), json!("file")),
            ("target".to_string(), json!(target.to_str().unwrap())),
            ("interval_sec".to_string(), json!(5)),
            ("metrics".to_string(), json!(["size_bytes"])),
            (
                "completion_criteria".to_string(),
                json!(["file_stalled=99"]),
            ),
        ]
        .into_iter()
        .collect();
        crate::session::Meta {
            session_id: session.to_string(),
            state: crate::session::State::Running,
            project_path: target.parent().unwrap().display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(layout, Policy::default())
        .expect("the creating session's meta");
        actions::run(layout, Policy::default(), session, None, actions::By::Operator, &args).expect("create");
        let _ = std::fs::remove_dir_all(layout.session(session));
    }

    #[test]
    fn against_a_real_runtime_the_owner_stops_a_container_job_whose_session_record_cannot_be_read() {
        let half = "the owner stopping a container job whose session record cannot be read, against a real runtime";
        let script = "crates/resolute/ops/verify-build-image-in-container.sh";
        let Some(runtime) = crate::tools::orchestrate::runtime() else {
            crate::enforcement::may_stand_down(crate::enforcement::REQUIRE_BUILD_IMAGE, half, "neither docker nor podman is on PATH", script);
            return;
        };
        let (root, layout, _log) = rig("stop-unread-meta");
        let session = format!("s_unread_{}", std::process::id());
        let name = format!("resolute-unread-{}", std::process::id());
        let running = |name: &str| std::process::Command::new(runtime).args(["inspect", "--format", "{{.State.Running}}", name]).output().is_ok_and(|done| String::from_utf8_lossy(&done.stdout).trim() == "true");
        let started = std::process::Command::new(runtime)
            .args(["run", "-d", "--pull=never", "--label", &format!("{}={session}", crate::tools::orchestrate::SESSION_LABEL), "--name", &name, "docker.io/library/debian:12", "sleep", "300"])
            .output();
        let remove = || { let _ = std::process::Command::new(runtime).args(["rm", "-f", &name]).output(); };
        let Some(id) = started.ok().filter(|done| done.status.success()).map(|done| String::from_utf8_lossy(&done.stdout).trim().to_string()) else {
            remove();
            let _ = std::fs::remove_dir_all(&root);
            crate::enforcement::may_stand_down(crate::enforcement::REQUIRE_BUILD_IMAGE, half, "the runtime on PATH could not start a local debian:12 container for this account", script);
            return;
        };
        let pid = crate::tools::orchestrate::main_pid(&id, &root);
        if let Some(pid) = pid {
            crate::tools::jobs::a_container(&id, &session, pid);
        }
        let target = root.join("job.log");
        std::fs::write(&target, "x\n").unwrap();
        create(&layout, &session, "unread", &target);
        let mut held = state::find_by_name(&layout, None, "unread").expect("the canary");
        held.target_type = "job".to_string();
        held.target = id.clone();
        state::save(&layout, Policy::default(), &held).unwrap();
        let unread = crate::session::Meta::read(&layout, &session).is_none();
        let said = act_for_the_owner(&layout, Policy::default(), &held.id, "stop_job", None);
        let still = running(&name);
        remove();
        let _ = std::fs::remove_dir_all(&root);
        assert!(pid.is_some() && unread, "the control failed: the container has no main pid, or its session record is still readable");
        assert!(said.as_ref().is_ok_and(|said| said.contains("could not be read")), "the owner's stop of a job whose session record cannot be read was refused or did not say the record could not be read: {said:?}");
        assert!(!still, "the owner's stop left the container of a session whose record cannot be read running: {said:?}");
    }

    #[test]
    fn the_owner_stopping_a_job_canary_is_told_the_job_is_stopped_a_turn_later() {
        let (root, layout, _log) = rig("owner-stops-job-canary");
        let target = root.join("job.log");
        std::fs::write(&target, "x\n").unwrap();
        let session = format!("s_owner_stops_watch_{}", std::process::id());
        let job = format!("mcp_owner_stops_watch_{}", std::process::id());
        let running = crate::tools::jobs::a_call(&job, &session);
        create(&layout, &session, "watching-a-job", &target);
        create(&layout, &session, "watching-a-file", &target);
        let mut held = state::find_by_name(&layout, None, "watching-a-job").expect("the job canary");
        held.target_type = "job".to_string();
        held.target = job.clone();
        state::save(&layout, Policy::default(), &held).unwrap();
        let file = state::find_by_name(&layout, None, "watching-a-file").expect("the file canary");
        let for_the_job = act_for_the_owner(&layout, Policy::default(), &held.id, "stop", None);
        let for_the_file = act_for_the_owner(&layout, Policy::default(), &file.id, "stop", None);
        drop(running);
        let _ = std::fs::remove_dir_all(&root);
        assert!(for_the_file.as_ref().is_ok_and(|said| !said.contains("turn")), "the control failed: stopping a file canary spoke of its job: {for_the_file:?}");
        assert!(
            for_the_job.as_ref().is_ok_and(|said| said.contains(&job) && said.contains("at its next turn") && said.contains("the turn after that")),
            "the owner who stopped a running job's canary was not told its job is asked about at the next turn and stopped at the end of the turn after that: {for_the_job:?}"
        );
        assert!(
            for_the_job.as_ref().is_ok_and(|said| !said.contains("stopped at the end of the session's next turn")),
            "the owner was promised a stop at the end of the next turn, a turn earlier than it comes: {for_the_job:?}"
        );
        assert!(
            for_the_job.as_ref().is_ok_and(|said| said.contains("nobody is using takes no turn") && said.contains("keeps running until it ends")),
            "the owner was not told that in a session nobody is using the job keeps running: {for_the_job:?}"
        );
    }

    #[test]
    fn queued_sample_events_preserve_a_concurrent_kill_and_earlier_events() {
        let (root, layout, log) = rig("queue-kill-overlap");
        let target = root.join("build.log");
        std::fs::write(&target, "one\n").unwrap();
        let mut lost = Vec::new();
        for iteration in 0..32 {
            let name = format!("queue-overlap-{iteration}");
            create(&layout, "s_1", &name, &target);
            let id = state::find_by_name(&layout, None, &name).unwrap().id;
            let loaded = Arc::new(std::sync::Barrier::new(2));
            let changed = Arc::new(std::sync::Barrier::new(2));
            let writer = std::thread::spawn({
                let (layout, id, log, loaded, changed) = (layout.clone(), id.clone(), log.clone(), loaded.clone(), changed.clone());
                move || {
                    let mut stale = state::load(&layout, &id).unwrap();
                    loaded.wait();
                    changed.wait();
                    queue(&layout, Policy::default(), &mut stale, vec![("canary_report".into(), [("writer".into(), json!("second"))].into_iter().collect())], &log);
                }
            });
            loaded.wait();
            std::thread::sleep(std::time::Duration::from_millis(35));
            actions::run(&layout, Policy::default(), "s_1", None, actions::By::Operator, &[("action".into(), json!("kill")), ("name".into(), json!(name)), ("reason".into(), json!("operator ended it"))].into_iter().collect()).unwrap();
            let mut now = state::load(&layout, &id).unwrap();
            queue(&layout, Policy::default(), &mut now, vec![("canary_report".into(), [("writer".into(), json!("first"))].into_iter().collect())], &log);
            changed.wait();
            writer.join().unwrap();
            let after = state::load(&layout, &id).unwrap();
            let reports_kept = ["first", "second"].iter().all(|writer| after.pending.iter().filter(|event| event["type"] == "canary_report" && event["payload"]["writer"].as_str() == Some(*writer)).count() == 1);
            let terminal_kept = after.pending.iter().filter(|event| event["type"] == "canary_killed" && event["payload"]["killed_by"] == "operator" && event["payload"]["reason"] == "operator ended it").count() == 1;
            if after.status != state::KILLED || after.pending.len() != 3 || after.reason.as_deref() != Some("operator ended it") || !reports_kept || !terminal_kept { lost.push((iteration, after.to_value())); }
            state::remove(&layout, &id).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("32 controlled stale-queue/kill/queue overlaps; lost state or events: {}", lost.len());
        assert!(lost.is_empty(), "queuing a sampled report erased a kill or an earlier event in iterations {lost:?}");
    }

    #[test]
    fn a_sweep_checks_a_due_canary_and_queues_its_report() {
        let (root, layout, log) = rig("sweep");
        let target = root.join("build.log");
        std::fs::write(&target, "hello\n").unwrap();
        create(&layout, "s_1", "watch", &target);

        assert_eq!(
            sweep(&layout, Policy::default(), &log),
            1,
            "due on creation"
        );
        let after = state::find_by_name(&layout, None, "watch").unwrap();
        assert_eq!(after.checks, 1);
        assert_eq!(after.reports, 1);
        assert_eq!(after.pending.len(), 1);
        assert_eq!(after.pending[0]["type"], json!("canary_report"));

        assert_eq!(sweep(&layout, Policy::default(), &log), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_that_cannot_be_sampled_tells_its_session_once() {
        let (root, layout, log) = rig("unsampled");
        let target = root.join("build.log");
        std::fs::write(&target, "hello\n").unwrap();
        create(&layout, "s_1", "watch-unsampled", &target);
        let id = state::find_by_name(&layout, None, "watch-unsampled").unwrap().id;
        let reports = state::reports_path(&layout, &id);
        let _ = std::fs::remove_file(&reports);
        std::fs::create_dir_all(&reports).unwrap();

        sweep(&layout, Policy::default(), &log);
        let mut later = state::load(&layout, &id).unwrap();
        later.cursor.last_check_unix = 0;
        state::save(&layout, Policy::default(), &later).unwrap();
        sweep(&layout, Policy::default(), &log);

        let after = state::load(&layout, &id).unwrap();
        let told: Vec<&serde_json::Value> = after
            .pending
            .iter()
            .filter(|event| event["type"] == json!("canary_alert") && event["payload"]["alert"] == json!("cannot_be_sampled"))
            .collect();
        assert_eq!(
            told.len(),
            1,
            "a canary that cannot be sampled must tell its session once, not never and not every pass: {:?}",
            after.pending
        );
        assert!(told[0]["payload"]["alert_value"].as_str().is_some_and(|said| said.contains("could not be sampled")), "{told:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_that_recovers_and_fails_again_tells_its_session_again() {
        let (root, layout, log) = rig("unsampled-again");
        let target = root.join("build.log");
        std::fs::write(&target, "hello\n").unwrap();
        create(&layout, "s_1", "watch-again", &target);
        let id = state::find_by_name(&layout, None, "watch-again").unwrap().id;
        let reports = state::reports_path(&layout, &id);
        let due_again = || {
            let mut later = state::load(&layout, &id).unwrap();
            later.cursor.last_check_unix = 0;
            state::save(&layout, Policy::default(), &later).unwrap();
        };
        let _ = std::fs::remove_file(&reports);
        std::fs::create_dir_all(&reports).unwrap();
        sweep(&layout, Policy::default(), &log);
        std::fs::remove_dir_all(&reports).unwrap();
        due_again();
        let recovered = sweep(&layout, Policy::default(), &log);
        let _ = std::fs::remove_file(&reports);
        std::fs::create_dir_all(&reports).unwrap();
        due_again();
        sweep(&layout, Policy::default(), &log);
        let after = state::load(&layout, &id).unwrap();
        let told = after
            .pending
            .iter()
            .filter(|event| event["type"] == json!("canary_alert") && event["payload"]["alert"] == json!("cannot_be_sampled"))
            .count();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(recovered, 1, "the control failed: the canary was not sampled once its reports could be written again");
        assert_eq!(told, 2, "a canary that recovered and then could not be sampled again did not tell its session again: {:?}", after.pending);
    }

    #[test]
    fn a_killed_canary_is_no_longer_remembered_as_said() {
        let (root, layout, log) = rig("said-pruned");
        let target = root.join("build.log");
        std::fs::write(&target, "hello\n").unwrap();
        create(&layout, "s_1", "watch-pruned", &target);
        let id = state::find_by_name(&layout, None, "watch-pruned").unwrap().id;
        let reports = state::reports_path(&layout, &id);
        let _ = std::fs::remove_file(&reports);
        std::fs::create_dir_all(&reports).unwrap();
        sweep(&layout, Policy::default(), &log);
        let held = said_for(&layout);
        actions::run(&layout, Policy::default(), "s_1", None, actions::By::Operator, &[("action".into(), json!("kill")), ("name".into(), json!("watch-pruned")), ("reason".into(), json!("done with it"))].into_iter().collect()).unwrap();
        sweep(&layout, Policy::default(), &log);
        let after = said_for(&layout);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(held, 1, "the control failed: the unsampled canary was not remembered as said");
        assert_eq!(after, 0, "a killed canary is still remembered as said, so the record only grows");
    }

    #[test]
    fn a_refused_acknowledgment_keeps_the_identified_event() {
        use std::os::unix::fs::PermissionsExt;
        let (root, layout, log) = rig("ack-refused");
        let target = root.join("build.log");
        std::fs::write(&target, "hello\n").unwrap();
        create(&layout, "s_1", "watch", &target);
        assert_eq!(sweep(&layout, Policy::default(), &log), 1);
        let canary = state::find_by_name(&layout, None, "watch").unwrap();
        let handed = drain_for_session(&layout, Policy::default(), "s_1");
        assert_eq!(handed.len(), 1);
        let dir = layout.canaries().join(&canary.id);
        let was = std::fs::metadata(&dir).unwrap().permissions();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let refused = acknowledge(&layout, Policy::default(), "s_1", &handed[0].1);
        std::fs::set_permissions(&dir, was).unwrap();
        assert!(refused.is_err(), "the account bypassed the refusal: {refused:?}");
        assert_eq!(drain_for_session(&layout, Policy::default(), "s_1"), handed);
        acknowledge(&layout, Policy::default(), "s_1", &handed[0].1).unwrap();
        assert!(drain_for_session(&layout, Policy::default(), "s_1").is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_ended_sessions_notice_is_accepted_once_before_acknowledgment() {
        let (root, layout, _) = rig("notice-handoff");
        let target = root.join("build.log");
        std::fs::write(&target, "hello\n").unwrap();
        create(&layout, "s_1", "watch", &target);
        let mut canary = state::find_by_name(&layout, None, "watch").unwrap();
        canary.agent = Some("scout".into());
        canary.pending.push(sample::queued("canary_complete", sample::complete_payload(&canary, "finished", &Default::default())));
        state::save(&layout, Policy::default(), &canary).unwrap();
        let installed = layout.agents().join("scout");
        std::fs::create_dir_all(layout.agents()).unwrap();
        std::fs::write(&installed, "blocked").unwrap();
        the_session_is_gone(&layout, Policy::default(), &canary, "finished");
        let refused = state::load(&layout, &canary.id).unwrap();
        assert_eq!(refused.status, state::KILLED);
        assert_eq!(refused.pending.len(), 2);
        std::fs::remove_file(&installed).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
        REFUSED_ACK.with(|held| held.set(true));
        the_session_is_gone(&layout, Policy::default(), &canary, "finished");
        REFUSED_ACK.with(|held| held.set(false));
        assert_eq!(state::load(&layout, &canary.id).unwrap().pending.len(), 2);
        let notices = crate::agents::notices::take_for(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(notices.len(), 1);
        the_session_is_gone(&layout, Policy::default(), &canary, "finished");
        assert!(state::load(&layout, &canary.id).unwrap().pending.is_empty());
        let notices = crate::agents::notices::take_for(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(notices.len(), 1);
        the_session_is_gone(&layout, Policy::default(), &canary, "finished");
        assert!(crate::agents::notices::take_for(&layout, "scout", Policy::default()).unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_canary_that_cannot_be_read_is_named_once_rather_than_skipped_in_silence() {
        let (root, layout, log) = rig("unreadable");
        let target = root.join("watched.txt");
        std::fs::write(&target, "hello").unwrap();
        create(&layout, "s_unreadable", "watcher", &target);
        let id = state::all(&layout).remove(0).id;
        let mut told = std::collections::HashSet::new();
        say_which_cannot_be_read(&layout, &log, &mut told);
        assert!(told.is_empty(), "a readable canary was reported as unreadable: {told:?}");

        std::fs::write(state::state_path(&layout, &id), "{ not json").unwrap();
        say_which_cannot_be_read(&layout, &log, &mut told);
        say_which_cannot_be_read(&layout, &log, &mut told);
        let said = std::fs::read_to_string(root.join("daemon.log")).unwrap();
        let line = format!("canary {id} cannot be read, so it is not being watched");
        assert_eq!(said.matches(&line).count(), 1, "the unreadable canary was not named exactly once:\n{said}");
        assert!(said.contains("is not JSON"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_killed_canary_is_not_sampled() {
        let (root, layout, log) = rig("killed");
        let target = root.join("x.log");
        std::fs::write(&target, "x\n").unwrap();
        create(&layout, "s_1", "watch", &target);

        let mut c = state::find_by_name(&layout, None, "watch").unwrap();
        c.status = state::KILLED.to_string();
        state::save(&layout, Policy::default(), &c).unwrap();

        assert_eq!(sweep(&layout, Policy::default(), &log), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_session_drains_its_own_events_exactly_once() {
        let (root, layout, log) = rig("drain");
        let target = root.join("y.log");
        std::fs::write(&target, "y\n").unwrap();
        create(&layout, "s_mine", "watch", &target);
        sweep(&layout, Policy::default(), &log);

        let first = drain_for_session(&layout, Policy::default(), "s_mine");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, "canary_report");
        assert!(
            first[0].2.as_deref().and_then(crate::events::clock::epoch_from_iso8601).is_some(),
            "a queued event does not carry the time it was sampled, so the session logs it at the time it takes it up: {:?}",
            first[0].2
        );

        assert_eq!(drain_for_session(&layout, Policy::default(), "s_mine"), first);
        acknowledge(&layout, Policy::default(), "s_mine", &first[0].1).unwrap();
        let second = drain_for_session(&layout, Policy::default(), "s_mine");
        assert!(second.is_empty(), "taken once");

        sweep(&layout, Policy::default(), &log);
        assert!(drain_for_session(&layout, Policy::default(), "s_other").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_outlives_the_session_that_created_it() {
        let (root, layout, log) = rig("outlive");
        let target = root.join("z.log");
        std::fs::write(&target, "z\n").unwrap();
        create(&layout, "s_gone", "watch", &target);

        assert_eq!(sweep(&layout, Policy::default(), &log), 1);
        let after = state::find_by_name(&layout, None, "watch").unwrap();
        assert!(after.active(), "still watching with no session anywhere");
        let reports = std::fs::read_to_string(state::reports_path(&layout, &after.id)).unwrap();
        assert_eq!(reports.lines().count(), 1, "its own record is written");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn routine_samples_preserve_unheard_alerts_and_the_session_wake() {
        for kind in ["canary_alert", "canary_complete", "canary_killed"] {
            let (root, layout, log) = rig("alert-retention");
            let target = root.join("watched.log");
            std::fs::write(&target, "value\n").unwrap();
            create(&layout, "s_1", "watch", &target);
            let mut canary = state::find_by_name(&layout, None, "watch").unwrap();
            canary.pending = vec![json!({"type": kind, "payload": {"message": "act now", "killed_by": "daemon"}})];
            state::save(&layout, Policy::default(), &canary).unwrap();
            let events = (0..1001).map(|n| ("canary_report".to_string(), json!({"n": n}).as_object().unwrap().clone())).collect();
            queue(&layout, Policy::default(), &mut canary, events, &log);
            assert_eq!(canary.pending.len(), 1001);
            assert_eq!(canary.pending[0]["type"], kind);
            assert_eq!(canary.pending[1]["payload"]["n"], 1);
            assert_eq!(canary.pending[1000]["payload"]["n"], 1000);
            assert!(a_report_waits_for(&layout, "s_1"), "routine samples removed the session wake for {kind}");
            let drained = drain_for_session(&layout, Policy::default(), "s_1");
            assert!(drained.iter().any(|(event_type, _, _)| event_type == kind));
            assert!(a_report_waits_for(&layout, "s_1"));
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn a_backlog_keeps_sampling_and_preserves_its_new_alert() {
        let (root, layout, log) = rig("backlog-alert");
        let target = root.join("watched.log");
        std::fs::write(&target, "data").unwrap();
        create(&layout, "s_1", "watch", &target);
        let mut canary = state::find_by_name(&layout, None, "watch").unwrap();
        canary.alerts = vec![crate::tools::canary::AlertSpec::parse("file_deleted").unwrap()];
        canary.cursor.last_check_unix = 1;
        canary.pending = (0..1200).map(|n| json!({"type":"canary_report","payload":{"n":n}})).collect();
        state::save(&layout, Policy::default(), &canary).unwrap();
        std::fs::remove_file(target).unwrap();
        assert_eq!(sweep(&layout, Policy::default(), &log), 1, "the backlog stopped sampling");
        let kept = state::load(&layout, &canary.id).unwrap();
        assert!(kept.pending.iter().any(|event| event["type"] == "canary_alert"));
        assert!(kept.pending.iter().filter(|event| event["type"] == "canary_report").count() <= 1000);
        let logged = std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&layout)).unwrap_or_default();
        assert!(logged.contains("watch") && logged.contains("dropped") && logged.contains("canary_report"), "a drop was not logged: {logged}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_identity_save_refusal_for_events_without_an_id_keeps_and_names_them() {
        use std::os::unix::fs::PermissionsExt;
        let (root, layout, _) = rig("unidentified-events-refusal");
        let target = root.join("watched.log");
        std::fs::write(&target, "data").unwrap();
        create(&layout, "s_1", "watch", &target);
        let mut canary = state::find_by_name(&layout, None, "watch").unwrap();
        canary.pending = vec![json!({"type":"canary_report","payload":{"canary_id":canary.id}})];
        state::save(&layout, Policy::default(), &canary).unwrap();
        let dir = state::state_path(&layout, &canary.id).parent().unwrap().to_path_buf();
        let mode = std::fs::metadata(&dir).unwrap().permissions();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let handed = drain_for_session(&layout, Policy::default(), "s_1");
        std::fs::set_permissions(&dir, mode).unwrap();
        assert!(handed.is_empty(), "the account bypassed the identity-save refusal");
        assert_eq!(state::load(&layout, &canary.id).unwrap().pending.len(), 1);
        let log = std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&layout)).unwrap_or_default();
        assert!(log.contains("watch") && log.contains("1 event(s)") && log.contains("operator"), "the refusal lost its identity/count/repair: {log}");
        assert_eq!(drain_for_session(&layout, Policy::default(), "s_1").len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}
