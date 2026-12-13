use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}, mpsc};
use std::time::{Duration, Instant};
use serde_json::{Map, Value, json};
use super::exec::{Outcome, SessionContext, SlotTicket};

#[derive(Clone)]
struct Job {
    owner: Option<String>,
    tool: String,
    home: std::path::PathBuf,
    cancel: Arc<AtomicBool>,
    receiver: Arc<Mutex<mpsc::Receiver<Outcome>>>,
    answer: Arc<Mutex<Option<Outcome>>>,
    started: Instant,
    _place: Option<Arc<PendingPlace>>,
}

pub(crate) fn moved_call_running_now(id: &str) -> Option<super::jobs::Running> {
    let table = jobs().lock().unwrap_or_else(|e| e.into_inner());
    let job = table.get(id)?;
    let answered = job.answer.try_lock().map(|answer| answer.is_some()).unwrap_or(false);
    Some(super::jobs::Running::since(!answered, job.started))
}

pub(crate) fn moved_call_owned_by(id: &str, session_id: &str) -> bool {
    jobs().lock().unwrap_or_else(|e| e.into_inner()).get(id).is_some_and(|job| job.owner.as_deref() == Some(session_id))
}

pub(crate) const A_MOVED_CALL_STOPS_WITHIN: Duration = Duration::from_secs(3);

pub(crate) fn stop_a_moved_call(id: &str, owner: &str, within: Duration) -> Option<bool> {
    let job = jobs().lock().unwrap_or_else(|e| e.into_inner()).get(id).filter(|job| job.owner.as_deref() == Some(owner))?.clone();
    job.cancel.store(true, Ordering::SeqCst);
    let mut answer = job.answer.lock().unwrap_or_else(|e| e.into_inner());
    if answer.is_none() {
        match job.receiver.lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(within) {
            Ok(received) => *answer = Some(received),
            Err(mpsc::RecvTimeoutError::Disconnected) => *answer = Some(Outcome::fail("The tool stopped before it answered.", job.started)),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    Some(answer.is_some())
}

pub(crate) fn running_moved_calls() -> Vec<(Option<String>, String)> {
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, job)| !job.answer.try_lock().map(|answer| answer.is_some()).unwrap_or(false))
        .map(|(id, job)| (job.owner.clone(), id.clone()))
        .collect()
}

#[cfg(test)]
pub(crate) fn a_moved_call_for_a_row(id: &str, owner: &str) -> Arc<AtomicBool> {
    let (_, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), Job { owner: Some(owner.to_string()), tool: "Bash".into(), home: std::path::PathBuf::new(), cancel: cancel.clone(), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
    cancel
}

#[cfg(test)]
pub(crate) fn forget_a_row_call(id: &str) {
    jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
}

pub(crate) fn moved_calls_of(session_id: &str) -> Vec<String> {
    jobs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, job)| job.owner.as_deref() == Some(session_id))
        .map(|(id, _)| id.clone())
        .collect()
}

fn jobs() -> &'static Mutex<HashMap<String, Job>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn owns_answer(layout: &crate::storage::Layout, session_id: &str, args: &Map<String, Value>) -> bool {
    if !matches!(args.get("action").and_then(Value::as_str),Some("wait"|"poll")) { return false; }
    let Some(id)=args.get("session_id").and_then(Value::as_str) else { return false; };
    if !id.starts_with("pending_") || !id.chars().all(|c|c.is_ascii_alphanumeric()||c=='_') { return false; }
    if let Some(job)=jobs().lock().unwrap_or_else(|e|e.into_inner()).get(id) { return job.owner.as_deref()==Some(session_id) && job.home==layout.root(); }
    let session=layout.session(session_id);let directory=session.join("pending_tools");
    if ![&session,&directory].into_iter().all(|path|std::fs::symlink_metadata(path).is_ok_and(|metadata|metadata.is_dir())) { return false; }
    std::fs::symlink_metadata(directory.join(format!("{id}.json"))).is_ok_and(|metadata|metadata.is_file())
}

const BACKGROUND_PLACES: usize = 16;

#[derive(Debug)]
pub(crate) struct PendingPlace {
    owner: String,
}

enum Waited {
    Answered(Outcome),
    Stopped,
    Moved(Arc<PendingPlace>, crate::tools::canary::actions::Room, Option<String>),
}

fn pending_places() -> &'static Mutex<HashMap<String, usize>> {
    static PLACES: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    PLACES.get_or_init(|| Mutex::new(HashMap::new()))
}

const A_CEILINGS_OWN_RUN_ENDS_FIRST_BY: Duration = Duration::from_secs(5);

fn the_workers_deadline(turn: Option<Instant>, started: Instant, cap: Duration) -> Option<Instant> {
    let ceiling = (!cap.is_zero()).then(|| started + cap + A_CEILINGS_OWN_RUN_ENDS_FIRST_BY);
    match (turn, ceiling) { (Some(one), Some(two)) => Some(one.min(two)), (one, two) => one.or(two) }
}

pub(crate) fn admit_pending_worker(owner: &str) -> Result<(), String> {
    super::process::refresh_background_places(owner);
    let places = pending_places().lock().unwrap_or_else(|e| e.into_inner());
    if places.get(owner).copied().unwrap_or(0) >= BACKGROUND_PLACES {
        return Err(pending_capacity_message(&places));
    }
    Ok(())
}

pub(crate) fn reserve_background_place(owner: &str) -> Result<Arc<PendingPlace>, String> {
    super::process::refresh_background_places(owner);
    take_background_place(owner).ok_or_else(|| {
        let places = pending_places().lock().unwrap_or_else(|e| e.into_inner());
        pending_capacity_message(&places)
    })
}

pub(crate) fn reserve_background_place_past_the_limit(owner: &str) -> Arc<PendingPlace> {
    take_background_place_past_the_limit(owner)
}

fn take_background_place_past_the_limit(owner: &str) -> Arc<PendingPlace> {
    let mut places = pending_places().lock().unwrap_or_else(|e| e.into_inner());
    *places.entry(owner.to_string()).or_default() += 1;
    Arc::new(PendingPlace { owner: owner.to_string() })
}

fn take_background_place(owner: &str) -> Option<Arc<PendingPlace>> {
    let mut places = pending_places().lock().unwrap_or_else(|e| e.into_inner());
    let held = places.entry(owner.to_string()).or_default();
    if *held >= BACKGROUND_PLACES {
        return None;
    }
    *held += 1;
    Some(Arc::new(PendingPlace { owner: owner.to_string() }))
}

impl Drop for PendingPlace {
    fn drop(&mut self) {
        let mut places = pending_places().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = places.get_mut(&self.owner) {
            *count -= 1;
            if *count == 0 { places.remove(&self.owner); }
        }
    }
}

pub(crate) fn is_running(result: &Map<String, Value>) -> bool {
    result.get("status").and_then(Value::as_str) == Some("running") && result.get("background_session_id").and_then(Value::as_str).is_some_and(|id| id.starts_with("pending_"))
}

pub fn notice_after(tool: &str, args: &Value) -> Duration {
    Duration::from_secs(match tool {
        "Bash" => 300,
        "WebFetch" | "WebSearch" => 30,
        "Orchestrate" if args.get("action").and_then(Value::as_str) == Some("build") => 900,
        "Orchestrate" => 120,
        _ => 600,
    })
}

fn lock_while_turn_runs<T>(value: &Mutex<T>, until: Option<Instant>) -> Option<std::sync::MutexGuard<'_, T>> {
    loop {
        if crate::session::idle::canceled() || crate::sandbox::kill::this_thread_is_told_to_stop() { return None; }
        match value.try_lock() {
            Ok(held) => return Some(held),
            Err(std::sync::TryLockError::Poisoned(error)) => return Some(error.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        let left = until.map(|until| until.saturating_duration_since(Instant::now()));
        if left.is_some_and(|left| left.is_zero()) { return None; }
        std::thread::sleep(left.unwrap_or(Duration::from_millis(50)).min(Duration::from_millis(50)));
    }
}

fn receive_shared_while_turn_runs<T>(receiver: &Mutex<mpsc::Receiver<T>>, within: Duration) -> Result<T, mpsc::RecvTimeoutError> {
    let until = Instant::now().checked_add(within);
    let Some(held) = lock_while_turn_runs(receiver, until) else { return Err(mpsc::RecvTimeoutError::Timeout); };
    receive_while_turn_runs(&held, until.map(|until| until.saturating_duration_since(Instant::now())).unwrap_or(within))
}

fn receive_while_turn_runs<T>(receiver: &mpsc::Receiver<T>, within: Duration) -> Result<T, mpsc::RecvTimeoutError> {
    let by = Instant::now().checked_add(within);
    loop {
        if crate::session::idle::canceled() || crate::sandbox::kill::this_thread_is_told_to_stop() { return Err(mpsc::RecvTimeoutError::Timeout); }
        let left = by.map(|by| by.saturating_duration_since(Instant::now()));
        let poll = left.unwrap_or(Duration::from_millis(50)).min(Duration::from_millis(50));
        match receiver.recv_timeout(poll) {
            Err(mpsc::RecvTimeoutError::Timeout) if by.is_none_or(|by| Instant::now() < by) => {}
            answer => return answer,
        }
    }
}

pub(crate) fn run(
    ticket: SlotTicket,
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    context: &SessionContext<'_>,
    waiver: crate::sandbox::run::Waiver,
) -> Outcome {
    run_notifying(ticket, tool, args, cwd, context, waiver, notice_after(tool, args))
}

fn run_notifying(
    ticket: SlotTicket,
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    context: &SessionContext<'_>,
    waiver: crate::sandbox::run::Waiver,
    after: Duration,
) -> Outcome {
    run_notifying_within(ticket, tool, args, cwd, context, waiver, after, WITHOUT_A_BACKGROUND_PLACE_AT_MOST)
}

pub const WITHOUT_A_BACKGROUND_PLACE_AT_MOST: Duration = Duration::from_secs(20 * 60);

pub(crate) fn moved_past_the_background_limit(waited: Duration, why: &str) -> String {
    let minutes = waited.as_secs().div_ceil(60).max(1);
    let (full, remedy) = match why.contains("the daemon already has") {
        true => (
            "the daemon's limit on background jobs was full",
            "It frees as background jobs end anywhere on this daemon: free room with Process (action wait, poll or kill on a \
             background_session_id) if this session holds some, and the operator can stop background work in other sessions.",
        ),
        false => (
            "this session's background limits were full",
            "Free room in this session with Process (action wait, poll or kill on a background_session_id) before starting more long work.",
        ),
    };
    format!(
        "This call kept working past the point where it moves to the background, and for {minutes} more {} {full} ({}). \
         So that the turn can go on, it was moved to the background past the limit and still runs; it counts above the limit until it ends. {remedy}",
        if minutes == 1 { "minute" } else { "minutes" },
        why.trim_end_matches('.')
    )
}

#[allow(clippy::too_many_arguments)]
fn run_notifying_within(
    ticket: SlotTicket,
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    context: &SessionContext<'_>,
    waiver: crate::sandbox::run::Waiver,
    after: Duration,
    without_a_place_most: Duration,
) -> Outcome {
    let id = format!("pending_{}", crate::session::live::new_id());
    let path = context.layout.session(context.session_id).join("pending_tools").join(format!("{id}.json"));
    let result_path = path.clone();
    let started = Instant::now();
    let layout = context.layout.clone();
    let project_path = context.project_path.to_string();
    let session_id = context.session_id.to_string();
    let call_id = context.call_id.to_string();
    let policy = context.policy;
    let agent = context.agent.map(str::to_string);
    let seq = context.seq;
    let project = context.project.cloned();
    let reporting_enabled = context.reporting_enabled;
    let queue_limits = context.queue_limits;
    let egress = context.egress.clone();
    let sandbox = context.sandbox;
    let granted_paths = context.granted_paths.clone();
    let message_approval = context.message_approval.clone();
    let canary_control = context.canary_control.clone();
    let operator_answered = context.operator_answered;
    let unconfined_rebel_lift = context.unconfined_rebel_lift;
    let evidence = context.evidence;
    let cwd = cwd.to_path_buf();
    let tool = tool.to_string();
    let args = args.clone();
    let (owner, cancellation) = crate::sandbox::kill::owner_of_this_thread();
    let cancellation = crate::session::idle::session_cancellation(cancellation);
    let owner = owner.or_else(|| Some(session_id.clone()));
    let inherited_stop = crate::sandbox::kill::stopping_of_this_thread();
    let namespaces = crate::sandbox::netns::shared_with_a_worker(sandbox);
    #[cfg(test)]
    let automatic_fault = crate::sandbox::landlock::automatic_fault_of_this_thread();
    let authority = super::exec::WorkerAuthority::current();
    let held = crate::config::held::held_now();
    let registry = crate::daemon::registry::registry_of_this_worker();
    let cap = crate::sandbox::kill::configured_daemon_max(&cwd);
    let deadline = the_workers_deadline(crate::sandbox::kill::turn_deadline_of_this_thread(), started, cap);
    let wait = if cap.is_zero() { after } else { after.min(cap) };
    let cancel = Arc::new(AtomicBool::new(false));
    let stopping = cancel.clone();
    let worker_owner = owner.clone();
    let worker_tool = tool.clone();
    let worker_id = id.clone();
    let (sender, receiver) = mpsc::channel();
    let receiver = Arc::new(Mutex::new(receiver));
    let lease = Arc::new(Mutex::new(None));
    let worker_lease = lease.clone();
    let background = Arc::new(AtomicBool::new(false));
    let worker_background = background.clone();
    let persist = Arc::new(Mutex::new(()));
    let worker_persist = persist.clone();
    let place_owner = owner.clone().unwrap_or_else(|| "unowned".into());
    if let Err(why) = admit_pending_worker(&place_owner) {
        return Outcome::fail(why, started);
    }
    let place: Arc<Mutex<Option<Arc<PendingPlace>>>> = Arc::new(Mutex::new(None));
    let worker_place = place.clone();
    let worker = std::thread::Builder::new().name("pending-tool".into()).spawn(move || {
        #[cfg(test)]
        let _automatic_fault = automatic_fault.map(crate::sandbox::landlock::automatic_fault);
        let _authority = super::exec::WorkerAuthority::enter(authority);
        let _place = worker_place;
        let _registry = crate::daemon::registry::CarriedRegistry::into_this_thread(registry);
        let _owner = worker_owner.as_deref().map(crate::sandbox::kill::own_processes_scoped);
        let _cancellation = crate::sandbox::kill::cancel_processes_scoped(cancellation);
        let _stopping = crate::sandbox::kill::stop_with_scoped(inherited_stop);
        let _job_stop = crate::sandbox::kill::stop_also_with_scoped(stopping.clone());
        let _namespaces = crate::sandbox::netns::enter_shared(namespaces);
        let _held = held.map(|(project, config)| crate::config::held::hold_for_this_session(&project, config));
        let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(deadline);
        let context = SessionContext { operator_answered, unconfined_rebel_lift, evidence, canary_control, message_approval,
            layout: &layout, project_path: &project_path, session_id: &session_id, call_id: &call_id, policy,
            agent: agent.as_deref(), seq, project: project.as_ref(), reporting_enabled,
            queue_limits, egress: &egress, sandbox, granted_paths,
        };
        let mut answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            match super::exec::slot_for_ticket(ticket) {
                Ok(slot) => {
                    let mut held = worker_lease.lock().unwrap_or_else(|e| e.into_inner());
                    if !worker_background.load(Ordering::SeqCst) { *held = Some(slot); }
                    drop(held);
                    super::exec::run_in_a_tool_slot(&worker_tool, &args, &cwd, Some(&context), waiver)
                }
                Err(why) => Outcome::before_dispatch(why, started),
            }
        })).unwrap_or_else(|_| Outcome::fail("The tool stopped before it answered.", started));
        worker_lease.lock().unwrap_or_else(|e| e.into_inner()).take();
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            answer.success = false;
            answer.error = Some(answer.error.map_or_else(|| "The tool was canceled.".into(), |why| format!("{why} The tool was canceled.")));
        }
        let _persist = worker_persist.lock().unwrap_or_else(|e| e.into_inner());
        let persisted = (|| -> Result<(), String> {
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
            let (redactor, _) = crate::session::copies::session_text_policy(&layout, &session_id)?;
            let value = kept_value(&answer);
            let value = crate::session::copies::redact_copy_value(&redactor, &value);
            keep_an_answer(&path, &value, policy)
        })();
        let kept = persisted.is_ok();
        if let Err(error) = persisted {
            answer.operator_notes.push(format!("The pending answer could not be kept at {}: {error}. Receive it with Process before the daemon stops.", path.display()));
        }
        let _ = sender.send(answer);
        if kept { jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&worker_id); }
    });
    if let Err(error) = worker {
        jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        return Outcome::fail(format!("The tool could not start: {error}"), started);
    }
    let mut patience = wait;
    let mut no_place_since: Option<Instant> = None;
    let waited = loop {
        let received = receive_shared_while_turn_runs(&receiver, patience);
        match received {
            Ok(answer) => break Waited::Answered(answer),
            Err(mpsc::RecvTimeoutError::Disconnected) => break Waited::Stopped,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if crate::session::idle::canceled() || crate::sandbox::kill::this_thread_is_told_to_stop() {
                    cancel.store(true, Ordering::SeqCst);
                    match receiver.lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(crate::sandbox::kill::SIGKILL_GRACE + Duration::from_secs(1)) {
                        Ok(answer) => break Waited::Answered(answer),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break Waited::Stopped,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    background.store(true, Ordering::SeqCst);
                    lease.lock().unwrap_or_else(|e| e.into_inner()).take();
                    jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    return Outcome::fail("The turn stopped waiting for this tool and requested cancellation. The user can send a new message to continue.", started);
                }
                let room = match take_background_place(&place_owner) {
                    None => Err(pending_capacity_message(&pending_places().lock().unwrap_or_else(|e| e.into_inner()))),
                    Some(place) => crate::tools::canary::actions::room_for_a_job(context.layout, context.session_id, context.agent, super::canary::actions::JobFor::Moved(&id)).map(|room| (place, room)),
                };
                match room {
                    Ok((place, room)) => break Waited::Moved(place, room, None),
                    Err(why) => {
                        let since = *no_place_since.get_or_insert_with(Instant::now);
                        let the_turn_would_stop = crate::session::idle::wait_deadline().is_some_and(|by| by.saturating_duration_since(Instant::now()) <= Duration::from_secs(2));
                        if since.elapsed() >= without_a_place_most || the_turn_would_stop {
                            break Waited::Moved(take_background_place_past_the_limit(&place_owner), crate::tools::canary::actions::room_past_the_limit(), Some(moved_past_the_background_limit(since.elapsed(), &why)));
                        }
                        patience = wait.min(Duration::from_secs(1)).min(without_a_place_most);
                    }
                }
            }
        }
    };
    match waited {
        Waited::Answered(answer) => { jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id); let _ = std::fs::remove_file(&result_path); answer },
        Waited::Stopped => { jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id); Outcome::fail("The tool stopped before it answered.", started) },
        Waited::Moved(moved, room, past_the_limit) => {
            background.store(true, Ordering::SeqCst);
            lease.lock().unwrap_or_else(|e| e.into_inner()).take();
            {
                let _persist = persist.lock().unwrap_or_else(|e| e.into_inner());
                if result_path.exists()
                    && let Ok(answer) = receiver.lock().unwrap_or_else(|e| e.into_inner()).try_recv() {
                        let _ = std::fs::remove_file(result_path.as_path());
                        return answer;
                    }
                *place.lock().unwrap_or_else(|e| e.into_inner()) = Some(moved.clone());
                let mut table = jobs().lock().unwrap_or_else(|e| e.into_inner());
                table.insert(id.clone(), Job { owner: owner.clone(), tool: tool.clone(), home: context.layout.root().to_path_buf(), cancel: cancel.clone(), receiver: receiver.clone(), answer: Arc::new(Mutex::new(None)), started, _place: Some(moved) });
                drop(table);
                drop(room);
                if !result_path.exists() {
                    let kept = std::fs::create_dir_all(result_path.parent().unwrap()).and_then(|_| crate::storage::atomic::write_replace(&result_path, json!({"status":"running","tool":tool}).to_string().as_bytes(), context.policy, crate::storage::perms::Class::Data));
                    if let Err(error) = kept {
                        cancel.store(true, Ordering::SeqCst);
                        jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                        return Outcome::fail(format!("The running tool's restart record could not be kept: {error}. Cancellation was requested."), started);
                    }
                }
            }
            if !cap.is_zero() && cap <= after {
                cancel.store(true, Ordering::SeqCst);
                jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                let mut answer = Outcome::fail(crate::sandbox::kill::past_the_operators_ceiling(cap), started);
                answer.result.insert("background_session_id".into(), json!(id));
                answer.result.insert("result_path".into(), json!(result_path));
                return answer;
            }
            let mut result = Map::new();
            result.insert("background_session_id".into(), json!(id));
            result.insert("result_path".into(), json!(result_path));
            result.insert("status".into(), json!("running"));
            let mut notice = format!("This has taken more than {} s. It is still running. Pass background_session_id as Process's session_id with action wait or poll to receive its answer, or action kill to cancel it.", after.as_secs());
            notice.push(' ');
            notice.push_str(&super::canary::actions::a_moved_job_needs_a_canary(&id));
            if let Some(past) = &past_the_limit {
                notice = format!("{past} {notice}");
                result.insert("past_the_background_limit".into(), json!(true));
            }
            result.insert("notice".into(), json!(notice));
            let mut moved = Outcome::pending_success(result, started);
            moved.operator_notes.extend(past_the_limit.map(|past| format!("`{tool}`: {past}")));
            moved
        }
    }
}

fn pending_capacity_message(table: &HashMap<String, usize>) -> String {
    let mut busiest: Vec<_> = table.iter().map(|(owner, count)| (owner.clone(), *count)).collect();
    busiest.sort_by(|one, two| two.1.cmp(&one.1).then_with(|| one.0.cmp(&two.0)));
    let sessions = busiest.into_iter().take(4).map(|(owner, count)| format!("{owner}: {count}")).collect::<Vec<_>>().join(", ");
    format!("Call capacity reached: at most {BACKGROUND_PLACES} calls may run in the background per session. Busiest sessions: {sessions}. In a listed session, use Process poll or Process action kill with a background_session_id. Process is never refused for this budget.")
}

pub(crate) fn control(args: &Map<String, Value>, context: Option<&SessionContext<'_>>) -> Option<Outcome> {
    let id = args.get("session_id")?.as_str()?;
    if !id.starts_with("pending_") { return None; }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') { return Some(Outcome::fail("Process: invalid pending session_id.", Instant::now())); }
    let started = Instant::now();
    let owner = crate::sandbox::kill::owner_of_this_thread().0.or_else(|| context.map(|context| context.session_id.to_string()));
    let table = jobs().lock().unwrap_or_else(|e| e.into_inner());
    let Some(job) = table.get(id).filter(|job| job.owner == owner).cloned() else {
        let kept = context.and_then(|context| {
            let path = context.layout.session(context.session_id).join("pending_tools").join(format!("{id}.json"));
            match read_kept(context.layout, &path) {
                Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                    Ok(value) => {
                        let completed = value.get("success").is_some();
                        kept_answer(value).map(|mut answer| {
                            if completed { answer.result.insert("status".into(), json!(if answer.success { "completed" } else { "failed" })); answer.result.insert("background_session_id".into(), json!(id)); }
                            answer
                        })
                    }
                    Err(error) => Some(Outcome::fail(format!("Process: the kept answer could not be read: {error}"), started)),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => Some(Outcome::fail(format!("Process: the kept answer could not be opened: {error}"), started)),
            }
        });
        return Some(kept.unwrap_or_else(|| Outcome::fail("Process: no pending tool with that session_id.", started)));
    };
    drop(table);
    let action = args.get("action").and_then(Value::as_str).unwrap_or_default();
    if action == "kill" { job.cancel.store(true, Ordering::SeqCst); }
    if !matches!(action, "wait" | "poll" | "kill") {
        return Some(Outcome::fail("Process: a pending tool accepts wait, poll, or kill.", started));
    }
    let within = Duration::from_secs(args.get("timeout").and_then(Value::as_u64).unwrap_or(120));
    let until = Instant::now().checked_add(within).into_iter().chain(crate::session::idle::wait_deadline()).min();
    let mut answer = if action == "wait" {
        match lock_while_turn_runs(&job.answer, until) {
            Some(held) => held,
            None => { crate::session::idle::progress(); return Some(pending_control_reply(id, &job, started)); },
        }
    } else {
        match job.answer.try_lock() {
            Ok(answer) => answer,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Some(pending_control_reply(id, &job, started)),
        }
    };
    if answer.is_none() {
        let received = if action == "wait" {
            let left = until.map(|until| until.saturating_duration_since(Instant::now())).unwrap_or(within);
            receive_shared_while_turn_runs(&job.receiver, left).map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => mpsc::TryRecvError::Empty,
                mpsc::RecvTimeoutError::Disconnected => mpsc::TryRecvError::Disconnected,
            })
        } else { job.receiver.lock().unwrap_or_else(|e| e.into_inner()).try_recv() };
        match received {
            Ok(received) => *answer = Some(received),
            Err(mpsc::TryRecvError::Disconnected) => *answer = Some(Outcome::fail("The tool stopped before it answered.", started)),
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    Some(match &*answer {
        Some(answer) => {
            jobs().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
            let mut answer = answer.clone();

            answer.result.insert("status".into(), json!(if answer.success { "completed" } else { "failed" }));
            answer.result.insert("background_session_id".into(), json!(id));
            answer
        }
        None => { crate::session::idle::progress(); pending_control_reply(id, &job, started) },
    })
}

fn read_kept(layout: &crate::storage::Layout, path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    read_kept_checked(layout, path, || {})
}
fn read_kept_checked(layout: &crate::storage::Layout, path: &std::path::Path, checked: impl FnOnce()) -> std::io::Result<Vec<u8>> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(layout.root())?;
    let root = std::path::PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()));
    let relative = path.strip_prefix(layout.root()).map_err(|error| std::io::Error::new(std::io::ErrorKind::PermissionDenied, error))?;
    let bytes = super::beneath::read_beneath(&root, &root.join(relative))?;
    checked();
    Ok(bytes)
}

fn pending_control_reply(id: &str, job: &Job, started: Instant) -> Outcome {
    let mut result = Map::new();
    result.insert("status".into(), json!("running"));
    result.insert("tool".into(), json!(job.tool));
    result.insert("background_session_id".into(), json!(id));
    result.insert("cancel_requested".into(), json!(job.cancel.load(Ordering::SeqCst)));
    Outcome::pending_success(result, started)
}

pub(crate) fn list() -> Vec<Value> {
    let owner = crate::sandbox::kill::owner_of_this_thread().0;
    jobs().lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, job)| job.owner == owner)
        .map(|(id, job)| json!({"session_id": id, "tool": job.tool, "status": job.answer.try_lock().map(|answer| match answer.as_ref() { Some(answer) if answer.success => "completed", Some(_) => "failed", None => "running" }).unwrap_or("running")})).collect()
}

pub(crate) fn its_receipts_were_recorded(layout: &crate::storage::Layout, session_id: &str, id: &str, policy: crate::storage::perms::Policy) -> Result<(), String> {
    if !id.starts_with("pending_") || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Ok(());
    }
    let path = layout.session(session_id).join("pending_tools").join(format!("{id}.json"));
    let bytes = match read_kept(layout, &path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if value.get("events").and_then(Value::as_array).is_none_or(Vec::is_empty) {
        return Ok(());
    }
    value["events"] = json!([]);
    let bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
    crate::storage::atomic::write_replace(&path, &bytes, policy, crate::storage::perms::Class::Data).map_err(|error| error.to_string())
}

fn keep_an_answer(path: &std::path::Path, value: &Value, policy: crate::storage::perms::Policy) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    let _kept_free = crate::sandbox::disk::reserve_write(path, bytes.len() as u64, None).map_err(|error| error.to_string())?;
    crate::storage::atomic::write_replace(path, &bytes, policy, crate::storage::perms::Class::Data).map_err(|error| error.to_string())
}

fn kept_value(answer: &Outcome) -> Value {
    json!({
        "success": answer.success, "result": answer.result, "error": answer.error,
        "duration_ms": answer.duration_ms, "operator_notes": answer.operator_notes, "refused": answer.refused, "not_dispatched": answer.not_dispatched,
        "ended_by_sigsys": answer.ended_by_sigsys, "events": answer.events,
        "limit_breach": answer.limit_breach.as_ref().map(|breach| json!({
            "limit": match breach.limit { crate::sandbox::cgroup::Limit::Memory => "memory", crate::sandbox::cgroup::Limit::Pids => "pids" },
            "limit_value": breach.limit_value, "current_value": breach.current_value,
        })),
    })
}

pub(crate) fn cancel_under(home: &std::path::Path) {
    jobs().lock().unwrap_or_else(|e| e.into_inner()).retain(|_, job| {
        if job.home != home { return true; }
        job.cancel.store(true, Ordering::SeqCst);
        false
    });
}

pub(crate) fn cancel_owner(owner: &str) {
    jobs().lock().unwrap_or_else(|e| e.into_inner()).retain(|_, job| {
        if job.owner.as_deref() != Some(owner) { return true; }
        job.cancel.store(true, Ordering::SeqCst);
        false
    });
}

fn kept_answer(value: Value) -> Option<Outcome> {
    if value.get("status").and_then(Value::as_str) == Some("running") {
        return Some(Outcome::fail("The call's answer was lost when the daemon stopped. The running record remains; review the session log before repeating work. The manual explains this under \"When a session record cannot be used\".", Instant::now()));
    }
    let breach = if let Some(value) = value.get("limit_breach").filter(|value| !value.is_null()) {
        Some(crate::sandbox::cgroup::Breach {
            limit: match value.get("limit")?.as_str()? { "memory" => crate::sandbox::cgroup::Limit::Memory, "pids" => crate::sandbox::cgroup::Limit::Pids, _ => return None },
            limit_value: value.get("limit_value")?.as_str()?.into(),
            current_value: value.get("current_value")?.as_str()?.into(),
        })
    } else { None };
    let success = value.get("success")?.as_bool()?;
    Some(Outcome {
        refused: value.get("refused").and_then(Value::as_bool).unwrap_or(false),
        not_dispatched: value.get("not_dispatched").and_then(Value::as_bool).unwrap_or(false) && !success,
        success, result: value.get("result")?.as_object()?.clone(),
        error: value.get("error")?.as_str().map(str::to_string), duration_ms: value.get("duration_ms")?.as_u64()?,
        operator_notes: serde_json::from_value(value.get("operator_notes")?.clone()).ok()?,
        ended_by_sigsys: value.get("ended_by_sigsys").or_else(||value.get("syscall_filter_kill"))?.as_bool()?,
        events: serde_json::from_value(value.get("events")?.clone()).ok()?, limit_breach: breach,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_result_wait_observes_turn_cancellation() {
        let (sender, receiver) = mpsc::channel::<()>();
        let canceled = Arc::new(AtomicBool::new(false));
        let signal = canceled.clone();
        let (returned, answer) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _cancel = crate::sandbox::kill::cancel_processes_scoped(Some(canceled));
            returned.send(receive_while_turn_runs(&receiver, Duration::from_secs(3600))).unwrap();
        });
        signal.store(true, Ordering::SeqCst);
        let early = (0..1000).find_map(|_| {
            if let Ok(answer) = answer.try_recv() { return Some(answer); }
            std::thread::sleep(Duration::from_millis(1)); None
        });
        drop(sender);
        waiter.join().unwrap();
        assert!(matches!(early, Some(Err(mpsc::RecvTimeoutError::Timeout))), "the canceled wait only ended when its answer channel was released: {early:?}");
    }

    #[test]
    fn a_background_answer_is_not_kept_past_the_disk_reserve() {
        let dir = crate::storage::scratch::root().join(format!("pending-reserve-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let policy = crate::storage::perms::Policy::default();
        let answer = json!({"success": true, "result": {"answer": "a tool's long output"}});
        keep_an_answer(&dir.join("spacious.json"), &answer, policy).expect("the control failed: an answer was refused with space to spare");
        let _space = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024));
        let refused = keep_an_answer(&dir.join("short.json"), &answer, policy).expect_err("a background answer was kept past the disk reserve");
        assert!(refused.contains("free space"), "the refusal does not say how to fix it: {refused}");
        assert!(!dir.join("short.json").exists(), "a refused answer was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_answer_hands_its_spend_records_over_until_they_are_recorded_and_never_after() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a kept answer hands its spend records over until they are recorded and never after", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let rig = Rig::new();
        let id = "pending_kept_spend";
        let kept = rig.session.layout().session(rig.session.id()).join("pending_tools").join(format!("{id}.json"));
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        let spend = json!(["auxiliary_spend", {"source": "web search", "cost": 0.01}]);
        std::fs::write(&kept, serde_json::to_vec(&json!({"success": true, "result": {"answer": "found"}, "error": null, "duration_ms": 1, "operator_notes": [], "refused": false, "ended_by_sigsys": false, "events": [spend], "limit_breach": null})).unwrap()).unwrap();
        let first = rig.through_exec("Process", &json!({"action": "poll", "session_id": id}));
        let unrecorded = rig.through_exec("Process", &json!({"action": "poll", "session_id": id}));
        super::its_receipts_were_recorded(rig.session.layout(), rig.session.id(), id, rig.session.policy()).unwrap();
        let after = rig.through_exec("Process", &json!({"action": "poll", "session_id": id}));
        assert_eq!(first.events.len(), 1, "the control failed: the first read did not hand over the kept spend record: {:?}", first.error);
        assert_eq!(unrecorded.events.len(), 1, "a spend record nobody recorded yet was dropped by a read");
        assert!(after.events.is_empty(), "a read after the spend was recorded hands it over to be recorded again: {:?}", after.events);
        assert_eq!(after.result["answer"], json!("found"), "the answer itself was lost once its records were recorded");
    }

    #[test]
    fn a_moved_call_is_said_stopped_only_once_it_has_ended() {
        let moved = |id: &str, ends_when_asked: bool| {
            let (sender, receiver) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), Job { owner: Some("s_stopper".into()), tool: "Bash".into(), home: std::path::PathBuf::new(), cancel: cancel.clone(), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
            std::thread::spawn(move || {
                if ends_when_asked {
                    while !cancel.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let _ = sender.send(Outcome::fail("The tool was canceled.", Instant::now()));
                } else {
                    std::thread::sleep(Duration::from_millis(600));
                    drop(sender);
                }
            })
        };
        let ending = moved("pending_stop_ends", true);
        let running = moved("pending_stop_runs_on", false);
        let stranger = stop_a_moved_call("pending_stop_ends", "s_someone_else", Duration::from_millis(10));
        let ended = stop_a_moved_call("pending_stop_ends", "s_stopper", Duration::from_secs(5));
        let still = stop_a_moved_call("pending_stop_runs_on", "s_stopper", Duration::from_millis(100));
        ending.join().unwrap();
        running.join().unwrap();
        forget_a_row_call("pending_stop_ends");
        forget_a_row_call("pending_stop_runs_on");
        assert_eq!(stranger, None, "another session's call was stopped");
        assert_eq!(ended, Some(true), "control: a call that ended when asked is not said to have ended");
        assert_eq!(still, Some(false), "a call still running after the stop was asked is said to have ended");
    }

    #[test]
    fn a_kept_pending_answer_does_not_follow_a_replaced_parent() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a kept pending answer does not follow a replaced parent", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let rig = Rig::new();
        let layout = rig.session.layout();
        let directory = layout.session(rig.session.id()).join("pending_tools");
        std::fs::create_dir_all(&directory).unwrap();
        let id = "pending_checked";
        let path = directory.join(format!("{id}.json"));
        std::fs::write(&path, "chosen answer").unwrap();
        let outside = rig.root.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join(format!("{id}.json")), "outside answer").unwrap();
        let args = json!({"action":"poll", "session_id":id});
        assert!(owns_answer(layout, rig.session.id(), args.as_object().unwrap()));
        let result = read_kept_checked(layout, &path, || {
            std::fs::rename(&directory, directory.with_file_name("chosen")).unwrap();
            std::os::unix::fs::symlink(&outside, &directory).unwrap();
        });
        if let Ok(bytes) = result { assert_eq!(bytes, b"chosen answer", "read a pending answer through a replaced directory"); }
    }

    static MEASURE: Mutex<()> = Mutex::new(());

    struct Rig {
        root: std::path::PathBuf,
        project: std::path::PathBuf,
        session: crate::session::live::LiveSession,
    }

    impl Rig {
        fn new() -> Self {
            let root = crate::storage::scratch::root().join(format!("resolute-pending-{}", crate::session::live::new_id()));
            let project = root.join("project");
            std::fs::create_dir_all(&project).unwrap();
            let layout = crate::storage::Layout::at(root.join("home"));
            crate::storage::tree::ensure(&layout).unwrap();
            let session = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, &project.display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap();
            Self { root, project, session }
        }

        fn call(&self, command: &str) -> Outcome {
            self.call_with_notice_delay(command, Duration::from_millis(50))
        }

        fn call_with_notice_delay(&self, command: &str, after: Duration) -> Outcome {
            self.invoke_pending_gate("Bash", &json!({"command":command}), after)
        }

        fn invoke_pending_gate(&self, tool: &str, args: &Value, after: Duration) -> Outcome {
            self.invoke_pending_gate_within(tool, args, after, WITHOUT_A_BACKGROUND_PLACE_AT_MOST)
        }

        fn invoke_pending_gate_within(&self, tool: &str, args: &Value, after: Duration, without_a_place_most: Duration) -> Outcome {
            let _owner = crate::sandbox::kill::own_processes_scoped(self.session.id());
            let _held = crate::config::held::hold_for_this_session(&self.project, crate::config::from_str_for_test("sandbox=false\n"));
            let egress = Default::default();
            let project = self.project.display().to_string();
            let context = SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, message_approval: None, layout: self.session.layout(), project_path: &project, session_id: self.session.id(), call_id: "", policy: self.session.policy(), agent: None, seq: self.session.last_seq(), project: None, reporting_enabled: false, queue_limits: Default::default(), egress: &egress, sandbox: false, granted_paths: Vec::new() };
            run_notifying_within(super::super::exec::tickets_for(1).pop().unwrap(), tool, args, &self.project, &context, crate::sandbox::run::Waiver::None, after, without_a_place_most)
        }

        fn through_exec(&self, tool: &str, args: &Value) -> Outcome {
            self.through_exec_as(tool, args, None)
        }

        fn through_exec_as(&self, tool: &str, args: &Value, canary_control: Option<crate::tools::exec::CanaryControl>) -> Outcome {
            let _owner = crate::sandbox::kill::own_processes_scoped(self.session.id());
            let _held = crate::config::held::hold_for_this_session(&self.project, crate::config::from_str_for_test("sandbox=false\n"));
            let egress = Default::default();
            let project = self.project.display().to_string();
            let context = SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control, message_approval: None, layout: self.session.layout(), project_path: &project, session_id: self.session.id(), call_id: "", policy: self.session.policy(), agent: None, seq: self.session.last_seq(), project: None, reporting_enabled: false, queue_limits: Default::default(), egress: &egress, sandbox: false, granted_paths: Vec::new() };
            super::super::exec::run_on_ticket(super::super::exec::tickets_for(1).pop().unwrap(), tool, args, &self.project, Some(&context), crate::sandbox::run::Waiver::None)
        }

        fn until_it_began(&self) {
            let until = Instant::now() + Duration::from_secs(20);
            while !self.project.join("began").exists() && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
            assert!(self.project.join("began").exists(), "the command never started");
        }

        fn receive(&self, id: &str) -> Outcome {
            let path = self.session.layout().session(self.session.id()).join("pending_tools").join(format!("{id}.json"));
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(bytes) = std::fs::read(&path) {
                    let value: Value = serde_json::from_slice(&bytes).unwrap();
                    if value.get("success").is_some() { return kept_answer(value).unwrap(); }
                }
                assert!(Instant::now() < until, "the answer was not persisted");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            cancel_owner(self.session.id());
            crate::sandbox::kill::terminate_tree(self.session.id(), Duration::from_millis(100));
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }

    #[test]
    fn a_background_job_survives_a_long_wait_and_the_turns_idle_stop() {
        let _measure = MEASURE.lock().unwrap_or_else(|why| why.into_inner());
        let rig = Rig::new();
        let session_cancel = Arc::new(AtomicBool::new(false));
        let clock = crate::session::idle::TestClock::default();
        let driver = clock.ticking();
        let (waiting, alive, expired, premature) = crate::session::idle::with_clock(Duration::from_millis(700), clock.clone(), || {
            let watch = crate::session::idle::Watch::start(Some(session_cancel.clone())).unwrap();
            let turn_cancel = watch.cancellation();
            let _cancellation = crate::sandbox::kill::cancel_processes_scoped(Some(turn_cancel.clone()));
            let moved = rig.call_with_notice_delay("printf '%s' \"$$\" >background-pid; exec tail -f /dev/null", Duration::from_millis(20));
            let id = moved.result["background_session_id"].as_str().expect("the tool did not enter the background");
            for _ in 0..1000 {
                if rig.project.join("background-pid").exists() { break; }
                crate::session::idle::progress();
                std::thread::sleep(Duration::from_millis(5));
            }
            let pid: u32 = std::fs::read_to_string(rig.project.join("background-pid")).expect("the background process never started, so its lifetime was not measured").parse().unwrap();
            crate::session::idle::progress();
            let identity = crate::sandbox::kill::process_identity(pid);
            let waiting = rig.through_exec("Process", &json!({"action":"wait","session_id":id,"timeout":2400}));
            let premature = turn_cancel.load(Ordering::SeqCst);
            driver.stop();
            clock.advance(Duration::from_millis(701));
            for _ in 0..1000 {
                if turn_cancel.load(Ordering::SeqCst) { break; }
                std::thread::sleep(Duration::from_millis(10));
            }
            let alive = (0..100).all(|_| {
                let live = crate::sandbox::kill::disk_process_is_live(&identity);
                if live { std::thread::sleep(Duration::from_millis(5)); }
                live
            });
            let expired = watch.finish();
            session_cancel.store(true, Ordering::SeqCst);
            (waiting, alive, expired, premature)
        });
        assert!(waiting.error.is_none() && waiting.result["status"] == "running", "the long wait did not return a normal still-running result: {waiting:?}");
        assert!(!premature, "the long wait consumed the idle budget instead of returning progress");
        assert!(expired, "the later idle stop was never exercised");
        assert!(alive, "the turn's idle stop killed its already backgrounded process");
    }

    #[test]
    fn a_moved_project_install_keeps_its_cache_until_the_pending_answer_finishes() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("moved project install cache lifetime", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        if std::env::var_os("RESOLUTE_PENDING_CACHE_OBSERVER").is_none() {
            let bin = rig.root.join("bin");
            std::fs::create_dir(&bin).unwrap();
            let npm = bin.join("npm");
            std::fs::write(&npm, "#!/bin/sh\ncase \"$1\" in\ninstall) printf '%s' \"$npm_config_cache\" > first-cache; n=0; while [ ! -e release ]; do n=$((n+1)); [ \"$n\" -lt 1000 ] || exit 71; /bin/sleep 0.02; done;;\ni) printf '%s' \"$npm_config_cache\" > second-cache;;\n*) exit 72;;\nesac\n").unwrap();
            std::fs::set_permissions(&npm, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            let inherited = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
            let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited))).unwrap();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tools::pending::tests::a_moved_project_install_keeps_its_cache_until_the_pending_answer_finishes", "--nocapture"])
                .env("RESOLUTE_PENDING_CACHE_OBSERVER", "enabled").env("PATH", path)
                .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
            struct Observer(Option<std::process::Child>);
            impl Drop for Observer {
                fn drop(&mut self) { if let Some(child) = self.0.as_mut() { let _ = child.kill(); let _ = child.wait(); } }
            }
            let mut observer = Observer(Some(child));
            let deadline = Instant::now() + Duration::from_secs(60);
            while observer.0.as_mut().unwrap().try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline, "the isolated pending observer exceeded its bounded wait");
                std::thread::sleep(Duration::from_millis(20));
            }
            let output = observer.0.take().unwrap().wait_with_output().unwrap();
            eprintln!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success(), "the isolated pending cache observer failed: {}", output.status);
            return;
        }
        let measured = Instant::now();
        std::fs::write(rig.project.join("package.json"), "{}").unwrap();
        std::fs::write(rig.project.join(".npmrc"), "offline=true\nignore-scripts=true\naudit=false\nfund=false\n").unwrap();
        let scratch = crate::sandbox::netns::session_scratch().unwrap();
        let moved = rig.call_with_notice_delay("npm install", Duration::from_millis(100));
        assert!(is_running(&moved.result), "the first install did not enter the moved protocol: {:?} {:?}", moved.result, moved.error);
        let id = moved.result["background_session_id"].as_str().unwrap();
        assert!(id.starts_with("pending_"));
        let first_record = rig.project.join("first-cache");
        assert!(until_it_holds(|| first_record.is_file()), "the first cache observer never started");
        let first = std::path::PathBuf::from(std::fs::read_to_string(first_record).unwrap());
        assert!(first.is_dir(), "the moved observer received no live cache");
        assert!(first.starts_with(scratch.join("tmp")), "the observer used a different session temporary directory: {first:?} {scratch:?}");
        std::fs::write(first.join("in-use"), "retained").unwrap();
        assert!(moved_call_running_now(id).is_some_and(|job| job.alive), "the first observer ended before the second preparation");
        let foreground = rig.call_with_notice_delay("npm i", Duration::from_secs(10));
        assert!(foreground.success, "the foreground install failed: {:?} {:?}", foreground.result, foreground.error);
        assert!(!foreground.result.contains_key("background_session_id"), "the foreground control was moved");
        let second = std::path::PathBuf::from(std::fs::read_to_string(rig.project.join("second-cache")).unwrap());
        assert_ne!(first, second, "the two calls reused the cache");
        assert_eq!(first.parent(), second.parent(), "the second preparation used a different session scratch context");
        assert_eq!(std::fs::read_to_string(first.join("in-use")).ok().as_deref(), Some("retained"), "the second preparation deleted a live moved cache");
        assert!(moved_call_running_now(id).is_some_and(|job| job.alive), "the first observer ended during the second preparation");
        assert!(!second.exists(), "the completed foreground install retained its cache");
        std::fs::write(rig.project.join("release"), "release").unwrap();
        let completed = rig.through_exec("Process", &json!({"action": "wait", "session_id": id, "timeout": 10}));
        assert!(completed.success, "the pending answer failed: {:?} {:?}", completed.result, completed.error);
        assert_eq!(completed.result["status"], "completed");
        assert!(moved_call_running_now(id).is_none(), "the completed pending observer still runs");
        assert!(until_it_holds(|| !first.exists()), "the completed pending install retained its cache");
        eprintln!("measured moved pending protocol, shared-scratch live-cache preservation, foreground cleanup and eventual pending completion cleanup in {:?}", measured.elapsed());
    }

    #[test]
    fn a_finished_unread_answer_releases_its_background_place() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let notice = rig.call("sleep 0.2; printf preserved");
        let id = notice.result["background_session_id"].as_str().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id) && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
        assert!(!jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id), "a finished unread answer holds a background place");
        let value: Value = serde_json::from_slice(&std::fs::read(notice.result["result_path"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!(kept_answer(value).unwrap().result["stdout"], "preserved");
    }

    #[test]
    fn a_background_worker_keeps_the_inherited_stop_flag() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let flag = Arc::new(AtomicBool::new(false));
        let notice = {
            let _stop = crate::sandbox::kill::stop_with_scoped(Some(flag.clone()));
            rig.call("printf started; : > began; sleep 30")
        };
        rig.until_it_began();
        let id = notice.result["background_session_id"].as_str().unwrap();
        assert_eq!(notice.result["status"], "running");
        flag.store(true, Ordering::SeqCst);
        let answer = rig.receive(id);
        assert!(!answer.success);
        assert!(answer.error.as_deref().unwrap().contains("canceled"));
        assert!(answer.result["stdout"].as_str().unwrap().contains("started"));
    }

    #[test]
    fn stopping_a_backgrounded_tree_ends_its_walk() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("stopping a backgrounded tree ends its walk", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        for outer in 0..40 {
            for inner in 0..4 {
                std::fs::create_dir_all(rig.project.join(format!("d{outer}/e{inner}"))).unwrap();
            }
        }
        let began = super::super::inspect::list_slowly_under(Some(rig.project.clone()));
        struct RestoreListing;
        impl Drop for RestoreListing {
            fn drop(&mut self) { let _ = super::super::inspect::list_slowly_under(None); }
        }
        let _listing = RestoreListing;
        let notice = rig.invoke_pending_gate("Tree", &json!({"depth": 10}), Duration::from_millis(50));
        let id = notice.result["background_session_id"].as_str().unwrap().to_string();
        assert_eq!(notice.result["status"], "running");
        let by = Instant::now() + Duration::from_secs(20);
        while !began.load(Ordering::SeqCst) {
            assert!(Instant::now() < by, "the pending Tree never entered its walk");
            std::thread::sleep(Duration::from_millis(10));
        }
        let asked = Instant::now();
        let stopped = super::super::process::stop_a_sessions_job(rig.session.id(), &id, &rig.project).unwrap();
        assert_eq!(stopped["killed"], json!(true));
        let ended_after = asked.elapsed();
        assert!(ended_after < Duration::from_secs(2), "Tree did not stop promptly: {ended_after:?}");
        let answer = rig.through_exec("Process", &json!({"action":"poll", "session_id":id}));
        assert_eq!(answer.result["status"], "failed", "Process did not return the stopped Tree's retained answer: {:?}", answer.result);
        assert_eq!(answer.result["background_session_id"], id);
        eprintln!("Tree ended {ended_after:?} after its stop: {:?}", answer.error);
        assert!(!answer.success);
        assert!(answer.error.as_deref().unwrap().contains("stopped before it finished"), "{:?}", answer.error);
    }

    #[test]
    fn ending_an_owner_cancels_and_retires_its_jobs() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let notice = rig.call("printf started; : > began; sleep 30");
        rig.until_it_began();
        let id = notice.result["background_session_id"].as_str().unwrap();
        let job = jobs().lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned().unwrap();
        cancel_owner(rig.session.id());
        assert!(!jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id));
        let answer = job.receiver.lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(!answer.success);
        assert!(answer.error.as_deref().unwrap().contains("canceled"));
    }

    #[test]
    fn a_completed_answer_is_kept_after_its_memory_entry_retires() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let notice = rig.call("sleep 0.2; printf preserved");
        let id = notice.result["background_session_id"].as_str().unwrap();
        rig.receive(id);
        let until = Instant::now() + Duration::from_secs(3);
        while jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id) && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
        assert!(!jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id), "a received answer still holds its memory entry");
        for _ in 0..3 {
            let answer = rig.through_exec("Process", &json!({"action":"poll","session_id":id}));
            assert!(answer.success, "{:?}", answer.error);
            assert_eq!(answer.result["stdout"], "preserved");
            assert_eq!(answer.result["status"], "completed");
        }
        let value: Value = serde_json::from_slice(&std::fs::read(notice.result["result_path"].as_str().unwrap()).unwrap()).unwrap();
        let kept = kept_answer(value).unwrap();
        assert_eq!(kept.result["stdout"], "preserved");
    }

    #[test]
    fn canceling_a_pending_call_frees_its_place_and_keeps_its_answer() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let notice = rig.call("printf started; : > began; sleep 30");
        let id = notice.result["background_session_id"].as_str().unwrap();
        rig.until_it_began();
        let _owner = crate::sandbox::kill::own_processes_scoped(rig.session.id());
        control(json!({"action":"kill","session_id":id}).as_object().unwrap(), None).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id) && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
        assert!(!jobs().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id), "a canceled call still holds a background place");
        let value: Value = serde_json::from_slice(&std::fs::read(notice.result["result_path"].as_str().unwrap()).unwrap()).unwrap();
        let answer = kept_answer(value).unwrap();
        assert!(!answer.success);
        assert!(answer.error.as_deref().unwrap().contains("canceled"));
        assert!(answer.result["stdout"].as_str().unwrap().contains("started"));
    }

    #[test]
    fn an_admitted_call_is_not_cut_when_another_owner_fills_the_table() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let (sent, received) = mpsc::channel();
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let rig = Rig::new();
                sent.send((rig.project.clone(), rig.session.layout().root().to_path_buf(), Instant::now())).unwrap();
                let notice = rig.call_with_notice_delay("printf admitted; : > began; sleep 6; printf completed", Duration::from_secs(5));
                let answer = match notice.result.get("background_session_id").and_then(Value::as_str) {
                    Some(id) => rig.receive(id),
                    None => notice,
                };
                assert!(answer.success, "an admitted call was cut at its notice: {:?}", answer.error);
                assert_eq!(answer.result.get("stdout"), Some(&json!("admittedcompleted")), "an admitted call was cut at its notice");
            });
            let (project, home, began) = received.recv().unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            while !project.join("began").exists() && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
            assert!(project.join("began").exists(), "the command never began");
            assert!(began.elapsed() < Duration::from_millis(4900), "the table was not filled before the notice");
            {
                let mut table = jobs().lock().unwrap_or_else(|e| e.into_inner());
                for number in 0..64 {
                    let (_, receiver) = mpsc::channel();
                    table.insert(format!("pending_fill_{number}"), Job { owner: Some(format!("other_{}", number / 16)), tool: "Bash".into(), home: home.clone(), cancel: Arc::new(AtomicBool::new(false)), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
                }
            }
            let finished = worker.join();
            cancel_under(&home);
            finished.unwrap();
        });
    }

    #[test]
    fn other_sessions_cannot_fill_the_foreground_background_table() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        {
            let mut table = jobs().lock().unwrap_or_else(|e| e.into_inner());
            for number in 0..64 {
                let (_, receiver) = mpsc::channel();
                table.insert(format!("pending_other_{number}"), Job { owner: Some(format!("other_{}", number / 16)), tool: "Bash".into(), home: rig.session.layout().root().to_path_buf(), cancel: Arc::new(AtomicBool::new(false)), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
            }
        }
        let answer = rig.call_with_notice_delay("printf foreground", Duration::from_secs(20));
        cancel_under(rig.session.layout().root());
        assert!(answer.success, "{:?}", answer.error);
        assert_eq!(answer.result["stdout"], "foreground");
    }

    #[test]
    fn polling_and_canceling_do_not_wait_behind_an_answer_waiter() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let (_, receiver) = mpsc::channel();
        let answer = Arc::new(Mutex::new(None));
        let canceled = Arc::new(AtomicBool::new(false));
        jobs().lock().unwrap_or_else(|e| e.into_inner()).insert("pending_waiter".into(), Job { owner: Some(rig.session.id().into()), tool: "Bash".into(), home: rig.session.layout().root().to_path_buf(), cancel: canceled.clone(), receiver: Arc::new(Mutex::new(receiver)), answer: answer.clone(), started: Instant::now(), _place: None });
        let held = answer.lock().unwrap();
        for action in ["poll", "kill"] {
            let returned = rig.through_exec("Process", &json!({"action":action,"session_id":"pending_waiter"}));
            assert_eq!(returned.result["background_session_id"], "pending_waiter", "recovery waited behind a waiter");
        }
        assert!(canceled.load(Ordering::SeqCst));
        drop(held);
    }

    #[test]
    fn a_waiter_blocked_on_another_answer_reader_observes_turn_cancellation() {
        let _measure = MEASURE.lock().unwrap_or_else(|why| why.into_inner());
        let rig = Rig::new();
        let (_sender, receiver) = mpsc::channel();
        let answer = Arc::new(Mutex::new(None));
        let job_cancel = Arc::new(AtomicBool::new(false));
        let id = "pending_contended_waiter";
        let owner = rig.session.id().to_string();
        jobs().lock().unwrap_or_else(|why| why.into_inner()).insert(id.into(), Job { owner: Some(owner.clone()), tool: "Bash".into(), home: rig.session.layout().root().to_path_buf(), cancel: job_cancel.clone(), receiver: Arc::new(Mutex::new(receiver)), answer: answer.clone(), started: Instant::now(), _place: None });
        let held = answer.lock().unwrap();
        let canceled = Arc::new(AtomicBool::new(false));
        let signal = canceled.clone();
        let (returned, received) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _owner = crate::sandbox::kill::own_processes_scoped(&owner);
            let _cancellation = crate::sandbox::kill::cancel_processes_scoped(Some(canceled));
            let began = Instant::now();
            let result = control(json!({"action":"wait", "session_id":id, "timeout":2}).as_object().unwrap(), None).unwrap();
            returned.send((began.elapsed(), result)).unwrap();
        });
        std::thread::sleep(Duration::from_millis(150));
        signal.store(true, Ordering::SeqCst);
        let early = (0..200).find_map(|_| {
            if let Ok(answer) = received.try_recv() { return Some(answer); }
            std::thread::sleep(Duration::from_millis(5)); None
        });
        drop(held);
        waiter.join().unwrap();
        let (_, result) = early.expect("turn cancellation waited for another reader to release the pending answer lock");
        assert_eq!(result.result["background_session_id"], id);
        assert!(!job_cancel.load(Ordering::SeqCst), "canceling the wait killed a background job from an earlier turn");
    }

    #[test]
    fn more_side_by_side_calls_than_the_background_budget_are_all_admitted() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let answers: Vec<Outcome> = std::thread::scope(|scope| {
            let calls: Vec<_> = (0..20).map(|_| scope.spawn(|| rig.call_with_notice_delay("sleep 1; printf side-by-side", Duration::from_secs(20)))).collect();
            calls.into_iter().map(|call| call.join().unwrap()).collect()
        });
        let refused: Vec<_> = answers.iter().filter_map(|answer| answer.error.clone()).collect();
        assert!(refused.is_empty(), "side-by-side calls with nothing in the background were refused: {refused:?}");
        assert!(answers.iter().all(|answer| answer.result["stdout"] == "side-by-side"), "a side-by-side call did not run");
    }

    #[test]
    fn a_side_by_side_call_still_starting_when_another_finishes_is_left_running() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a side by side call still starting when another finishes is left running", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let (answer, survived) = std::thread::scope(|scope| {
            let call = scope.spawn(|| rig.call_with_notice_delay(": > began; while [ ! -e go ]; do sleep 0.01; done; printf finished", Duration::from_secs(20)));
            rig.until_it_began();
            let _owner = crate::sandbox::kill::own_processes_scoped(rig.session.id());
            let mut neighbor = std::process::Command::new("sleep");
            neighbor.arg("30");
            let mut starting = crate::sandbox::kill::spawn_owned(&mut neighbor).unwrap();
            std::fs::write(rig.project.join("go"), "").unwrap();
            let answer = call.join().unwrap();
            let survived = starting.try_wait().unwrap().is_none();
            let _ = starting.kill();
            let _ = starting.wait();
            (answer, survived)
        });
        assert_eq!(answer.result["stdout"], "finished", "the control failed: the call did not run to its end: {:?}", answer.error);
        assert!(answer.error.is_none(), "a call that left nothing behind was refused for a neighbor's process: {:?}", answer.error);
        assert!(survived, "a call that finished stopped a side-by-side call's process that was still starting");
    }

    #[test]
    fn process_kill_stops_a_child_session_that_a_canary_watches() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let home = rig.session.layout().root().to_path_buf();
        let registry = crate::daemon::registry::Registry::new(home.clone(), crate::daemon::perm::Broker::new());
        let child = registry.start(&rig.project.display().to_string(), None, None).unwrap();
        crate::tools::jobs::a_child_session(&child, rig.session.id(), &home);
        let listed = rig.through_exec("Process", &json!({"action":"list"}));
        let killed = rig.through_exec("Process", &json!({"action":"kill","session_id": child}));
        let ended = crate::session::Meta::read(rig.session.layout(), &child).is_some_and(|meta| meta.state.is_terminal());
        let _ = registry.kill(&child, true);
        assert!(Value::Object(listed.result.clone()).to_string().contains(&child), "Process `list` does not show the child session the canary refusal tells the model to stop: {:?}", listed.result);
        assert!(killed.error.is_none() && ended, "Process `kill`, which the canary refusal names, did not stop a child session the session started: {:?} (ended: {ended})", killed.error);
    }

    #[test]
    fn a_child_session_a_canary_rule_stopped_names_the_rule_in_its_own_log() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let home = rig.session.layout().root().to_path_buf();
        let registry = crate::daemon::registry::Registry::new(home.clone(), crate::daemon::perm::Broker::new());
        let control = crate::tools::exec::CanaryControl::from_call(&crate::mcp::ExternalCall {
            call_id: "canary_control".into(),
            client: "canary rule".into(),
            client_name: json!({"canary_id":"c_child", "rule":"runtime_over"}).to_string(),
            tool: "Process".into(),
            args: serde_json::Map::new(),
        }).expect("the control failed: a canary control could not be built");
        let mut given = Vec::new();
        for control in [Some(control), None] {
            let child = registry.start(&rig.project.display().to_string(), None, None).unwrap();
            crate::tools::jobs::a_child_session(&child, rig.session.id(), &home);
            let killed = rig.through_exec_as("Process", &json!({"action":"kill","session_id": child}), control);
            let until = Instant::now() + Duration::from_secs(10);
            let ended = loop {
                let end = crate::events::log::EventLog::open(rig.session.layout(), &child, rig.session.policy(), crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES)
                    .ok().and_then(|log| log.read_all().ok()).into_iter().flatten()
                    .find(|event| event.event_type == "session_end")
                    .map(|event| event.payload.get("reason_given").and_then(Value::as_str).map(str::to_string));
                if end.is_some() || Instant::now() >= until { break end; }
                std::thread::sleep(Duration::from_millis(50));
            };
            let _ = registry.kill(&child, true);
            assert!(killed.success, "Process `kill` did not stop the child session: {:?}", killed.error);
            given.push(ended.expect("the stopped child session never wrote its end"));
        }
        assert_eq!(given[0].as_deref(), Some("stopped by canary rule runtime_over"), "a child session a canary rule stopped records an unexplained kill in its own log");
        assert_eq!(given[1], None, "the control failed: a kill no canary asked for was attributed to one");
    }

    #[test]
    fn calls_moved_to_the_background_without_a_canary_take_the_background_job_places() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let moved: Vec<String> = (0..crate::tools::canary::PER_AGENT_LIMIT).map(|at| format!("pending_unwatched_{at}_{}", rig.session.id())).collect();
        for id in &moved {
            let (_, receiver) = mpsc::channel();
            jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Job { owner: Some(rig.session.id().into()), tool: "Bash".into(), home: rig.session.layout().root().to_path_buf(), cancel: Arc::new(AtomicBool::new(false)), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
        }
        let room = crate::tools::canary::actions::room_for_a_job(rig.session.layout(), rig.session.id(), None, crate::tools::canary::actions::JobFor::Starting);
        jobs().lock().unwrap_or_else(|e| e.into_inner()).retain(|id, _| !moved.contains(id));
        assert!(room.is_err(), "ten calls running in the background with no canary left room for another background job, so the canary limits are not the background-job limits the manual says they are");
    }

    #[test]
    fn a_call_does_not_move_to_the_background_past_the_canary_limits() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a call does not move to the background past the canary limits", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let watched = rig.project.join("held.log");
        std::fs::write(&watched, "x").unwrap();
        for held in 0..crate::tools::canary::PER_AGENT_LIMIT {
            let created = rig.through_exec("Canary", &json!({"action": "create", "name": format!("held-{held}"), "target_type": "file", "target": watched.display().to_string(), "interval_sec": 60, "metrics": ["size_bytes"], "completion_criteria": ["file_stalled=3"]}));
            assert!(created.success, "the control failed: {:?}", created.error);
        }
        let answer = rig.call_with_notice_delay(": > began; sleep 2; printf finished", Duration::from_millis(200));
        assert_eq!(answer.result.get("stdout"), Some(&json!("finished")), "a call moved to the background with every background-job place taken, so it runs with no canary past the limits: {:?} {:?}", answer.result, answer.error);
    }

    #[test]
    fn a_call_takes_a_background_place_at_its_notice_and_its_end_frees_it() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let held = || pending_places().lock().unwrap_or_else(|e| e.into_inner()).get(rig.session.id()).copied().unwrap_or(0);
        let quick = rig.call_with_notice_delay("printf quick", Duration::from_secs(20));
        assert_eq!(quick.result["stdout"], "quick", "the control call did not run: {:?}", quick.error);
        assert_eq!(held(), 0, "a call that answered before its notice holds a background place");
        let notice = rig.call("printf started; : > began; sleep 30");
        rig.until_it_began();
        assert!(is_running(&notice.result), "{:?}", notice.error);
        assert_eq!(held(), 1, "a call in the background holds no place");
        let _owner = crate::sandbox::kill::own_processes_scoped(rig.session.id());
        control(json!({"action":"kill","session_id":notice.result["background_session_id"]}).as_object().unwrap(), None).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while held() != 0 && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
        assert_eq!(held(), 0, "a canceled background call kept its place");
    }

    #[test]
    fn a_call_admitted_before_the_budget_filled_waits_in_the_foreground_rather_than_overfill_it() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let held = || pending_places().lock().unwrap_or_else(|e| e.into_inner()).get(rig.session.id()).copied().unwrap_or(0);
        let mut taken: Vec<_> = (0..BACKGROUND_PLACES - 1).map(|_| take_background_place(rig.session.id()).unwrap()).collect();
        let answer = std::thread::scope(|scope| {
            let call = scope.spawn(|| rig.call_with_notice_delay(": > began; sleep 6; printf finished", Duration::from_secs(3)));
            rig.until_it_began();
            taken.push(take_background_place(rig.session.id()).expect("the last place was free while the call was admitted"));
            call.join().unwrap()
        });
        assert_eq!(held(), BACKGROUND_PLACES, "a call moved into a full background budget");
        assert_eq!(answer.result["stdout"], "finished", "the call did not finish in the foreground: {:?} {:?}", answer.result, answer.error);
        drop(taken);
        assert_eq!(held(), 0, "the places were not released");
    }

    #[test]
    fn a_call_that_cannot_move_to_a_full_background_moves_past_the_limit_at_its_bound_and_still_finishes() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        assert!(crate::sandbox::kill::turn_deadline_of_this_thread().is_none(), "the control: this thread carries a turn deadline, so the bound below is not the only one");
        let mut taken: Vec<_> = (0..BACKGROUND_PLACES - 1).map(|_| take_background_place(rig.session.id()).unwrap()).collect();
        let began = Instant::now();
        let (tx, rx) = mpsc::channel();
        let answer = std::thread::scope(|scope| {
            scope.spawn(|| { let _ = tx.send(rig.invoke_pending_gate_within("Bash", &json!({"command": ": > began; sleep 2; : > finished; printf done"}), Duration::from_millis(400), Duration::from_millis(300))); });
            rig.until_it_began();
            taken.push(take_background_place(rig.session.id()).expect("the last place was free while the call was admitted"));
            rx.recv_timeout(Duration::from_secs(10))
        });
        let took = began.elapsed();
        let answer = answer.expect("a foreground call with no background place and no turn deadline was still waiting 10 s past a 300 ms bound");
        assert!(rig.project.join("began").exists(), "the control: the call never started, so its move proves nothing");
        assert!(answer.error.is_none() && answer.result["status"] == "running" && answer.result["background_session_id"].is_string(), "the call was ended instead of moved: {:?} {:?}", answer.result, answer.error);
        assert!(took < Duration::from_millis(1900), "the turn was held until the call would have finished: {took:?}");
        assert_eq!(answer.result["past_the_background_limit"], true, "{:?}", answer.result);
        let notice = answer.result["notice"].as_str().unwrap_or_default();
        assert!(notice.contains("moved to the background past the limit") && notice.contains("this session's background limits were full") && notice.contains("Free room in this session"), "{notice}");
        assert!(answer.operator_notes.iter().any(|note| note.contains("past the limit")), "the session was not told: {:?}", answer.operator_notes);
        let until = Instant::now() + Duration::from_secs(10);
        while !rig.project.join("finished").exists() && Instant::now() < until { std::thread::sleep(Duration::from_millis(50)); }
        assert!(rig.project.join("finished").exists(), "the call moved past the limit did not live on to finish its work");
        let received = rig.through_exec("Process", &json!({"action":"wait","session_id":answer.result["background_session_id"],"timeout":10}));
        drop(taken);
        assert!(serde_json::Value::Object(received.result.clone()).to_string().contains("done"), "the moved call's own answer did not come back as done: {:?} {:?}", received.result, received.error);
    }

    #[test]
    fn a_full_daemon_wide_limit_is_named_with_what_can_be_done_then() {
        let daemon = moved_past_the_background_limit(Duration::from_secs(1800), "Canary: the daemon already has 50 active canaries and the limit is 50.");
        let session = moved_past_the_background_limit(Duration::from_secs(1800), "Call capacity reached: at most 16 calls may run in the background per session.");
        assert!(daemon.contains("the daemon's limit on background jobs was full") && daemon.contains("anywhere on this daemon") && !daemon.contains("Free room in this session"), "{daemon}");
        assert!(session.contains("this session's background limits were full") && session.contains("Free room in this session with Process"), "{session}");
        assert!(daemon.contains("for 30 more minutes"), "{daemon}");
    }

    #[test]
    fn a_full_owner_budget_still_allows_process_cancellation() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let _held: Vec<_> = (0..BACKGROUND_PLACES).map(|_| take_background_place(rig.session.id()).unwrap()).collect();
        let canceled = Arc::new(AtomicBool::new(false));
        {
            let mut table = jobs().lock().unwrap_or_else(|e| e.into_inner());
            for number in 0..16 {
                let (_, receiver) = mpsc::channel();
                table.insert(format!("pending_cancel_{number}"), Job { owner: Some(rig.session.id().into()), tool: "Bash".into(), home: rig.session.layout().root().to_path_buf(), cancel: canceled.clone(), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
            }
        }
        let answer = rig.through_exec("Process", &json!({"action":"kill","session_id":"pending_cancel_0"}));
        assert!(canceled.load(Ordering::SeqCst), "the full background budget blocked cancellation: {:?}", answer.error);
    }

    fn job_canary(rig: &Rig, id: &str) -> crate::tools::canary::state::Canary {
        crate::tools::canary::state::find_by_name(rig.session.layout(), None, id).expect("the job has no canary")
    }

    #[test]
    fn a_background_job_without_a_canary_starts_nothing_and_answers_with_the_fill_in() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let call = json!({"command": "touch began; sleep 30", "background": true});
        let refused = super::super::exec::preflight("Bash", &call).expect_err("preflight let a background job through without a canary");
        let answered = rig.through_exec("Bash", &call);
        assert!(!answered.success, "a background job started without a canary: {:?}", answered.result);
        for said in [refused.as_str(), answered.error.as_deref().unwrap_or_default()] {
            for field in ["Nothing was started", "\"expected_sec\"", "\"remind_after_sec\"", "\"watch\"", "Reporting and canaries"] {
                assert!(said.contains(field), "the fill-in prompt lacks {field}: {said}");
            }
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(!rig.project.join("began").exists(), "the job ran although it was refused");
        let foreground = super::super::exec::preflight("Bash", &json!({"command": "true", "canary": {"expected_sec": 5}}));
        assert!(foreground.is_err_and(|why| why.contains("background: true")), "a canary on a foreground call was silently ignored");
    }

    #[test]
    fn a_background_job_with_its_canary_starts_and_is_watched_by_it() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let call = json!({"command": "touch began; sleep 30", "background": true, "canary": {"expected_sec": 60, "remind_after_sec": 90, "watch": ["disk_full=99"]}});
        super::super::exec::preflight("Bash", &call).expect("a complete canary was refused");
        let started = rig.through_exec("Bash", &call);
        assert!(started.success, "{:?}", started.error);
        let id = started.result["background_session_id"].as_str().unwrap().to_string();
        rig.until_it_began();
        let canary = job_canary(&rig, &id);
        assert_eq!(started.result["canary"]["canary_id"], json!(canary.id));
        assert_eq!(started.result["canary"]["expected_sec"], json!(60));
        assert_eq!((canary.target_type.as_str(), canary.target.as_str()), ("job", id.as_str()));
        let alerts: Vec<String> = canary.alerts.iter().map(|alert| alert.name().to_string()).collect();
        assert_eq!(alerts, ["runtime_over", "disk_full"]);
        assert_eq!(canary.alerts[0].0.number, Some(90.0));
        assert_eq!(canary.completion.iter().map(|met| met.0.name.as_str()).collect::<Vec<_>>(), ["process_exit"]);
        let _ = rig.through_exec("Process", &json!({"action": "kill", "session_id": id}));
    }

    #[test]
    fn a_canary_the_rules_cannot_keep_starts_nothing() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        for (canary, said) in [
            (json!({"remind_after_sec": 60}), "`expected_sec` in `canary` is required"),
            (json!({"expected_sec": 0}), "from 1 to 604800"),
            (json!({"expected_sec": 60, "remind_me": 5}), "no rule `remind_me`"),
            (json!({"expected_sec": 60, "watch": ["no_output_for_sec=30"]}), "no_output_for_sec"),
            (json!({"expected_sec": 60, "watch": "process_dead"}), "list of strings"),
        ] {
            let call = json!({"command": "touch began; sleep 30", "background": true, "canary": canary});
            let refused = rig.through_exec("Bash", &call);
            assert!(!refused.success, "{canary} was accepted");
            let why = refused.error.unwrap_or_default();
            assert!(why.contains(said) && why.contains("Nothing was started"), "{canary}: {why}");
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(!rig.project.join("began").exists(), "a job ran under rules that were refused");
    }

    #[test]
    fn a_command_still_running_at_its_notice_is_moved_and_asks_for_its_canary() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let moved = rig.call_with_notice_delay("touch began; sleep 30", Duration::from_millis(300));
        let id = moved.result["background_session_id"].as_str().expect("the command was not moved").to_string();
        let notice = moved.result["notice"].as_str().unwrap_or_default();
        for field in ["Process with action `canary`", id.as_str(), "\"expected_sec\"", "Reporting and canaries"] {
            assert!(notice.contains(field), "the moved command's notice lacks {field}: {notice}");
        }
        let unanswered = rig.through_exec("Process", &json!({"action": "canary", "session_id": id}));
        assert!(unanswered.error.as_deref().is_some_and(|why| why.contains("still running") && why.contains(&id)), "{:?}", unanswered.error);
        let given = rig.through_exec("Process", &json!({"action": "canary", "session_id": id, "canary": {"expected_sec": 120}}));
        assert!(given.success, "{:?}", given.error);
        let canary = job_canary(&rig, &id);
        assert_eq!(given.result["canary_id"], json!(canary.id));
        assert_eq!(canary.alerts[0].0.number, Some(120.0), "the reminder falls back to the expected time");
        assert_eq!((canary.target_type.as_str(), canary.target.as_str()), ("job", id.as_str()));
        let mut watching = canary.clone();
        assert_eq!(crate::tools::canary::sample::tick(&mut watching).completed, None, "the moved command still runs");
        let _ = rig.through_exec("Process", &json!({"action": "kill", "session_id": id}));
        assert!(until_it_holds(|| crate::tools::canary::sample::tick(&mut canary.clone()).completed.is_some()), "the canary never saw the moved command end");
    }

    fn until_it_holds(holds: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if holds() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        holds()
    }

    fn running_with(arguments: &str) -> Vec<u32> {
        std::fs::read_dir("/proc").into_iter().flatten().filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
            .filter(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| String::from_utf8_lossy(&line).replace('\0', " ").trim_end() == arguments))
            .collect()
    }

    fn with_rules(command: &str, rules: Value) -> Value {
        json!({"command": command, "background": true, "canary": rules})
    }

    #[test]
    fn the_job_past_the_canary_limit_never_starts() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("the job past the canary limit never starts", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let watched = rig.project.join("held.log");
        std::fs::write(&watched, "x").unwrap();
        for held in 0..crate::tools::canary::PER_AGENT_LIMIT {
            let created = rig.through_exec("Canary", &json!({"action": "create", "name": format!("held-{held}"), "target_type": "file", "target": watched.display().to_string(), "interval_sec": 60, "metrics": ["size_bytes"], "completion_criteria": ["file_stalled=3"]}));
            assert!(created.success, "{:?}", created.error);
        }
        let refused = rig.through_exec("Bash", &with_rules("touch began; sleep 30", json!({"expected_sec": 60})));
        let why = refused.error.clone().unwrap_or_default();
        assert!(!refused.success && why.contains("limit") && why.contains("Nothing was started"), "{why}");
        std::thread::sleep(Duration::from_millis(500));
        assert!(!rig.project.join("began").exists(), "the job ran before the canary limit was checked");
    }

    #[test]
    fn a_background_job_is_watched_while_what_it_left_running_still_runs() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let started = rig.through_exec("Bash", &with_rules("touch began; sleep 4247 & echo ready", json!({"expected_sec": 60})));
        assert!(started.success, "{:?}", started.error);
        let id = started.result["background_session_id"].as_str().unwrap().to_string();
        rig.until_it_began();
        std::thread::sleep(Duration::from_millis(800));
        let canary = job_canary(&rig, &id);
        let tick = crate::tools::canary::sample::tick(&mut canary.clone());
        let left = running_with("sleep 4247");
        let _ = rig.through_exec("Process", &json!({"action": "kill", "session_id": id}));
        for pid in running_with("sleep 4247") { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
        assert_eq!(left.len(), 1, "the job did not leave its sleep running, so nothing was measured");
        assert_eq!(tick.completed, None, "the canary called the job ended while the sleep it started still ran: {:?}", tick.metrics);
    }

    #[test]
    fn a_foreground_command_that_leaves_work_running_is_stopped_and_asked_for_its_canary() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let answered = rig.through_exec("Bash", &json!({"command": "setsid sh -c 'exec sleep 4248' </dev/null >/dev/null 2>&1 & echo ready"}));
        let stopped = until_it_holds(|| running_with("sleep 4248").is_empty());
        for pid in running_with("sleep 4248") { let _ = std::process::Command::new("kill").args(["-KILL", &pid.to_string()]).status(); }
        let why = answered.error.clone().unwrap_or_default();
        assert!(!answered.success, "a command that left work running was reported as done: {:?}", answered.result);
        for field in ["background: true", "\"expected_sec\"", "stopped"] {
            assert!(why.contains(field), "the answer lacks {field}: {why}");
        }
        assert!(answered.result["stdout"].as_str().unwrap_or_default().contains("ready"), "{:?}", answered.result);
        assert!(stopped, "what the command left running was not stopped");
        let control = rig.through_exec("Bash", &json!({"command": "sleep 0.2 & wait; echo done"}));
        assert!(control.success, "a command that waited for its own child was refused: {:?}", control.error);
    }

    #[test]
    fn a_command_that_hands_its_work_to_a_service_is_refused_before_it_runs() {
        for command in [
            "systemd-run --user sleep 100",
            "sudo -n systemd-run sleep 1",
            "echo 'sleep 9' | at now + 1 minute",
            "sh -c 'tmux new-session -d sleep 100'",
            "screen -dmS work sleep 100",
            "env A=1 nohup daemonize /bin/sleep 9",
            "cd /tmp && batch < job.txt",
        ] {
            for background in [false, true] {
                let call = json!({"command": command, "background": background, "canary": if background { json!({"expected_sec": 60}) } else { Value::Null }});
                let refused = super::super::exec::preflight("Bash", &call);
                assert!(refused.as_ref().is_err_and(|why| why.contains("outside this job") && why.contains("Nothing was run")), "{command} (background {background}): {refused:?}");
            }
        }
        for command in ["echo at noon", "grep -n at notes.txt", "tmux ls", "screen -ls", "python3 batch.py", "make batch"] {
            assert!(super::super::exec::preflight("Bash", &json!({"command": command})).is_ok(), "an ordinary command was refused: {command}");
        }
    }

    #[test]
    fn spawn_and_orchestrate_start_nothing_without_a_canary() {
        let rules = json!({"expected_sec": 60});
        for (tool, starts, other) in [
            ("Spawn", json!({"goal": "check the build", "wait": false}), json!({"goal": "check the build"})),
            ("Orchestrate", json!({"action": "run", "image": "local/tool"}), json!({"action": "stop", "container_id": "abc"})),
        ] {
            let refused = super::super::exec::preflight(tool, &starts).expect_err("work that keeps running started without a canary");
            assert!(refused.contains("\"expected_sec\"") && refused.contains("Nothing was started"), "{tool}: {refused}");
            let mut given = starts.clone();
            given["canary"] = rules.clone();
            assert!(super::super::exec::preflight(tool, &given).is_ok(), "{tool}: complete rules were refused");
            let mut stray = other.clone();
            stray["canary"] = rules.clone();
            assert!(super::super::exec::preflight(tool, &stray).is_err_and(|why| why.contains("only")), "{tool}: a canary on a call that starts nothing was ignored");
        }
    }

    #[test]
    fn a_running_jobs_only_canary_stays_until_the_job_ends() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let started = rig.through_exec("Bash", &with_rules("touch began; sleep 30", json!({"expected_sec": 60})));
        let id = started.result["background_session_id"].as_str().expect("no job").to_string();
        rig.until_it_began();
        for (action, extra) in [("kill", json!({})), ("clear", json!({})), ("update", json!({"alert_conditions": []}))] {
            let mut call = json!({"action": action, "name": id});
            for (key, value) in extra.as_object().unwrap() { call[key] = value.clone(); }
            let refused = rig.through_exec("Canary", &call);
            assert!(refused.error.as_deref().is_some_and(|why| why.contains("Process `kill`") && why.contains("Process with action `canary`")), "{action}: {:?}", refused.error);
        }
        assert!(job_canary(&rig, &id).active(), "the job's canary was removed while the job ran");
        let _ = rig.through_exec("Process", &json!({"action": "kill", "session_id": id}));
        assert!(until_it_holds(|| rig.through_exec("Process", &json!({"action": "poll", "session_id": id})).result["status"] != json!("running")));
        let killed = rig.through_exec("Canary", &json!({"action": "kill", "name": id}));
        assert!(killed.success, "a finished job's canary could not be killed: {:?}", killed.error);
    }

    #[test]
    fn the_operator_can_still_kill_a_running_jobs_canary() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let started = rig.through_exec("Bash", &with_rules("touch began; sleep 30", json!({"expected_sec": 60})));
        let id = started.result["background_session_id"].as_str().expect("no job").to_string();
        rig.until_it_began();
        let by_the_operator = crate::tools::canary::actions::run(rig.session.layout(), rig.session.policy(), rig.session.id(), None, crate::tools::canary::actions::By::Operator, json!({"action": "kill", "name": id}).as_object().unwrap());
        let _ = rig.through_exec("Process", &json!({"action": "kill", "session_id": id}));
        assert!(by_the_operator.is_ok_and(|ran| ran.result["killed"] == json!(true)));
    }

    #[test]
    fn rules_longer_than_seven_days_are_refused() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let refused = rig.through_exec("Bash", &with_rules("touch began; sleep 30", json!({"expected_sec": 1, "remind_after_sec": 1_000_000_000_000_000u64})));
        assert!(refused.error.as_deref().is_some_and(|why| why.contains("7 days")), "{:?}", refused.error);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!rig.project.join("began").exists());
        let created = rig.through_exec("Canary", &json!({"action": "create", "name": "far", "target_type": "process", "target": std::process::id().to_string(), "interval_sec": 60, "alert_conditions": ["runtime_over=1000000000"], "completion_criteria": ["process_exit"]}));
        assert!(created.error.as_deref().is_some_and(|why| why.contains("7 days")), "{:?}", created.error);
    }

    #[test]
    fn new_rules_for_a_watched_job_replace_its_canary_in_the_same_call() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let started = rig.through_exec("Bash", &with_rules("touch began; sleep 30", json!({"expected_sec": 60, "remind_after_sec": 90})));
        let id = started.result["background_session_id"].as_str().expect("no job").to_string();
        rig.until_it_began();
        let first = job_canary(&rig, &id);
        let replaced = rig.through_exec("Process", &json!({"action": "canary", "session_id": id, "canary": {"expected_sec": 60, "remind_after_sec": 200}}));
        let now = job_canary(&rig, &id);
        let _ = rig.through_exec("Process", &json!({"action": "kill", "session_id": id}));
        assert!(replaced.success, "{:?}", replaced.error);
        assert_ne!(now.id, first.id);
        assert_eq!(now.alerts[0].0.number, Some(200.0));
        let old = crate::tools::canary::state::load(rig.session.layout(), &first.id).unwrap();
        assert_eq!((old.status.as_str(), old.killed_by.as_deref()), (crate::tools::canary::state::KILLED, Some("replaced")));
    }

    #[test]
    fn another_sessions_job_cannot_be_given_rules() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let mine = Rig::new();
        let theirs = Rig::new();
        let started = mine.through_exec("Bash", &with_rules("touch began; sleep 30", json!({"expected_sec": 60})));
        let id = started.result["background_session_id"].as_str().expect("no job").to_string();
        mine.until_it_began();
        let refused = theirs.through_exec("Process", &json!({"action": "canary", "session_id": id, "canary": {"expected_sec": 5}}));
        let _ = mine.through_exec("Process", &json!({"action": "kill", "session_id": id}));
        assert!(refused.error.as_deref().is_some_and(|why| why.contains("no running background job of this session")), "{:?}", refused.error);
    }

    #[test]
    fn bash_is_moved_to_the_background_at_five_minutes() {
        assert_eq!(notice_after("Bash", &json!({"command": "true"})), Duration::from_secs(300));
    }

    #[test]
    fn explicit_background_bash_counts_the_sessions_background_places() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let held: Vec<_> = (0..BACKGROUND_PLACES).map(|_| take_background_place(rig.session.id()).unwrap()).collect();
        let _owner = crate::sandbox::kill::own_processes_scoped(rig.session.id());
        let answer = super::super::process::spawn("printf escaped > explicit-escaped", &rig.project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default());
        if let Ok(id) = &answer { let _ = super::super::process::run(json!({"action":"wait", "session_id":id, "timeout":5}).as_object().unwrap(), &rig.project); }
        assert!(matches!(&answer, Err(why) if why.contains("at most 16 calls")), "explicit background work escaped the shared limit: {answer:?}");
        assert!(!rig.project.join("explicit-escaped").exists());
        drop(held);
        let id = super::super::process::spawn("printf control", &rig.project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        assert_eq!(pending_places().lock().unwrap().get(rig.session.id()).copied(), Some(1));
        let result = super::super::process::run(json!({"action":"wait", "session_id":id, "timeout":5}).as_object().unwrap(), &rig.project).unwrap();
        assert!(!pending_places().lock().unwrap().contains_key(rig.session.id()));
        assert!(result["output"].as_str().unwrap().contains("control"));
    }

    #[test]
    fn a_full_background_table_refuses_new_work_and_names_cancellation() {
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let _held: Vec<_> = (0..BACKGROUND_PLACES).map(|_| take_background_place(rig.session.id()).unwrap()).collect();
        {
            let mut table = jobs().lock().unwrap_or_else(|e| e.into_inner());
            for number in 0..16 {
                let (_, receiver) = mpsc::channel();
                table.insert(format!("pending_bound_{number}"), Job { owner: Some(rig.session.id().into()), tool: "Bash".into(), home: rig.session.layout().root().to_path_buf(), cancel: Arc::new(AtomicBool::new(false)), receiver: Arc::new(Mutex::new(receiver)), answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None });
            }
        }
        let answer = rig.call("printf should-not-run > refused-work");
        assert!(!answer.success);
        let error = answer.error.as_deref().unwrap();
        assert!(error.contains("at most 16 calls") && error.contains(rig.session.id()) && error.contains("Process") && error.contains("kill"), "{error}");
        assert!(!rig.project.join("refused-work").exists());
    }
    #[test]
    fn refusal_dispatch_stage_survives_pending_storage_with_legacy_default() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("pending refusal provenance fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let began = Instant::now();
        let directory = rig.session.layout().session(rig.session.id()).join("pending_tools");
        std::fs::create_dir_all(&directory).unwrap();
        let own = Outcome::before_dispatch("The operator must provide the required arguments before retrying.", began);
        let external = Outcome::fail("provider failure", began);
        for (answer, expected) in [(own, true), (external, false)] {
            for legacy in [false, true] {
                let mut value = kept_value(&answer);
                if legacy { value.as_object_mut().unwrap().remove("not_dispatched"); }
                let expected = expected && !legacy;
                assert_eq!(kept_answer(value.clone()).unwrap().not_dispatched, expected);
                std::fs::write(directory.join("pending_refusal_stage.json"), value.to_string()).unwrap();
                let restored = rig.through_exec("Process", &json!({"action":"poll","session_id":"pending_refusal_stage"}));
                assert!(!restored.success);
                assert_eq!(restored.result["status"], "failed");
                assert_eq!(restored.not_dispatched, expected);
            }
        }
        eprintln!("measured four persisted Pending/Process refusal-stage controls including legacy defaults in {:?}", began.elapsed());
    }

    #[test]
    fn a_call_cut_by_the_operators_ceiling_is_ended_by_its_own_run_and_not_as_a_turn_that_ran_out() {
        let started = Instant::now();
        let cap = Duration::from_secs(1);
        let own_run_ends = started + Duration::from_millis(300) + cap;
        let ceiling_only = the_workers_deadline(None, started, cap).expect("the control failed: a written ceiling gave the worker no deadline");
        let turn_first = the_workers_deadline(Some(started + Duration::from_millis(500)), started, cap);
        let no_ceiling = the_workers_deadline(Some(started + Duration::from_secs(9)), started, Duration::ZERO);
        assert_eq!(turn_first, Some(started + Duration::from_millis(500)), "the control failed: a turn deadline before the ceiling no longer ends the worker");
        assert_eq!(no_ceiling, Some(started + Duration::from_secs(9)), "the control failed: with no ceiling the turn deadline is not the worker's");
        assert!(ceiling_only > own_run_ends, "the worker's deadline for the operator's ceiling falls before the call's own run reaches that ceiling, so the run is cut as a turn that ran out and reported as a plain timeout instead of the operator's ceiling");
    }

    #[test]
    fn successful_pending_answers_cannot_claim_not_dispatched() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("successful pending answers cannot claim not dispatched", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let rig = Rig::new();
        let directory = rig.session.layout().session(rig.session.id()).join("pending_tools");
        std::fs::create_dir_all(&directory).unwrap();
        for flagged in [false, true] {
            let mut answer = Outcome::pending_success(Map::new(), Instant::now());
            answer.success = true;
            answer.not_dispatched = flagged;
            let value = kept_value(&answer);
            assert!(!kept_answer(value.clone()).unwrap().not_dispatched, "successful codec answer claimed no dispatch");
            std::fs::write(directory.join("pending_success_stage.json"), value.to_string()).unwrap();
            let restored = rig.through_exec("Process", &json!({"action":"poll","session_id":"pending_success_stage"}));
            assert!(restored.success);
            assert_eq!(restored.result["status"], "completed");
            assert!(!restored.not_dispatched);
        }
    }

    #[test]
    fn finished_background_failures_keep_their_failed_status() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("finished background failures keep their failed status", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let _measure = MEASURE.lock().unwrap_or_else(|e| e.into_inner());
        let started = Instant::now();
        let rig = Rig::new();
        let _owner = crate::sandbox::kill::own_processes_scoped(rig.session.id());
        for (index, success) in [false, true].into_iter().enumerate() {
            let id = format!("pending_status_{index}");
            let (sender, receiver) = mpsc::channel();
            let answer = if success { Outcome { success: true, ..Outcome::pending_success(Map::new(), started) } } else { Outcome::fail("The tool timed out.", started) };
            jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Job {
                owner: Some(rig.session.id().into()), tool: "Bash".into(), home: rig.session.layout().root().into(),
                cancel: Arc::new(AtomicBool::new(false)), receiver: Arc::new(Mutex::new(receiver)),
                answer: Arc::new(Mutex::new(Some(answer.clone()))), started: Instant::now(), _place: None,
            });
            let expected = if success { "completed" } else { "failed" };
            let listed = list().into_iter().find(|entry| entry["session_id"] == id).unwrap();
            assert_eq!(listed["status"], expected);
            let polled = rig.through_exec("Process", &json!({"action":"poll","session_id":id}));
            assert_eq!(polled.success, success);
            assert_eq!(polled.result["status"], expected);
            let directory = rig.session.layout().session(rig.session.id()).join("pending_tools");
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join(format!("{id}.json")), kept_value(&answer).to_string()).unwrap();
            let kept = rig.through_exec("Process", &json!({"action":"poll","session_id":id}));
            assert_eq!(kept.success, success);
            assert_eq!(kept.result["status"], expected);
            drop(sender);
        }
        let id = "pending_stopped_status";
        let (sender, receiver) = mpsc::channel();
        drop(sender);
        jobs().lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), Job {
            owner: Some(rig.session.id().into()), tool: "Bash".into(), home: rig.session.layout().root().into(),
            cancel: Arc::new(AtomicBool::new(false)), receiver: Arc::new(Mutex::new(receiver)),
            answer: Arc::new(Mutex::new(None)), started: Instant::now(), _place: None,
        });
        let stopped = rig.through_exec("Process", &json!({"action":"poll","session_id":id}));
        assert!(!stopped.success);
        assert_eq!(stopped.result["status"], "failed");
        assert!(stopped.error.as_deref().unwrap().contains("stopped"));
        eprintln!("Background final states measured in {:?}", started.elapsed());
    }

}
