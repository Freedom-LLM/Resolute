use super::schedule::Wake;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const WAITING_FILE: &str = "waiting_wakes.jsonl";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replay {
    Task { task_id: String },
    Preload { reason: String },
    PreloadFromSession { reason: String, source_session: String },
    Device { reason: String, wake_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub wake: Wake,
    pub cwd: PathBuf,
    pub replay: Replay,
    pub priority: i64,
    pub causal_depth: u32,
}

fn wake_json(wake: &Wake) -> Value {
    let fields = match wake {
        Wake::PlatformMessage { platform, from } => json!({"platform": platform, "from": from}),
        Wake::AgentMessage { from, depth } => json!({"from": from, "depth": depth}),
        Wake::TaskAssigned { by, depth } => json!({"by": by, "depth": depth}),
        Wake::HookFired { hook } => json!({"hook": hook}),
        Wake::SkillTriggered { skill, path } => json!({"skill": skill, "path": path}),
        Wake::CronFired { expression } => json!({"expression": expression}),
        Wake::ExternalEvent { producer } => json!({"producer": producer}),
    };
    json!({"cause": wake.as_str(), "fields": fields})
}

fn wake_from(value: &Value) -> Option<Wake> {
    let fields = value.get("fields")?;
    let text = |key: &str| Some(fields.get(key)?.as_str()?.to_string());
    Some(match value.get("cause")?.as_str()? {
        Wake::PLATFORM_MESSAGE => Wake::PlatformMessage {
            platform: text("platform")?,
            from: text("from")?,
        },
        "agent_message" => Wake::AgentMessage { from: text("from")?, depth: fields.get("depth").and_then(Value::as_u64).and_then(|depth| u32::try_from(depth).ok()).unwrap_or(super::admission::MAX_WAKE_DEPTH) },
        "task_assigned" => Wake::TaskAssigned { by: text("by")?, depth: fields.get("depth").and_then(Value::as_u64).and_then(|depth| u32::try_from(depth).ok()).unwrap_or(super::admission::MAX_WAKE_DEPTH) },
        "hook_fired" => Wake::HookFired { hook: text("hook")? },
        "skill_triggered" => Wake::SkillTriggered {
            skill: text("skill")?,
            path: text("path")?,
        },
        "cron_fired" => Wake::CronFired {
            expression: text("expression")?,
        },
        "external_event" => Wake::ExternalEvent {
            producer: text("producer")?,
        },
        _ => return None,
    })
}

fn encode_waiting(waiting: &Waiting) -> String {
    let replay = match &waiting.replay {
        Replay::Task { task_id } => json!({"task_id": task_id}),
        Replay::Preload { reason } => json!({"reason": reason}),
        Replay::PreloadFromSession { reason, source_session } => json!({"reason": reason, "source_session": source_session}),
        Replay::Device { reason, wake_id } => json!({"reason": reason, "device_wake_id": wake_id}),
    };
    let line = json!({
        "wake": wake_json(&waiting.wake),
        "cwd": waiting.cwd.display().to_string(),
        "replay": replay,
        "priority": waiting.priority,
        "causal_depth": waiting.causal_depth,
    });
    format!("{line}\n")
}

fn decode_waiting(line: &str) -> Option<Waiting> {
    let value: Value = serde_json::from_str(line).ok()?;
    let replay = value.get("replay")?;
    let replay = match (
        replay.get("task_id").and_then(Value::as_str),
        replay.get("reason").and_then(Value::as_str),
    ) {
        (Some(task_id), _) => Replay::Task {
            task_id: task_id.to_string(),
        },
        (None, Some(reason)) => match replay.get("device_wake_id").and_then(Value::as_str) {
            Some(wake_id) => Replay::Device { reason: reason.to_string(), wake_id: wake_id.to_string() },
            None => match replay.get("source_session") {
                None|Some(Value::Null)=>Replay::Preload {reason:reason.to_string()},
                Some(source)=>Replay::PreloadFromSession {reason:reason.to_string(),source_session:source.as_str()?.to_string()},
            },
        },
        (None, None) => return None,
    };
    let typed_depth = match value.get("causal_depth") {
        Some(depth) => depth.as_u64().and_then(|depth| u32::try_from(depth).ok())?,
        None => 0,
    };
    let mut waiting = Waiting { causal_depth: typed_depth,
        wake: wake_from(value.get("wake")?)?,
        cwd: PathBuf::from(value.get("cwd")?.as_str()?),
        replay,
        priority: value.get("priority").and_then(Value::as_i64).unwrap_or(0),
    };
    normalize(&mut waiting).ok()?;
    Some(waiting)
}

pub(crate) fn normalize(waiting: &mut Waiting) -> Result<(), String> {
    let (reason,typed_source)=match &waiting.replay {
        Replay::Preload {reason}=>(reason,None),
        Replay::PreloadFromSession {reason,source_session}=>(reason,Some(source_session)),
        _=>return Ok(()),
    };
    let (old_depth,human)=super::wake::reason_and_depth(reason)?;
    let legacy_source=super::wake::source_of_reason(reason)?;
    let source=match typed_source {
        Some(source) if source.is_empty()=>return Err("The held wake's source session is empty; the operator must repair the waiting record".into()),
        Some(source) if legacy_source.as_ref().is_some_and(|legacy|legacy!=source)=>return Err("The held wake has conflicting source sessions; the operator must repair the waiting record".into()),
        Some(source)=>Some(source.clone()),
        None=>legacy_source,
    };
    waiting.causal_depth=waiting.causal_depth.max(old_depth);
    waiting.replay=match source {
        Some(source_session)=>Replay::PreloadFromSession {reason:human,source_session},
        None=>Replay::Preload {reason:human},
    };
    Ok(())
}

fn waiting_path(layout: &crate::storage::Layout, agent: &str) -> Option<PathBuf> {
    Some(super::identity::install_dir(layout, agent)?.join(WAITING_FILE))
}

pub struct Held {
    pub waiting: Vec<Waiting>,
    pub unreadable: Vec<String>,
}

struct StoredHeld {
    waiting: Vec<Waiting>,
    unreadable: Vec<String>,
    timing: std::collections::BTreeMap<String, (u64, bool)>,
}

fn read_waiting(path: &std::path::Path) -> std::io::Result<StoredHeld> {
    let text = match crate::storage::atomic::read_regular_text(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    let mut held = StoredHeld {
        waiting: Vec::new(),
        unreadable: Vec::new(),
        timing: Default::default(),
    };
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match decode_waiting(line) {
            Some(waiting) => {
                let value: Value = serde_json::from_str(line).unwrap_or(Value::Null);
                let since = value.get("held_since").and_then(Value::as_u64).unwrap_or_else(|| std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|t| t.as_secs()).unwrap_or_else(super::wake::epoch_now));
                let noticed = value.get("hour_notice").and_then(Value::as_bool).unwrap_or(false);
                held.timing.insert(encode_waiting(&waiting), (since, noticed));
                held.waiting.push(waiting);
            },
            None => held.unreadable.push(line.to_string()),
        }
    }
    Ok(held)
}

fn write_waiting(
    path: &std::path::Path,
    held: &StoredHeld,
    policy: crate::storage::perms::Policy,
) -> std::io::Result<()> {
    let mut body = String::new();
    for waiting in &held.waiting {
        let key = encode_waiting(waiting);
        let (since, noticed) = held.timing.get(&key).copied().unwrap_or((super::wake::epoch_now(), false));
        let mut value: Value = serde_json::from_str(&key).map_err(std::io::Error::other)?;
        value["held_since"] = json!(since);value["hour_notice"] = json!(noticed);
        body.push_str(&format!("{value}\n"));
    }
    for line in &held.unreadable {
        body.push_str(line);
        body.push('\n');
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::storage::atomic::write_replace(
        path,
        body.as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    )
}

fn held_for(
    layout: &crate::storage::Layout,
    agent: &str,
    path: &std::path::Path,
) -> crate::storage::lock::Guard {
    let guard = crate::storage::lock::exclusive(path);
    if !guard.was_taken() {
        crate::daemon::log::note(
            layout,
            &format!(
                "the wakes held for `{agent}` could not be claimed, so a wake being held and \
                 one being taken at once can overwrite each other: a held wake is lost or \
                 runs twice."
            ),
        );
    }
    guard
}

pub fn hold_wake(
    layout: &crate::storage::Layout,
    agent: &str,
    mut waiting: Waiting,
    policy: crate::storage::perms::Policy,
) -> Result<(), String> {
    normalize(&mut waiting)?;
    let path = waiting_path(layout, agent)
        .ok_or_else(|| format!("`{agent}` is not a name a waiting wake can be kept under"))?;
    let _held = held_for(layout, agent, &path);
    if !_held.was_taken() { return Err(format!("{} could not be claimed; its held wakes remain unchanged", path.display())); }
    let mut held = read_waiting(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    if held.waiting.contains(&waiting) {
        return Ok(());
    }
    held.timing.insert(encode_waiting(&waiting), (super::wake::epoch_now(), false));
    held.waiting.push(waiting);
    write_waiting(&path, &held, policy).map_err(|err| format!("{}: {err}", path.display()))
}

pub(crate) fn has_device(layout: &crate::storage::Layout, agent: &str, wake_id: &str) -> Result<bool, String> {
    let path = waiting_path(layout, agent).ok_or_else(|| "The queued device wake names no valid agent".to_string())?;
    let guard = held_for(layout, agent, &path);
    if !guard.was_taken() { return Err(format!("{} could not be claimed while recovering a device wake", path.display())); }
    let held = read_waiting(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !held.unreadable.is_empty() { return Err(format!("{} contains a waiting wake that could not be read", path.display())); }
    Ok(held.waiting.iter().any(|waiting| matches!(&waiting.replay, Replay::Device { wake_id: id, .. } if id == wake_id)))
}

pub(crate) fn discard_device(layout: &crate::storage::Layout, agent: &str, wake_id: &str, policy: crate::storage::perms::Policy) -> Result<(), String> {
    let Some(path) = waiting_path(layout, agent) else { return Ok(()); };
    let _held = held_for(layout, agent, &path);
    if !_held.was_taken() { return Err(format!("{} could not be claimed; its held wakes remain unchanged", path.display())); }
    let mut held = read_waiting(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let before = held.waiting.len();
    held.waiting.retain(|waiting| !matches!(&waiting.replay, Replay::Device { wake_id: id, .. } if id == wake_id));
    if held.waiting.len() != before { write_waiting(&path, &held, policy).map_err(|err| format!("{}: {err}", path.display()))?; }
    Ok(())
}

pub fn take_next(
    layout: &crate::storage::Layout,
    agent: &str,
    policy: crate::storage::perms::Policy,
) -> Result<Option<Waiting>, String> {
    let Some(path) = waiting_path(layout, agent) else {
        return Ok(None);
    };
    let _held = held_for(layout, agent, &path);
    if !_held.was_taken() { return Err(format!("{} could not be claimed; its held wakes remain unchanged", path.display())); }
    let mut held = read_waiting(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    if held.waiting.is_empty() {
        return Ok(None);
    }
    let Some(at) = held
        .waiting
        .iter()
        .enumerate()
        .filter(|(_, waiting)| runnable(agent, waiting))
        .max_by_key(|(at, waiting)| (waiting.priority, std::cmp::Reverse(*at)))
        .map(|(at, _)| at) else { return Ok(None); };
    let next = held.waiting.remove(at);
    write_waiting(&path, &held, policy).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Some(next))
}

fn runnable(agent: &str, waiting: &Waiting) -> bool {
    !(super::inflight::message_readers_open(agent) > 0
        && matches!(waiting.wake, Wake::AgentMessage { .. })
        && matches!(waiting.replay, Replay::Preload { .. }|Replay::PreloadFromSession { .. }))
}

pub(crate) fn ready_for_clock(layout: &crate::storage::Layout, agent: &str, policy: crate::storage::perms::Policy) -> Result<bool, String> {
    let Some(path) = waiting_path(layout, agent) else { return Ok(false); };
    let guard = held_for(layout, agent, &path);
    if !guard.was_taken() { return Err(format!("{} could not be claimed; its held wakes remain unchanged", path.display())); }
    let mut held = read_waiting(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let now = super::wake::epoch_now();
    let mut changed = false;
    for waiting in &held.waiting {
        if runnable(agent, waiting) { continue; }
        let key = encode_waiting(waiting);
        let timing = held.timing.entry(key).or_insert((now, false));
        if !timing.1 && now.saturating_sub(timing.0) >= 3600 {
            let text = format!("An agent message has waited for at least an hour behind an open session of `{agent}`. It remains queued until that session takes it or ends. Run `resolute agent status {agent}` to inspect it, attach to continue the session, or deliberately end it with `resolute end <session-id>`.");
            let notice_key = crate::events::log::sha256_hex(format!("{}\n{}", timing.0, encode_waiting(waiting)).as_bytes());
            super::notices::file_once_for_held_wake(layout, agent, &notice_key, &text, policy)?;
            timing.1 = true;changed = true;
        }
    }
    if changed { write_waiting(&path, &held, policy).map_err(|err| format!("{}: {err}", path.display()))?; }
    Ok(held.waiting.iter().any(|waiting| runnable(agent, waiting)))
}

pub fn waiting_for(layout: &crate::storage::Layout, agent: &str) -> Result<Held, String> {
    let Some(path) = waiting_path(layout, agent) else {
        return Ok(Held {
            waiting: Vec::new(),
            unreadable: Vec::new(),
        });
    };
    read_waiting(&path).map(|held| Held { waiting: held.waiting, unreadable: held.unreadable }).map_err(|err| format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig(tag: &str) -> crate::storage::Layout {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-waiting-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agents").join("scout")).unwrap();
        crate::storage::Layout::at(&dir)
    }

    fn waiting(wake: Wake, replay: Replay, priority: i64) -> Waiting {
        Waiting { causal_depth: 0,
            wake,
            cwd: PathBuf::from("/work/app"),
            replay,
            priority,
        }
    }

    #[test]
    fn a_running_agents_message_wake_stays_held_while_other_work_can_run() {
        let layout = rig("running-message");
        let policy = crate::storage::perms::Policy::default();
        hold_wake(&layout, "heldrunning", waiting(Wake::AgentMessage { from: "peer".into(), depth: 1 }, Replay::Preload { reason: "message".into() }, 9), policy).unwrap();
        let running = super::super::inflight::session_opened("heldrunning");
        assert!(take_next(&layout, "heldrunning", policy).unwrap().is_none(), "a second session took the running recipient's message wake");
        assert_eq!(waiting_for(&layout, "heldrunning").unwrap().waiting.len(), 1);
        hold_wake(&layout, "heldrunning", waiting(Wake::CronFired { expression: "* * * * *".into() }, Replay::Preload { reason: "clock".into() }, 0), policy).unwrap();
        assert!(matches!(take_next(&layout, "heldrunning", policy).unwrap().unwrap().wake, Wake::CronFired { .. }));
        drop(running);
        assert!(matches!(take_next(&layout, "heldrunning", policy).unwrap().unwrap().wake, Wake::AgentMessage { .. }));
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("held message measured across running, other wake, and ended session");
    }

    #[test]
    fn a_waiting_reader_without_its_lock_leaves_work_for_the_owner() {
        let layout = rig("refused-reader-42");
        let policy = crate::storage::perms::Policy::default();
        hold_wake(&layout, "scout", waiting(Wake::CronFired { expression: "* * * * *".into() }, Replay::Preload { reason: "clock".into() }, 0), policy).unwrap();
        let path = waiting_path(&layout, "scout").unwrap();
        let lock = path.with_file_name(crate::storage::lock::lock_name_of(WAITING_FILE));
        std::fs::remove_file(&lock).unwrap();std::fs::create_dir(&lock).unwrap();
        assert!(take_next(&layout, "scout", policy).is_err(), "unclaimed reader acted on held work");
        assert_eq!(waiting_for(&layout, "scout").unwrap().waiting.len(), 1);
        std::fs::remove_dir(&lock).unwrap();
        assert!(take_next(&layout, "scout", policy).unwrap().is_some());
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("held-wake lock refusal measured without privilege-dependent permissions");
    }

    #[test]
    fn only_runnable_held_wakes_dispatch_and_hour_old_message_reports_once() {
        let layout = rig("idle-hour-42");
        let policy = crate::storage::perms::Policy::default();
        let message = waiting(Wake::AgentMessage { from: "peer".into(), depth: 1 }, Replay::Preload { reason: "message".into() }, 0);
        hold_wake(&layout, "scout", message, policy).unwrap();
        let running = super::super::inflight::session_opened("scout");
        assert!(!ready_for_clock(&layout, "scout", policy).unwrap());
        assert!(super::super::notices::take_for(&layout, "scout", policy).unwrap().is_empty());
        let path = waiting_path(&layout, "scout").unwrap();
        let mut row: serde_json::Value = serde_json::from_str(std::fs::read_to_string(&path).unwrap().trim()).unwrap();
        row["held_since"] = json!(super::super::wake::epoch_now().saturating_sub(3601));
        std::fs::write(&path, format!("{row}\n")).unwrap();
        let before_notice = std::fs::read_to_string(&path).unwrap();
        assert!(!ready_for_clock(&layout, "scout", policy).unwrap());
        assert!(!ready_for_clock(&layout, "scout", policy).unwrap());
        let notices = super::super::notices::take_for(&layout, "scout", policy).unwrap();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].text.contains("hour") && notices[0].text.contains("resolute agent status scout"));
        std::fs::write(&path, before_notice).unwrap();
        assert!(!ready_for_clock(&layout, "scout", policy).unwrap());
        assert!(super::super::notices::take_for(&layout, "scout", policy).unwrap().is_empty());
        hold_wake(&layout, "scout", waiting(Wake::CronFired { expression: "* * * * *".into() }, Replay::Preload { reason: "clock".into() }, 0), policy).unwrap();
        assert!(ready_for_clock(&layout, "scout", policy).unwrap());
        assert!(matches!(take_next(&layout, "scout", policy).unwrap().unwrap().wake, Wake::CronFired { .. }));
        drop(running);
        assert!(ready_for_clock(&layout, "scout", policy).unwrap());
        assert!(take_next(&layout, "scout", policy).unwrap().is_some());
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("clock selection measured before/after hour, repeated sweep, mixed work and session close");
    }

    #[test]
    fn every_cause_survives_being_written_and_read_back() {
        for wake in [
            Wake::PlatformMessage {
                platform: "slack".into(),
                from: "U1".into(),
            },
            Wake::AgentMessage { from: "coo".into(), depth: 0 },
            Wake::TaskAssigned { by: "operator".into(), depth: 0 },
            Wake::HookFired { hook: "guard".into() },
            Wake::SkillTriggered {
                skill: "pdf".into(),
                path: "a.pdf".into(),
            },
            Wake::CronFired {
                expression: "0 9 * * *".into(),
            },
            Wake::ExternalEvent {
                producer: "camera".into(),
            },
        ] {
            let held = waiting(wake, Replay::Preload { reason: "r".into() }, 0);
            assert_eq!(decode_waiting(&encode_waiting(&held)), Some(held));
        }
    }

    #[test]
    fn the_most_urgent_waits_least_and_equals_keep_their_order() {
        let layout = rig("order");
        let policy = crate::storage::perms::Policy::default();
        for (id, priority) in [("t_1", 0), ("t_2", 3), ("t_3", 3)] {
            hold_wake(
                &layout,
                "scout",
                waiting(
                    Wake::TaskAssigned { by: "coo".into(), depth: 0 },
                    Replay::Task { task_id: id.into() },
                    priority,
                ),
                policy,
            )
            .unwrap();
        }
        let order: Vec<Replay> = std::iter::from_fn(|| take_next(&layout, "scout", policy).unwrap())
            .map(|w| w.replay)
            .collect();
        assert_eq!(
            order,
            ["t_2", "t_3", "t_1"]
                .map(|id| Replay::Task { task_id: id.into() })
                .to_vec()
        );
    }

    #[test]
    fn a_line_that_does_not_read_is_kept_not_dropped() {
        let layout = rig("garbled");
        let policy = crate::storage::perms::Policy::default();
        let file = waiting_path(&layout, "scout").unwrap();
        std::fs::write(&file, "{ not a wake\n").unwrap();
        hold_wake(
            &layout,
            "scout",
            waiting(Wake::HookFired { hook: "h".into() }, Replay::Preload { reason: "r".into() }, 0),
            policy,
        )
        .unwrap();
        assert!(take_next(&layout, "scout", policy).unwrap().is_some());
        let left = waiting_for(&layout, "scout").unwrap();
        assert!(left.waiting.is_empty());
        assert_eq!(left.unreadable, vec!["{ not a wake".to_string()]);
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check};

    #[test]
    fn waiting_work_refuses_a_fifo() {
        check(b"", |path| read_waiting(path).map(|held| assert!(held.waiting.is_empty())).map_err(|why| why.to_string()));
    }

}
