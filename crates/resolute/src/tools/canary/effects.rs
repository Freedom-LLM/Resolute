use serde_json::{Map, Value, json};

use crate::storage::Layout;

use super::{sample::Fired, state::Canary};

type Request = (&'static str, Map<String, Value>);

fn rule_request(canary: &Canary, fired: &Fired) -> Result<Option<Request>, String> {
    let Some(rule) = canary.alerts.iter().find(|rule| rule.name() == fired.alert && rule.0.then == fired.then) else { return Ok(None); };
    if matches!(rule.0.then.as_str(), "ask_owner" | "pause" | "stop")
        && (canary.target_type != "job" || !crate::tools::jobs::job_owned_by(&canary.target, &canary.session))
    {
        return Err("The rule cannot act: it controls only the creating session's own jobs. Choose that session's background job. See the manual section \"Host measurements and actions\".".into());
    }
    match rule.0.then.as_str() {
        "tell_ai" | "tell_owner" => Ok(None),
        "ask_owner" => Ok(Some(("AskUser", [
            ("question".into(), json!(format!("Canary rule {} reported {}. Should this session stop job {}? If approved, use its normal authorized stop control. See the manual section \"Host measurements and actions\".", rule.name(), fired.alert_value, canary.target))),
            ("choices".into(), json!(["Stop the job", "Keep it running"])),
        ].into_iter().collect()))),
        "pause" | "stop" => {
            let pausing = rule.0.then == "pause";
            if pausing && (!canary.target.starts_with("bg_") && !matches!(crate::tools::jobs::kept_job_of(&canary.target, &canary.session), Some(crate::tools::jobs::Kept::Container))) {
                return Err("This job has no process group that Process can pause. Use its job kind's normal authorized control or leave it running. See the manual section \"Host measurements and actions\".".into());
            }
            let (tool, action, key) = match crate::tools::jobs::kept_job_of(&canary.target, &canary.session) {
                Some(crate::tools::jobs::Kept::Container) => ("Orchestrate", if pausing { "pause" } else { "stop" }, "container_id"),
                _ => ("Process", if pausing { "pause" } else { "kill" }, "session_id"),
            };
            Ok(Some((tool, [
                ("action".into(), json!(action)),
                (key.into(), json!(canary.target)),
            ].into_iter().collect())))
        }
        _ => Err("Choose a supported rule action. See the manual section \"Host measurements and actions\".".into()),
    }
}

const NONLIVE_REFUSAL: &str = "The canary will not run this control: its creating session is not live in this daemon. Attach to that session and use its ordinary job control. The operator can attach it. See the manual section Host measurements and actions.";

pub(super) fn prepare(layout: &Layout, canary: &Canary, fired: &Fired) -> Result<Option<Request>, String> {
    let request = rule_request(canary, fired).map_err(|why| format!("{why} The operator reviews the rule and chooses the creating session's supported job control."))?;
    if request.is_none() && matches!(fired.then.as_str(), "ask_owner" | "pause" | "stop") {
        return Err("The rule no longer matches this control. The operator reviews the current canary rules and uses its ordinary job control.".into());
    }
    if request.is_some() && !crate::daemon::registry::Registry::in_this_process(layout.root()).is_some_and(|registry| registry.canary_session_is_live(&canary.session)) {
        return Err(NONLIVE_REFUSAL.into());
    }
    Ok(request)
}

fn dispatch_canary_control(layout: &Layout, canary: &Canary, fired: &Fired, identity: &str) -> Result<(), String> {
    let Some(request) = prepare(layout, canary, fired)? else { return Ok(()) };
    let registry = crate::daemon::registry::Registry::in_this_process(layout.root()).ok_or_else(|| "The operator must attach the creating session before using its ordinary job control.".to_string())?;
    registry.request_canary_control_identified(&canary.session, &canary.id, &fired.alert, request.0, request.1, identity)
}

#[cfg(test)]
std::thread_local! { pub(crate) static READ_SESSIONS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) }; }

fn keep_refusal(layout: &Layout, policy: crate::storage::perms::Policy, canary: &Canary, identity: &str, why: &str, accepted: bool) -> Result<(), String> {
    let _held = super::state::lock_canary_state(layout, &canary.id)?;
    let mut fresh = super::state::load(layout, &canary.id)?;
    let Some(at) = fresh.pending.iter().position(|queued| queued["payload"]["canary_event_id"].as_str() == Some(identity)) else { return Ok(()) };
    let mut payload = fresh.pending[at]["payload"].as_object().cloned().unwrap_or_default();
    payload.remove("control_action");
    payload.insert("action_note".into(), why.into());
    if accepted {
        fresh.pending.remove(at);
        payload.remove("canary_event_id");
        payload.insert("alert".into(), "control_refused".into());
        payload.insert("alert_value".into(), format!("Control {identity}: {why}").into());
        payload.insert("fired_at".into(), crate::events::clock::now_iso8601().into());
        fresh.pending.push(super::sample::queued("canary_alert", payload));
    } else {
        fresh.pending[at]["payload"] = Value::Object(payload);
    }
    super::state::save(layout, policy, &fresh).map_err(|err| format!("The control refusal could not be kept: {err}. The operator repairs the canary store and retries."))?;
    crate::daemon::log::fault(layout, &format!("Canary {}: {why}", fresh.name));
    Ok(())
}

pub(crate) fn record_dispatch_failure(layout: &Layout, policy: crate::storage::perms::Policy, session: &str, identity: &str, why: &str) {
    let said = format!("The control attempt did not return a result: {why}. The operator repairs the session/tool configuration before retrying its ordinary job control.");
    for canary in super::state::all(layout).into_iter().filter(|canary| canary.session == session && canary.pending.iter().any(|queued| queued["payload"]["canary_event_id"].as_str() == Some(identity))) {
        if let Err(err) = keep_refusal(layout, policy, &canary, identity, &said, true) { crate::daemon::log::fault(layout, &err); }
    }
}

pub(crate) fn retry_pending(layout: &Layout, policy: crate::storage::perms::Policy) { retry_scoped(layout, policy, None); }

pub(crate) fn retry_for_session(layout: &Layout, policy: crate::storage::perms::Policy, session: &str) { retry_scoped(layout, policy, Some(session)); }

fn retry_scoped(layout: &Layout, policy: crate::storage::perms::Policy, session: Option<&str>) {
    let mut histories = std::collections::HashMap::new();
    for canary in super::state::all(layout).into_iter().filter(|canary| session.is_none_or(|id| canary.session == id)) {
        for queued in &canary.pending {
            let Some(payload) = queued.get("payload").and_then(Value::as_object) else { continue };
            let Some(action) = payload.get("control_action").and_then(Value::as_str) else { continue };
            let Some(identity) = payload.get("canary_event_id").and_then(Value::as_str) else { continue };
            let mut newly_read = false;
            let history = match histories.entry(canary.session.clone()) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    newly_read = true;
                    #[cfg(test)]
                    READ_SESSIONS.with(|held| held.borrow_mut().push(canary.session.clone()));
                    entry.insert(match crate::session::reading::of_session(layout, &canary.session) {
                        Ok(reading) if reading.is_whole() => Ok(reading),
                        Ok(_) => Err("Canary control history is incomplete. The operator repairs the owning session log before retrying.".to_string()),
                        Err(why) => Err(format!("Canary control history could not be read: {why}. The operator repairs the owning session log before retrying.")),
                    })
                }
            };
            let reading = match history {
                Ok(reading) => reading,
                Err(why) => {
                    if !crate::daemon::registry::Registry::in_this_process(layout.root()).is_some_and(|registry| registry.canary_session_is_live(&canary.session)) {
                        if let Err(why) = keep_refusal(layout, policy, &canary, identity, NONLIVE_REFUSAL, false) { crate::daemon::log::fault(layout, &why); }
                    } else if newly_read { crate::daemon::log::fault(layout, why); }
                    continue;
                }
            };
            if reading.events.iter().any(|event| event.event_type == "tool_call" && event.payload.get("call_id").and_then(Value::as_str) == Some(identity)) {
                if let Err(why) = crate::daemon::canaries::acknowledge(layout, policy, &canary.session, payload) { crate::daemon::log::fault(layout, &why); }
                continue;
            }
            let accepted = reading.events.iter().any(|event| event.event_type == "canary_alert" && event.payload.get("canary_event_id").and_then(Value::as_str) == Some(identity));
            let fired = Fired { alert:payload.get("alert").and_then(Value::as_str).unwrap_or_default().to_string(), then:action.to_string(), alert_value:payload.get("alert_value").and_then(Value::as_str).unwrap_or_default().to_string(), threshold:payload.get("threshold").and_then(Value::as_str).map(str::to_string) };
            let planned = if crate::daemon::registry::Registry::in_this_process(layout.root()).is_some_and(|registry| registry.canary_session_is_live(&canary.session)) {
                prepare(layout, &canary, &fired)
            } else { Err(NONLIVE_REFUSAL.into()) };
            let refused = match planned {
                Err(why) => Some(why),
                Ok(_) if !accepted => None,
                Ok(_) => dispatch_canary_control(layout, &canary, &fired, identity).err(),
            };
            if let Some(why) = refused
                && let Err(err) = keep_refusal(layout, policy, &canary, identity, &why, accepted) {
                crate::daemon::log::fault(layout, &err);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dispatch_error_replaces_its_control_with_one_deliverable_refusal() {
        let root = crate::storage::scratch::root().join(format!("canary-dispatch-refusal-{}", std::process::id()));
        let layout = Layout::at(&root);
        let mut canary = Canary::from_value(&json!({"canary_id":"c_failed","name":"watch","session":"s_owner","target_type":"job","target":"bg_work","interval_sec":5,"status":"killed","created_at":"","created_unix":1})).unwrap();
        let queued = super::super::sample::queued("canary_alert", json!({"canary_id":canary.id,"canary_name":canary.name,"control_action":"stop","alert":"runtime_over","alert_value":"runtime_sec=1"}).as_object().unwrap().clone());
        let identity = queued["payload"]["canary_event_id"].as_str().unwrap().to_string();
        canary.pending.push(queued);
        super::super::state::save(&layout, Default::default(), &canary).unwrap();
        for _ in 0..2 { record_dispatch_failure(&layout, Default::default(), &canary.session, &identity, "tool configuration refused"); }
        let kept = super::super::state::load(&layout, &canary.id).unwrap();
        assert_eq!(kept.pending.len(), 1);
        let payload = &kept.pending[0]["payload"];
        assert!(payload.get("control_action").is_none(), "a failed dispatch is still retryable");
        assert_ne!(payload["canary_event_id"], identity);
        assert_eq!(payload["alert"], "control_refused");
        assert!(payload["action_note"].as_str().unwrap().contains("operator repairs"));
        assert!(std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&layout)).unwrap().contains("tool configuration refused"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_nonlive_pending_control_keeps_its_alert_without_an_intent() {
        let root = crate::storage::scratch::root().join(format!("canary-pending-refusal-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        let owner = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, root.to_str().unwrap(), "test/model", Default::default(), None, None, None, None).unwrap();
        assert!(crate::session::reading::of_session(&layout, owner.id()).unwrap().is_whole());
        let mut canary = Canary::from_value(&json!({"canary_id":"c_pending","name":"watch","session":owner.id(),"target_type":"job","target":"bg_work","interval_sec":5,"status":"active","created_at":"","created_unix":1})).unwrap();
        let queued = super::super::sample::queued("canary_alert", json!({"canary_id":canary.id,"canary_name":canary.name,"control_action":"stop","alert":"runtime_over","alert_value":"runtime_sec=1"}).as_object().unwrap().clone());
        let identity = queued["payload"]["canary_event_id"].clone();
        canary.pending.push(queued);
        super::super::state::save(&layout, Default::default(), &canary).unwrap();
        retry_for_session(&layout, Default::default(), &canary.session);
        let kept = super::super::state::load(&layout, &canary.id).unwrap();
        assert_eq!(kept.pending.len(), 1);
        let payload = &kept.pending[0]["payload"];
        assert_eq!(payload["canary_event_id"], identity);
        assert!(payload.get("control_action").is_none(), "a nonlive control remains for later");
        assert!(payload["action_note"].as_str().unwrap().contains("Attach to that session and use its ordinary job control"), "a nonlive owner lost its attach refusal: {payload}");
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_session_retry_reads_a_failed_history_once() {
        let root = crate::storage::scratch::root().join(format!("canary-failed-history-{}", std::process::id()));
        let layout = Layout::at(&root);
        let mut canary = Canary::from_value(&json!({"canary_id":"c_history","name":"watch","session":"s_absent","target_type":"job","target":"bg_work","interval_sec":5,"status":"active","created_at":"","created_unix":1})).unwrap();
        for alert in ["first", "second"] {
            canary.pending.push(super::super::sample::queued("canary_alert", json!({"canary_id":canary.id,"canary_name":canary.name,"control_action":"stop","alert":alert,"alert_value":"runtime_sec=1"}).as_object().unwrap().clone()));
        }
        let history = layout.session_events(&canary.session);
        std::fs::create_dir_all(history.parent().unwrap()).unwrap();
        std::fs::write(&history, "unreadable record\n").unwrap();
        assert!(!crate::session::reading::of_session(&layout, &canary.session).unwrap().is_whole(), "the control supplied a whole history");
        super::super::state::save(&layout, Default::default(), &canary).unwrap();
        READ_SESSIONS.with(|held| held.borrow_mut().clear());
        retry_for_session(&layout, Default::default(), &canary.session);
        let reads = READ_SESSIONS.with(|held| held.borrow().len());
        assert!(reads > 0, "the control did not attempt its history read");
        assert_eq!(reads, 1, "one failed history was read for each intent");
        let kept = super::super::state::load(&layout, &canary.id).unwrap();
        assert_eq!(kept.pending.len(), 2);
        assert!(kept.pending.iter().all(|queued| queued["payload"].get("control_action").is_none()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_session_retry_never_reads_another_sessions_log() {
        let root = crate::storage::scratch::root().join(format!("canary-retry-scope-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(&root);
        for session in ["s_own", "s_other"] {
            let mut canary = Canary::from_value(&json!({"canary_id":format!("c_{session}"),"name":"watch","session":session,"target_type":"job","target":"bg_work","interval_sec":5,"status":"active","created_at":"","created_unix":1})).unwrap();
            canary.pending.push(super::super::sample::queued("canary_alert", json!({"canary_id":canary.id,"control_action":"stop","alert":"runtime_over","alert_value":"runtime_sec=1"}).as_object().unwrap().clone()));
            super::super::state::save(&layout, Default::default(), &canary).unwrap();
        }
        READ_SESSIONS.with(|held| held.borrow_mut().clear());
        retry_for_session(&layout, Default::default(), "s_own");
        let reads = READ_SESSIONS.with(|held| held.borrow().clone());
        assert!(reads.iter().any(|session| session == "s_own"), "the own-session control did not measure a read");
        assert!(!reads.iter().any(|session| session == "s_other"), "a session parsed foreign logs: {reads:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn actions_name_only_the_creating_sessions_job_and_keep_the_direct_tool() {
        let session = format!("s_controls_{}_{:?}", std::process::id(), std::thread::current().id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let mut cleanup = crate::sandbox::kill::session_processes_scoped(&session);
        let id = crate::tools::process::spawn("exec sleep 30", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let value = json!({"canary_id":"c_control", "name":"work", "session":session, "target_type":"job", "target":id, "interval_sec":5, "status":"active", "created_at":"", "created_unix":1});
        let mut canary = Canary::from_value(&value).unwrap();
        for action in ["tell_ai", "tell_owner", "ask_owner", "pause", "stop"] {
            canary.alerts = vec![super::super::AlertSpec::parse(&format!("runtime_over=0 => {action}")).unwrap()];
            let fired = Fired { alert:"runtime_over".into(), then:action.into(), alert_value:"runtime_sec=1".into(), threshold:Some("0".into()) };
            let planned = rule_request(&canary, &fired).unwrap();
            match action {
                "tell_ai" | "tell_owner" => assert!(planned.is_none()),
                "ask_owner" => {
                    assert_eq!(planned.unwrap().0, "AskUser");
                    canary.session = "s_elsewhere".into();
                    assert!(rule_request(&canary, &fired).unwrap_err().contains("only the creating session"));
                    canary.session = session.clone();
                }
                "pause" | "stop" => {
                    let (tool, args) = planned.unwrap();
                    assert_eq!(tool, "Process");
                    assert_eq!(args["session_id"], json!(id));
                    assert_eq!(args["action"], json!(if action == "pause" { "pause" } else { "kill" }));
                    assert_eq!(crate::tools::action_class(tool, args["action"].as_str()), crate::tools::action_class("Process", Some("kill")));
                    let outcome = crate::tools::exec::run(tool, &Value::Object(args.clone()), std::path::Path::new("."));
                    assert!(outcome.success, "{action}: {:?}", outcome.error);
                    assert!(outcome.result.get("reason").is_none());
                    assert!(!args.contains_key("reason"));
                    if action == "pause" {
                        assert!(crate::tools::jobs::running_now(&id).unwrap().alive);
                        let resumed = crate::tools::exec::run("Process", &json!({"action":"resume", "session_id":id}), std::path::Path::new("."));
                        assert!(resumed.success, "{:?}", resumed.error);
                    }
                    canary.session = "s_elsewhere".into();
                    assert!(rule_request(&canary, &fired).unwrap_err().contains("only the creating session"));
                    canary.session = session.clone();
                }
                _ => unreachable!(),
            }
        }
        cleanup.release_owned_processes();
    }
}
