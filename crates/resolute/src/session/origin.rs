use std::collections::{BTreeMap, BTreeSet};
use std::io;
use serde_json::{Map, Value};
use crate::storage::Layout;

#[derive(Clone, Debug, Default)]
pub(crate) struct SafetyOrigin {
    pub roots: BTreeSet<String>,
    pub hardware: bool,
    pub direct_hardware: bool,
    pub hardware_sources: BTreeSet<String>,
    pub unknown_sources: BTreeMap<String, String>,
}

thread_local! {
    static SOURCES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) struct SourceScope(Vec<String>);
impl Drop for SourceScope {
    fn drop(&mut self) { SOURCES.with(|sources| *sources.borrow_mut() = std::mem::take(&mut self.0)); }
}

pub(crate) fn source_scope(sources: impl IntoIterator<Item = String>) -> SourceScope {
    SOURCES.with(|held| {
        let previous = held.borrow().clone();
        held.borrow_mut().extend(sources);
        SourceScope(previous)
    })
}

fn valid_session(id: &str) -> bool {
    id.starts_with("s_") && id.len() <= 128 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn unread_origin(why: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("The session's safety origin cannot be verified ({why}); safety actions are refused. Start a new session directly to act on a safety device."))
}

fn merge_safety_origin(origin: &mut SafetyOrigin, inherited: SafetyOrigin) {
    origin.hardware |= inherited.hardware;
    origin.roots.extend(inherited.roots);
    origin.hardware_sources.extend(inherited.hardware_sources);
    origin.unknown_sources.extend(inherited.unknown_sources);
}

fn unknown_source(source: &str, why: io::Error) -> SafetyOrigin {
    let mut origin=SafetyOrigin::default();
    if valid_session(source) { origin.roots.insert(source.to_string()); }
    origin.unknown_sources.insert(source.to_string(),why.to_string());
    origin
}

fn source_origin(layout: &Layout, source: &str) -> SafetyOrigin {
    recorded_origin(layout,source).unwrap_or_else(|why| unknown_source(source,why))
}

fn safety_source_ids(value: &Value) -> io::Result<BTreeSet<String>> {
    value.as_array().ok_or_else(|| unread_origin("invalid source list"))?.iter().map(|value| {
        value.as_str().filter(|id|valid_session(id)).map(str::to_string).ok_or_else(||unread_origin("invalid source session"))
    }).collect()
}

fn read_claims(origin: &mut SafetyOrigin, value: &Map<String,Value>) -> io::Result<()> {
    if let Some(sources)=value.get("hardware_sources") { origin.hardware_sources.extend(safety_source_ids(sources)?); }
    if let Some(unknown)=value.get("safety_unknown_sources").or_else(||value.get("unknown_sources")) {
        let unknown:BTreeMap<String,String>=serde_json::from_value(unknown.clone()).map_err(unread_origin)?;
        if unknown.values().any(String::is_empty) { return Err(unread_origin("missing unknown-origin reason")); }
        origin.unknown_sources.extend(unknown);
    }
    origin.hardware |= !origin.hardware_sources.is_empty();
    Ok(())
}

fn recorded_hardware_root(layout: &Layout,id: &str) -> bool {
    use std::io::BufRead;
    let Ok(file)=crate::storage::atomic::open_regular_file(&layout.session_events(id), false) else { return false; };
    for line in std::io::BufReader::new(file).lines() {
        let Ok(line)=line else { return false; };
        if line.trim().is_empty() { continue; }
        let Ok(event)=crate::events::Event::from_json(&line) else { return false; };
        if event.session!=id { return false; }
        if event.event_type=="session_start" {
            return event.payload.get("wake_reason").and_then(Value::as_str)==Some(crate::sandbox::tiers::HARDWARE_WAKE);
        }
    }
    false
}

pub(crate) fn recorded_origin(layout: &Layout, id: &str) -> io::Result<SafetyOrigin> {
    read_origin(layout,id,&mut BTreeSet::new())
}

fn read_origin(layout: &Layout, id: &str, seen: &mut BTreeSet<String>) -> io::Result<SafetyOrigin> {
    if !valid_session(id) || seen.len()>=64 || !seen.insert(id.to_string()) { return Err(unread_origin("an invalid or cyclic session chain")); }
    use std::io::BufRead;
    let file=crate::storage::atomic::open_regular_file(&layout.session_events(id), false).map_err(unread_origin)?;
    let mut start=None;
    let mut received=SafetyOrigin::default();
    for line in std::io::BufReader::new(file).lines() {
        let line=line.map_err(unread_origin)?;
        if line.trim().is_empty() { continue; }
        let event=crate::events::Event::from_json(&line).map_err(unread_origin)?;
        if event.session!=id { return Err(unread_origin("a foreign session record")); }
        if event.event_type=="session_start" {
            crate::events::validate(&event).map_err(unread_origin)?;
            start=Some(event.payload);
        } else if event.event_type==crate::agents::comms::MESSAGE_EVENT {
            received.hardware|=event.payload.get("originated_from_hardware_wake").and_then(Value::as_bool)==Some(true);
            if let Some(roots)=event.payload.get("safety_roots") { received.roots.extend(safety_source_ids(roots)?); }
            read_claims(&mut received,&event.payload)?;
        }
    }
    let start=start.ok_or_else(||unread_origin("a missing session start"))?;
    let direct_hardware=start.get("wake_reason").and_then(Value::as_str)==Some(crate::sandbox::tiers::HARDWARE_WAKE);
    let mut origin=SafetyOrigin {
        direct_hardware,
        hardware:direct_hardware || start.get("originated_from_hardware_wake").and_then(Value::as_bool)==Some(true),
        ..SafetyOrigin::default()
    };
    if origin.direct_hardware { origin.hardware_sources.insert(id.to_string()); }
    merge_safety_origin(&mut origin,received);
    if let Some(roots)=start.get("safety_roots") {
        let roots=safety_source_ids(roots)?;
        if roots.is_empty() { return Err(unread_origin("empty safety roots")); }
        origin.roots.extend(roots);
    }
    read_claims(&mut origin,&start)?;
    if let Some(parent)=start.get("parent_session").and_then(Value::as_str) {
        let inherited=read_origin(layout,parent,seen).unwrap_or_else(|why|unknown_source(parent,why));
        merge_safety_origin(&mut origin,inherited);
    }
    let sidecar=layout.session(id).join("safety-origin.json");
    match crate::storage::atomic::read_regular(sidecar) {
        Ok(bytes)=>{
            let value:Value=serde_json::from_slice(&bytes).map_err(unread_origin)?;
            let roots=safety_source_ids(&value["roots"])?;
            if roots.is_empty() { return Err(unread_origin("empty carried roots")); }
            origin.roots.extend(roots);
            origin.hardware|=value["hardware"].as_bool().ok_or_else(||unread_origin("missing hardware origin"))?;
            read_claims(&mut origin,value.as_object().ok_or_else(||unread_origin("invalid carried origin"))?)?;
        }
        Err(why) if why.kind()==io::ErrorKind::NotFound=>{},
        Err(why)=>return Err(unread_origin(why)),
    }
    if !start.contains_key("safety_roots")
        && matches!(start.get("wake_reason").and_then(Value::as_str),Some("agent_message"|"task_assigned"|"hook_fired"|"skill_triggered"))
    { origin.unknown_sources.insert(id.to_string(),"a legacy causal wake has no recorded source".into()); }
    if origin.roots.is_empty() { origin.roots.insert(id.to_string()); }
    if origin.hardware && origin.hardware_sources.is_empty() {
        origin.hardware_sources.extend(origin.roots.iter().filter(|root|recorded_hardware_root(layout,root)).cloned());
    }
    seen.remove(id);
    Ok(origin)
}

pub(crate) fn stamp_start(layout: &Layout, id: &str, payload: &mut Map<String,Value>) -> io::Result<()> {
    let mut sources=SOURCES.with(|sources|sources.borrow().clone());
    if let Some(parent)=payload.get("parent_session").and_then(Value::as_str) { sources.push(parent.to_string()); }
    let mut origin=SafetyOrigin {
        hardware:payload.get("wake_reason").and_then(Value::as_str)==Some(crate::sandbox::tiers::HARDWARE_WAKE),
        ..SafetyOrigin::default()
    };
    if origin.hardware { origin.hardware_sources.insert(id.to_string());origin.roots.insert(id.to_string()); }
    for source in sources { merge_safety_origin(&mut origin,source_origin(layout,&source)); }
    if origin.roots.is_empty() { origin.roots.insert(id.to_string()); }
    payload.insert("originated_from_hardware_wake".into(),Value::Bool(origin.hardware));
    payload.insert("safety_roots".into(),serde_json::json!(origin.roots));
    payload.insert("hardware_sources".into(),serde_json::json!(origin.hardware_sources));
    payload.insert("safety_unknown_sources".into(),serde_json::json!(origin.unknown_sources));
    Ok(())
}

pub(crate) fn carry_sources(layout: &Layout,id: &str,sources: impl IntoIterator<Item=String>) -> io::Result<()> {
    let path=layout.session(id).join("safety-origin.json");
    let held=crate::storage::lock::exclusive(&path);
    if !held.was_taken() { return Err(unread_origin("the carried origin is busy or unreadable")); }
    let mut origin=source_origin(layout,id);
    for source in sources { merge_safety_origin(&mut origin,source_origin(layout,&source)); }
    crate::storage::atomic::write_replace(&path,&serde_json::to_vec(&serde_json::json!({"roots":origin.roots,"hardware":origin.hardware,"hardware_sources":origin.hardware_sources,"unknown_sources":origin.unknown_sources})).map_err(io::Error::other)?,Default::default(),crate::storage::perms::Class::Data)
}

pub(crate) fn charge_safety_roots(layout: &Layout, origin: &SafetyOrigin) -> io::Result<()> {
    if !origin.unknown_sources.is_empty() {
        let sources=origin.unknown_sources.iter().map(|(source,why)|format!("source session `{source}`: {why}")).collect::<Vec<_>>().join("; ");
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,format!("This session's safety origin is unknown ({sources}). Ordinary work can continue; start a new session directly to act on a safety device.")));
    }
    if origin.hardware {
        let why=if origin.direct_hardware { crate::sandbox::tiers::NEVER_FROM_A_HARDWARE_WAKE.to_string() } else {
            let source_note=if origin.hardware_sources.is_empty() {
                let roots=origin.roots.iter().map(|root|format!("`{root}`")).collect::<Vec<_>>().join(", ");
                format!("recorded causal roots {roots}; the device-started source is no longer readable")
            } else {
                format!("session {}",origin.hardware_sources.iter().map(|source|format!("`{source}`")).collect::<Vec<_>>().join(", "))
            };
            format!("This session took work a device started ({source_note}); a safety device is never acted on in it or anything it starts. Start a new session directly to act on it.")
        };
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,why));
    }
    let now = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).ok_or_else(|| unread_origin("the question clock is unavailable"))?;
    let mut held = Vec::new();
    let mut changed = Vec::new();
    for root in &origin.roots {
        if !valid_session(root) { return Err(unread_origin("an invalid burst root")); }
        let path = layout.session(root).join("safety-questions.json");
        let guard = crate::storage::lock::exclusive(&path);
        if !guard.was_taken() { return Err(unread_origin("the root safety budget cannot be held")); }
        held.push(guard);
        let mut times: Vec<i64> = match crate::storage::atomic::read_regular(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(unread_origin)?,
            Err(why) if why.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(why) => return Err(unread_origin(why)),
        };
        let ceiling=now.saturating_add(crate::sandbox::tiers::SAFETY_WINDOW.as_secs() as i64);
        let mut capped=false;
        for asked in &mut times {
            if *asked>ceiling { *asked=now;capped=true; }
        }
        if capped {
            crate::storage::atomic::write_replace(&path,&serde_json::to_vec(&times).map_err(io::Error::other)?,Default::default(),crate::storage::perms::Class::Data)?;
            crate::daemon::log::note(layout,&format!("Root session `{root}`: safety-question clock timestamps beyond the ten-minute future window were capped to current time {now}."));
        }
        let at = times.iter().copied().max().unwrap_or(now).max(now).min(ceiling);
        times.retain(|asked| at.saturating_sub(*asked) < crate::sandbox::tiers::SAFETY_WINDOW.as_secs() as i64);
        if times.len() >= crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("Root session `{root}` and its descendants reached the safety-question burst limit. The operator must review that causal chain and wait for its ten-minute window to pass.")));
        }
        times.push(at);
        changed.push((path, times));
    }
    for (path, times) in changed {
        crate::storage::atomic::write_replace(&path, &serde_json::to_vec(&times).map_err(io::Error::other)?, Default::default(), crate::storage::perms::Class::Data).map_err(unread_origin)?;
    }
    Ok(())
}

#[cfg(test)]
mod origin_and_secret_rows {
    use super::*;

    fn start(layout: &Layout, project: &std::path::Path, reason: Option<&str>) -> crate::session::live::LiveSession {
        crate::session::live::LiveSession::start(layout, Default::default(), 4096, project.to_str().unwrap(), "test/model", Default::default(), None, None, reason, None).unwrap()
    }

    fn origin_pipe_case(kind: &str) {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            let home = fixture.parent().unwrap().join("origin-home");
            let layout = Layout::at(&home);
            crate::storage::tree::ensure(&layout).unwrap();
            let reason = (kind == "hardware").then_some(crate::sandbox::tiers::HARDWARE_WAKE);
            let session = start(&layout, &home, reason);
            let id = session.id().to_string();
            drop(session);
            let target = match kind {
                "sidecar" => layout.session(&id).join("safety-origin.json"),
                "budget" => layout.session(&id).join("safety-questions.json"),
                _ => layout.session_events(&id),
            };
            if kind == "sidecar" {
                std::fs::write(&target, serde_json::json!({"roots":[id],"hardware":false}).to_string()).unwrap();
            }
            if kind == "budget" { std::fs::write(&target, b"[]").unwrap(); }
            let origin = if kind == "budget" { Some(recorded_origin(&layout, &id).unwrap()) } else { None };
            if fifo { std::fs::rename(fixture, &target).unwrap(); }
            if kind == "hardware" {
                assert_eq!(recorded_hardware_root(&layout, &id), !fifo);
            } else {
                let result = match origin {
                    Some(origin) => charge_safety_roots(&layout, &origin),
                    None => recorded_origin(&layout, &id).map(|origin| assert!(origin.roots.contains(&id))),
                };
                if fifo {
                    let why = result.unwrap_err().to_string();
                    assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
                } else {
                    result.unwrap();
                    if kind == "budget" {
                        let charges: Vec<i64> = serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
                        assert_eq!(charges.len(), 1);
                    }
                }
            }
            if fifo {
                use std::os::unix::fs::FileTypeExt;
                assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_fifo());
                std::fs::rename(&target, fixture).unwrap();
            }
            std::fs::remove_dir_all(&home).unwrap();
        });
    }

    #[test]
    fn causal_session_events_refuse_a_pipe() { origin_pipe_case("events"); }

    #[test]
    fn hardware_source_events_refuse_a_pipe() { origin_pipe_case("hardware"); }

    #[test]
    fn carried_origin_records_refuse_a_pipe() { origin_pipe_case("sidecar"); }

    #[test]
    fn shared_question_budget_records_refuse_a_pipe() { origin_pipe_case("budget"); }

    #[test]
    fn message_and_task_wakes_keep_the_hardware_root() {
        let root = crate::storage::scratch::root().join(format!("wakes-{}", std::process::id()));
        let layout = Layout::at(root.join("home"));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        crate::storage::tree::ensure(&layout).unwrap();
        let parent = start(&layout, &project, Some(crate::sandbox::tiers::HARDWARE_WAKE));
        for reason in ["agent_message", "task_assigned"] {
            let scope = source_scope([parent.id().to_string()]);
            let wake = start(&layout, &project, Some(reason));
            drop(scope);
            let origin = recorded_origin(&layout, wake.id()).unwrap();
            assert!(origin.hardware);
            assert_eq!(origin.roots, BTreeSet::from([parent.id().to_string()]));
            assert_eq!(wake.events()[0].payload["originated_from_hardware_wake"], Value::Bool(true));
            assert!(crate::sandbox::tiers::a_safety_call_refused_for_session(&layout, wake.id(), &wake.events()).unwrap().contains("took work a device started"));
        }
        let existing = start(&layout, &project, None);
        carry_sources(&layout, existing.id(), [parent.id().to_string()]).unwrap();
        assert!(crate::sandbox::tiers::a_safety_call_refused_for_session(&layout, existing.id(), &existing.events()).is_some());
        drop(existing);drop(parent);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn far_future_question_stamps_do_not_discard_other_recent_charges() {
        let root=crate::storage::scratch::root().join(format!("question-mixed-clock-{}",std::process::id()));
        let layout=Layout::at(root.join("home"));let project=root.join("project");
        std::fs::create_dir_all(&project).unwrap();crate::storage::tree::ensure(&layout).unwrap();
        let session=start(&layout,&project,None);
        let limit=crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW;
        let recent=crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap()-1;
        let mut times=vec![recent;limit-1];times.push(i64::MAX);
        let path=layout.session(session.id()).join("safety-questions.json");
        std::fs::write(&path,serde_json::to_vec(&times).unwrap()).unwrap();
        let result=charge_safety_roots(&layout,&recorded_origin(&layout,session.id()).unwrap());
        let after:Vec<i64>=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        drop(session);std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err(),"repairing a far-future stamp granted another charge: {after:?}");
        assert_eq!(after.len(),limit,"repairing the clock changed the charge count");
        assert_eq!(after.iter().filter(|time|**time==recent).count(),limit-1,"repairing the clock discarded genuine recent charges");
    }

    #[test]
    fn far_future_question_stamps_are_capped_even_when_the_budget_refuses() {
        let root=crate::storage::scratch::root().join(format!("question-clock-cap-{}",std::process::id()));
        let layout=Layout::at(root.join("home"));
        let project=root.join("project");std::fs::create_dir_all(&project).unwrap();
        crate::storage::tree::ensure(&layout).unwrap();
        let window=crate::sandbox::tiers::SAFETY_WINDOW.as_secs() as i64;
        for count in [crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW,crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW-1] {
            let session=start(&layout,&project,None);
            let path=layout.session(session.id()).join("safety-questions.json");
            std::fs::write(&path,serde_json::to_vec(&vec![i64::MAX;count]).unwrap()).unwrap();
            let origin=recorded_origin(&layout,session.id()).unwrap();
            let result=charge_safety_roots(&layout,&origin);
            assert_eq!(result.is_err(),count==crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW);
            let times:Vec<i64>=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let now=crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap();
            assert!(times.iter().all(|time|*time<=now.saturating_add(window)),"far-future clock survived the cap: {times:?}");
            assert_eq!(times.len(),crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW);
            assert!(charge_safety_roots(&layout,&origin).is_err(),"capping reset the budget");
            let notice=std::fs::read_to_string(layout.daemon_log()).unwrap();
            assert!(notice.contains(session.id()) && notice.contains("clock") && notice.contains("capped"),"{notice}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_nearby_future_question_stamp_retains_backward_clock_accounting() {
        let root=crate::storage::scratch::root().join(format!("question-nearby-clock-{}",std::process::id()));
        let layout=Layout::at(root.join("home"));let project=root.join("project");
        std::fs::create_dir_all(&project).unwrap();crate::storage::tree::ensure(&layout).unwrap();
        let session=start(&layout,&project,None);
        let future=crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap()+30;
        let path=layout.session(session.id()).join("safety-questions.json");
        std::fs::write(&path,serde_json::to_vec(&vec![future]).unwrap()).unwrap();
        charge_safety_roots(&layout,&recorded_origin(&layout,session.id()).unwrap()).unwrap();
        let times:Vec<i64>=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(times,vec![future,future]);
        drop(session);std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn siblings_cannot_obtain_separate_safety_budgets() {
        let root = crate::storage::scratch::root().join(format!("burst-{}", std::process::id()));
        let layout = Layout::at(root.join("home"));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        crate::storage::tree::ensure(&layout).unwrap();
        let parent = start(&layout, &project, None);
        let mut children = Vec::new();
        for _ in 0..=crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW {
            children.push(crate::session::live::LiveSession::start_child(&layout, Default::default(), 4096, project.to_str().unwrap(), "test/model", parent.id(), &crate::session::subagent::SpawnParams::new("read only"), Default::default(), None).unwrap());
        }
        let refusals = children.iter().map(|child| crate::sandbox::tiers::a_safety_call_refused_for_session(&layout, child.id(), &child.events())).collect::<Vec<_>>();
        let control = start(&layout, &project, None);
        let separate = crate::sandbox::tiers::a_safety_call_refused_for_session(&layout, control.id(), &control.events());
        drop(control);drop(children);drop(parent);
        std::fs::remove_dir_all(root).unwrap();
        assert!(refusals[..crate::sandbox::tiers::SAFETY_QUESTIONS_PER_WINDOW].iter().all(Option::is_none));
        assert!(refusals.last().unwrap().as_ref().is_some_and(|why| why.contains("Root session")), "siblings obtained independent safety budgets: {refusals:?}");
        assert!(separate.is_none(), "an unrelated root spent this root's budget");
    }
}

#[cfg(test)]
mod unknown_origin_gates {
    use super::*;
    fn fixture(tag: &str) -> (std::path::PathBuf, Layout) {
        let root=crate::storage::scratch::root().join(format!("origin-{tag}-{}",std::process::id()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        let layout=Layout::at(root.join("home"));
        crate::storage::tree::ensure(&layout).unwrap();
        (root,layout)
    }
    fn start(layout: &Layout, root: &std::path::Path, why: Option<&str>) -> crate::session::live::LiveSession {
        crate::session::live::LiveSession::start(layout,Default::default(),4096,root.join("project").to_str().unwrap(),"test/model",Default::default(),None,None,why,None).expect("unknown source must not block ordinary work")
    }
    #[test]
    fn missing_sources_allow_starts_but_refuse_safety_with_the_source() {
        let (root,layout)=fixture("missing");
        for (source,why) in [("s_missing_sender","agent_message"),("s_missing_assigner","task_assigned"),("s_missing_hook","hook_fired")] {
            let scope=source_scope([source.to_string()]);
            let session=start(&layout,&root,Some(why));
            drop(scope);
            let refused=charge_safety_roots(&layout,&recorded_origin(&layout,session.id()).unwrap()).unwrap_err().to_string();
            assert!(refused.contains(source) && refused.contains("unknown"),"{refused}");
        }
        let parent=start(&layout,&root,None);
        std::fs::remove_file(layout.session_events(parent.id())).unwrap();
        let child=crate::session::live::LiveSession::start_child(&layout,Default::default(),4096,root.join("project").to_str().unwrap(),"test/model",parent.id(),&crate::session::subagent::SpawnParams::new("ordinary task"),Default::default(), None).expect("cleaned parent must not block ordinary child work");
        let refused=charge_safety_roots(&layout,&recorded_origin(&layout,child.id()).unwrap()).unwrap_err().to_string();
        assert!(refused.contains(parent.id()),"{refused}");
        drop(child);drop(parent);std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_missing_sender_can_be_carried_and_remains_unknown_on_resume() {
        let (root,layout)=fixture("carry-missing");
        let session=start(&layout,&root,None);
        carry_sources(&layout,session.id(),["s_missing_sender".to_string()]).expect("ordinary delivery must continue");
        let refused=charge_safety_roots(&layout,&recorded_origin(&layout,session.id()).unwrap()).unwrap_err().to_string();
        assert!(refused.contains("s_missing_sender") && refused.contains("unknown"),"{refused}");
        let id=session.id().to_string();
        drop(session);
        let resumed=crate::session::live::LiveSession::resume(&layout,Default::default(),4096,&id).unwrap();
        let refused=charge_safety_roots(&layout,&recorded_origin(&layout,resumed.id()).unwrap()).unwrap_err().to_string();
        assert!(refused.contains("s_missing_sender") && refused.contains("unknown"),"{refused}");
        drop(resumed);std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn an_unreadable_recipient_origin_allows_delivery_but_keeps_safety_unknown() {
        let (root,layout)=fixture("recipient-unreadable");
        let recipient=start(&layout,&root,None);
        let sender=start(&layout,&root,None);
        let events=layout.session_events(recipient.id());
        let before=std::fs::read(&events).unwrap();
        std::fs::write(&events,b"not a session event\n").unwrap();
        let carried=carry_sources(&layout,recipient.id(),[sender.id().to_string()]);
        std::fs::write(&events,&before).unwrap();
        carried.expect("an unreadable recipient must not block ordinary delivery");
        let origin=recorded_origin(&layout,recipient.id()).unwrap();
        assert!(origin.unknown_sources.contains_key(recipient.id()));
        assert!(origin.roots.contains(sender.id()));
        let refused=charge_safety_roots(&layout,&origin).unwrap_err().to_string();
        assert!(refused.contains(recipient.id()) && refused.contains("unknown"),"{refused}");
        let id=recipient.id().to_string();
        drop(recipient);
        let resumed=crate::session::live::LiveSession::resume(&layout,Default::default(),4096,&id).unwrap();
        assert!(recorded_origin(&layout,resumed.id()).unwrap().unknown_sources.contains_key(&id));
        drop(resumed);drop(sender);std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn a_carried_hardware_origin_names_the_root_and_direct_session_remedy() {
        let (root,layout)=fixture("carried-hardware");
        let source=start(&layout,&root,Some(crate::sandbox::tiers::HARDWARE_WAKE));
        let recipient=start(&layout,&root,None);
        carry_sources(&layout,recipient.id(),[source.id().to_string()]).unwrap();
        let refused=charge_safety_roots(&layout,&recorded_origin(&layout,recipient.id()).unwrap()).unwrap_err().to_string();
        assert!(refused.contains("took work a device started") && refused.contains(source.id()) && refused.contains("new session directly"),"{refused}");
        let path=layout.session(recipient.id()).join("safety-origin.json");
        let mut legacy:Value=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        legacy.as_object_mut().unwrap().remove("hardware_sources");
        std::fs::write(&path,serde_json::to_vec(&legacy).unwrap()).unwrap();
        let refused=charge_safety_roots(&layout,&recorded_origin(&layout,recipient.id()).unwrap()).unwrap_err().to_string();
        assert!(refused.contains(source.id()) && !refused.contains(recipient.id()),"legacy carried provenance mislabeled its recipient as the hardware root: {refused}");
        drop(recipient);drop(source);std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_causal_starts_keep_unknown_origin_through_resume_spawn_and_new_receipts() {
        for why in ["agent_message","task_assigned","hook_fired","skill_triggered"] {
            let (root,layout)=fixture(&format!("legacy-{why}"));
            let legacy=start(&layout,&root,Some(why));
            let id=legacy.id().to_string();
            drop(legacy);
            let path=layout.session_events(&id);
            let mut events=std::fs::read_to_string(&path).unwrap().lines().map(|line|crate::events::Event::from_json(line).unwrap()).collect::<Vec<_>>();
            let first=events.iter_mut().find(|event|event.event_type=="session_start").unwrap();
            for field in ["safety_roots","originated_from_hardware_wake","hardware_sources","safety_unknown_sources"] {first.payload.remove(field);}
            let write=|events:&Vec<crate::events::Event>| {
                std::fs::write(&path,"").unwrap();
                let chain_path=path.with_file_name(crate::events::chain::FILE);
                if chain_path.exists() {std::fs::remove_file(chain_path).unwrap();}
                for event in events {
                    crate::events::validate(event).unwrap();
                    let line=event.to_json();
                    crate::storage::atomic::append_line(&path,&line,Default::default()).unwrap();
                }
                let reviewed=crate::events::chain::imported_fingerprint(&path).unwrap();
                crate::events::chain::accept_imported(&path,&reviewed,Default::default()).unwrap();
                assert!(crate::events::chain::verify(&path).holds(),"the legacy fixture must have an explicitly accepted chain");
            };
            write(&events);
            let origin=recorded_origin(&layout,&id).expect("legacy source must be UNKNOWN, not an unreadable session");
            assert!(origin.unknown_sources.contains_key(&id));
            let scope=source_scope([id.clone()]);
            let recipient=start_session_for_legacy_source(&layout,&root,why);
            drop(scope);
            let refused=charge_safety_roots(&layout,&recorded_origin(&layout,recipient.id()).unwrap()).unwrap_err().to_string();
            assert!(refused.contains(&id) && refused.contains("legacy causal wake"),"{refused}");
            let direct=start_session_for_legacy_source(&layout,&root,"scheduled");
            carry_sources(&layout,direct.id(),[id.clone()]).expect("a legacy source must not keep a message queued");
            assert!(recorded_origin(&layout,direct.id()).unwrap().unknown_sources.contains_key(&id));
            let resumed=crate::session::live::LiveSession::resume(&layout,Default::default(),4096,&id).expect("legacy work remains resumable");
            let child=crate::session::live::LiveSession::start_child(&layout,Default::default(),4096,root.join("project").to_str().unwrap(),"test/model",resumed.id(),&crate::session::subagent::SpawnParams::new("ordinary legacy task"),Default::default(), None).expect("legacy provenance must not refuse ordinary child work");
            assert!(recorded_origin(&layout,child.id()).unwrap().unknown_sources.contains_key(&id));
            drop(child);drop(resumed);
            let known=start_session_for_legacy_source(&layout,&root,"scheduled");
            let receipt=crate::events::Event::new(events.last().unwrap().seq+1,crate::events::clock::now_iso8601(),&id,crate::agents::comms::MESSAGE_EVENT,serde_json::json!({"sender":"known","recipient":"legacy","message_type":"request","content":"ordinary follow-up","priority":"normal","delivery":"sync","safety_roots":[known.id()],"originated_from_hardware_wake":false}).as_object().unwrap().clone());
            crate::events::validate(&receipt).unwrap();
            events.push(receipt);write(&events);
            let origin=recorded_origin(&layout,&id).unwrap();
            let refused=charge_safety_roots(&layout,&origin).expect_err("a later known receipt erased the uncertainty of a legacy causal start").to_string();
            assert!(origin.unknown_sources.contains_key(&id) && refused.contains(&id) && refused.contains("legacy causal wake"),"{refused}");
            drop(known);drop(direct);drop(recipient);std::fs::remove_dir_all(root).unwrap();
        }
    }

    fn start_session_for_legacy_source(layout:&Layout,root:&std::path::Path,why:&str)->crate::session::live::LiveSession {
        start(layout,root,Some(why))
    }
}
