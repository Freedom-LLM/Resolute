#[path = "extract/mod.rs"]
pub(crate) mod extract;

use super::schema;
use crate::events::log::sha256_hex;

use serde_json::{Map, Value, json};

#[derive(Clone, Debug)]
pub struct CanaryControl {
    canary: String,
    rule: String,
}

impl CanaryControl {
    pub(crate) fn from_call(call: &crate::mcp::ExternalCall) -> Option<Self> {
        if call.client != "canary rule" || !call.call_id.starts_with("canary_") { return None; }
        let metadata: Value = serde_json::from_str(&call.client_name).ok()?;
        Some(Self { canary: metadata.get("canary_id")?.as_str()?.to_string(), rule: metadata.get("rule")?.as_str()?.to_string() })
    }

    pub(crate) fn requested_by(&self) -> String {
        format!("canary rule {} of canary {}", self.rule, self.canary)
    }

    pub(crate) fn says(&self, pausing: bool) -> String {
        format!("{} by canary rule {}", if pausing { "paused" } else { "stopped" }, self.rule)
    }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub success: bool,
    pub refused: bool,
    pub not_dispatched: bool,
    pub result: Map<String, Value>,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub limit_breach: Option<crate::sandbox::cgroup::Breach>,
    pub operator_notes: Vec<String>,
    pub ended_by_sigsys: bool,
    pub events: Vec<(String, Map<String, Value>)>,
}

impl Outcome {
    fn ok(result: Map<String, Value>, started: std::time::Instant) -> Outcome {
        Outcome {
            success: true,
            refused: false,
            not_dispatched: false,
            result,
            error: None,
            duration_ms: started.elapsed().as_millis() as u64,
            limit_breach: None,
            operator_notes: Vec::new(),
            ended_by_sigsys: false,
            events: Vec::new(),
        }
    }

    pub(crate) fn pending_success(result: Map<String, Value>, started: std::time::Instant) -> Outcome {
        Outcome { success: false, ..Outcome::ok(result, started) }
    }

    pub(crate) fn fail(error: impl Into<String>, started: std::time::Instant) -> Outcome {
        Outcome {
            success: false,
            refused: false,
            not_dispatched: false,
            result: Map::new(),
            error: Some(error.into()),
            duration_ms: started.elapsed().as_millis() as u64,
            limit_breach: None,
            operator_notes: Vec::new(),
            ended_by_sigsys: false,
            events: Vec::new(),
        }
    }

    pub(crate) fn before_dispatch(error: impl Into<String>, started: std::time::Instant) -> Outcome {
        Outcome { not_dispatched: true, ..Self::fail(error, started) }
    }

    fn refuse_before_dispatch(error: impl Into<String>, started: std::time::Instant) -> Outcome {
        Outcome { refused: true, ..Self::before_dispatch(error, started) }
    }

    fn refuse(error: impl Into<String>, started: std::time::Instant) -> Outcome {
        Outcome { refused: true, ..Self::fail(error, started) }
    }

    fn with_result(self, result: Map<String, Value>) -> Outcome {
        Outcome { result, ..self }
    }

    fn timed_out(result: Map<String, Value>, started: std::time::Instant) -> Outcome {
        Outcome {
            success: false,
            error: Some(crate::sandbox::kill::TOOL_TIMEOUT_ERROR.to_string()),
            ..Outcome::ok(result, started)
        }
    }

    fn limit(breach: crate::sandbox::cgroup::Breach, started: std::time::Instant) -> Outcome {
        Outcome {
            error: Some(breach.tool_error()),
            limit_breach: Some(breach),
            ..Outcome::fail("", started)
        }
    }
}

pub const ACTION_SHAPED: &[&str] = &[
    "memory",
    "Process",
    "Notebook",
    "Todo",
    "Snapshot",
    "Orchestrate",
    "Canary",
    "Project",
    "Schedule",
];

pub const HAS_PREFLIGHT_RULES: &[&str] = &[
    "memory",
    "Todo",
    "Process",
    "Snapshot",
    "Notebook",
    "Orchestrate",
    "Canary",
    "Project",
    "Schedule",
];

pub fn has_preflight_rules(tool: &str) -> bool {
    HAS_PREFLIGHT_RULES.contains(&tool)
}

pub const IMPLEMENTED: &[&str] = &[
    "Offer",
    "Read",
    "Write",
    "Edit",
    "Glob",
    "Grep",
    "Bash",
    "memory",
    "WebSearch",
    "WebFetch",
    "Tree",
    "Diff",
    "Git",
    "Todo",
    "AskUser",
    "Retrieve",
    "Patch",
    "Process",
    "Snapshot",
    "Scan",
    "Convert",
    "Notebook",
    "SendMessage",
    "Orchestrate",
    "Report",
    "Project",
    "Canary",
    "Spawn",
    "Schedule",
    "FindTools",
];

pub fn is_implemented(tool: &str) -> bool {
    IMPLEMENTED.contains(&tool)
}

pub fn preflight(tool: &str, args: &Value) -> Result<(), String> {
    if let Some(why) = args.get(crate::gateway::UNREADABLE_ARGUMENTS).and_then(Value::as_str) {
        return Err(super::schema::unreadable_arguments(why));
    }
    if let Some(why)=crate::install::tools::install_call_refusal(tool,args) { return Err(why); }
    if tool == "Bash" {
        a_background_call_brings_its_canary(args)?;
    }
    if tool == "Spawn" {
        a_job_brings_its_canary(args, "Spawn", args.get("wait").and_then(Value::as_bool) == Some(false), "`wait: false`")?;
    }
    if tool == "Orchestrate" {
        a_job_brings_its_canary(args, "Orchestrate", args.get("action").and_then(Value::as_str) == Some("run"), "action `run`")?;
    }
    if !has_preflight_rules(tool) {
        return Ok(());
    }
    if tool == "Process" {
        return super::process::preflight(args);
    }
    if tool == "Snapshot" {
        return super::snapshot::preflight(args);
    }
    if tool == "Notebook" {
        return super::notebook::preflight(args);
    }
    if tool == "Orchestrate" {
        return super::orchestrate::preflight(args);
    }
    if tool == "Canary" {
        return super::canary::actions::preflight(args);
    }
    if tool == "Project" {
        return super::project::preflight(args);
    }
    if tool == "Schedule" {
        return super::schedule::check_a_schedule_call(args);
    }
    if tool == "Todo" {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return Err("Todo: `action` is required".to_string());
        };
        if action == "read" {
            return Ok(());
        }
        let tasks = args.get("tasks").and_then(Value::as_array);
        let Some(tasks) = tasks.filter(|t| !t.is_empty()) else {
            return Err(format!(
                "Todo: action `{action}` requires a non-empty `tasks` array."
            ));
        };
        if matches!(action, "update" | "complete" | "cancel")
            && tasks.iter().any(|t| {
                t.get("id")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            })
        {
            return Err(format!(
                "Todo: action `{action}` needs an `id` on every entry in `tasks`. Call `read` first if you do not have them."
            ));
        }
        return Ok(());
    }

    if tool != "memory" {
        return Err(format!(
            "`{tool}` is declared conditional but its preflight rules are not written"
        ));
    }
    let Some(raw) = args.get("action").and_then(Value::as_str) else {
        return Err("memory: `action` is required".to_string());
    };
    let Some(action) = crate::memory::Action::parse(raw) else {
        return Err(format!("memory: `{raw}` is not an action"));
    };
    let missing: Vec<&str> = action
        .required_args()
        .iter()
        .copied()
        .filter(|a| {
            args.get(*a)
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "memory: action `{}` requires {}. You sent none of them; send all of them in one call.",
        action.as_str(),
        missing.join(", ")
    ))
}

#[cfg(test)]
pub fn run(tool: &str, args: &Value, cwd: &std::path::Path) -> Outcome {
    run_with(tool, args, cwd, None)
}

pub struct SessionContext<'a> {
    pub operator_answered: bool,
    pub unconfined_rebel_lift: bool,
    pub evidence: bool,
    pub canary_control: Option<CanaryControl>,
    pub layout: &'a crate::storage::Layout,
    pub project_path: &'a str,
    pub session_id: &'a str,
    pub call_id: &'a str,
    pub policy: crate::storage::perms::Policy,
    pub agent: Option<&'a str>,
    pub seq: u64,
    pub project: Option<&'a crate::reporting::project::Project>,
    pub reporting_enabled: bool,
    pub queue_limits: crate::agents::bus::QueueLimits,
    pub egress: &'a crate::security::egress::Allowlist,
    pub sandbox: bool,
    pub granted_paths: Vec<crate::sandbox::spawn::Mount>,
    pub message_approval: Option<crate::agents::comms::MessageApproval>,
}

pub fn egress_for(
    session: Option<&crate::security::egress::Allowlist>,
    cwd: &std::path::Path,
) -> crate::security::egress::Allowlist {
    match session {
        Some(started_with) => started_with.clone(),
        None => crate::security::bridge::allowlist_for(cwd),
    }
}

pub fn sandboxed_for(session: Option<bool>, cwd: &std::path::Path) -> bool {
    match session {
        Some(started_with) => started_with,
        None => crate::sandbox::run::enabled_at(cwd),
    }
}

#[cfg(test)]
pub(crate) fn run_with(
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
) -> Outcome {
    run_waived(tool, args, cwd, session, crate::sandbox::run::Waiver::None)
}

struct ToolSlots {
    limit: std::sync::atomic::AtomicUsize,
    running: std::sync::Mutex<usize>,
    freed: std::sync::Condvar,
}

#[cfg(test)]
thread_local! {
    static TEST_POOL: std::cell::Cell<Option<&'static ToolSlots>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_full_tool_pool<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static ToolSlots>);
    impl Drop for Restore {
        fn drop(&mut self) { TEST_POOL.with(|pool| pool.set(self.0)); }
    }
    static FULL: std::sync::OnceLock<ToolSlots> = std::sync::OnceLock::new();
    let full = FULL.get_or_init(|| ToolSlots {
        limit: std::sync::atomic::AtomicUsize::new(1),
        running: std::sync::Mutex::new(1),
        freed: std::sync::Condvar::new(),
    });
    let _restore = Restore(TEST_POOL.with(|pool| pool.replace(Some(full))));
    run()
}

fn tool_slots() -> &'static ToolSlots {
    #[cfg(test)]
    if let Some(pool) = TEST_POOL.with(|pool| pool.get()) { return pool; }
    static SLOTS: std::sync::OnceLock<ToolSlots> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| ToolSlots {
        limit: std::sync::atomic::AtomicUsize::new(usize::MAX),
        running: std::sync::Mutex::new(0),
        freed: std::sync::Condvar::new(),
    })
}

pub fn limit_concurrent_tool_executions(limit: usize) {
    tool_slots()
        .limit
        .store(limit.max(1), std::sync::atomic::Ordering::SeqCst);
    tool_slots().freed.notify_all();
}

pub struct ToolSlot {
    pub waited_behind: Option<(usize, usize)>,
}

impl Drop for ToolSlot {
    fn drop(&mut self) {
        let slots = tool_slots();
        let mut running = slots.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *running = running.saturating_sub(1);
        slots.freed.notify_one();
    }
}

#[cfg(test)]
fn take_a_tool_slot() -> ToolSlot {
    let slots = tool_slots();
    let mut running = slots.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let limit = slots.limit.load(std::sync::atomic::Ordering::SeqCst);
    let waited_behind = (*running >= limit).then_some((limit, *running));
    while *running >= slots.limit.load(std::sync::atomic::Ordering::SeqCst) {
        running = slots.freed.wait(running).unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    *running += 1;
    ToolSlot { waited_behind }
}

pub enum SlotTicket {
    Held(ToolSlot),
    Queued { limit: usize, running: usize },
}

pub fn tickets_for(calls: usize) -> Vec<SlotTicket> {
    let slots = tool_slots();
    let mut running = slots.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let limit = slots.limit.load(std::sync::atomic::Ordering::SeqCst);
    (0..calls)
        .map(|_| match *running < limit {
            true => {
                *running += 1;
                SlotTicket::Held(ToolSlot { waited_behind: None })
            }
            false => SlotTicket::Queued { limit, running: *running },
        })
        .collect()
}

pub fn queued_payload(limit: usize, running: usize, call_id: Option<&str>) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("limit_type".into(), json!("max_tool_executions"));
    payload.insert("limit_value".into(), json!(format!("{limit} tool executions at once")));
    payload.insert("current_value".into(), json!(format!("{running} running")));
    payload.insert("action_taken".into(), json!("tool_queued"));
    if let Some(call_id) = call_id {
        payload.insert("call_id".into(), json!(call_id));
    }
    payload
}

pub(crate) const AUTHORITY_CHANGED: &str = "The call's permission changed before launch. The operator must approve it again under the current permissions.";

#[derive(Clone)]
pub(crate) struct WorkerAuthority {
    revision: std::sync::Arc<std::sync::atomic::AtomicU64>,
    approved: u64,
}

thread_local! {
    static WORKER_AUTHORITY: std::cell::RefCell<Option<WorkerAuthority>> = const { std::cell::RefCell::new(None) };
}

pub(crate) struct AuthorityScope(Option<WorkerAuthority>);

impl Drop for AuthorityScope {
    fn drop(&mut self) {
        WORKER_AUTHORITY.with(|held| *held.borrow_mut() = self.0.take());
    }
}

impl WorkerAuthority {
    pub(crate) fn approved(revision: &std::sync::Arc<std::sync::atomic::AtomicU64>) -> Self {
        Self { revision: revision.clone(), approved: revision.load(std::sync::atomic::Ordering::SeqCst) }
    }

    pub(crate) fn still_valid(&self)->bool {self.revision.load(std::sync::atomic::Ordering::SeqCst)==self.approved}

    pub(crate) fn current() -> Option<Self> {
        WORKER_AUTHORITY.with(|held| held.borrow().clone())
    }

    pub(crate) fn enter(authority: Option<Self>) -> AuthorityScope {
        AuthorityScope(WORKER_AUTHORITY.with(|held| std::mem::replace(&mut *held.borrow_mut(), authority)))
    }
}

fn dispatch_allowed() -> Result<(), &'static str> {
    if crate::sandbox::kill::this_thread_is_told_to_stop() {
        return Err("The session stopped before this call started. The operator can start a new session to try again.");
    }
    if crate::sandbox::kill::turn_deadline_of_this_thread().is_some_and(|at| std::time::Instant::now() >= at) {
        return Err("The turn's --timeout or timeout_sec ran out before this call started. The operator can increase the timeout and try again.");
    }
    if WorkerAuthority::current().is_some_and(|held| held.revision.load(std::sync::atomic::Ordering::SeqCst) != held.approved) {
        return Err(AUTHORITY_CHANGED);
    }
    Ok(())
}

fn reserved_control(tool: &str, args: &Value, control: Option<&CanaryControl>) -> bool {
    control.is_some() && tool == "Orchestrate" && matches!(args.get("action").and_then(Value::as_str), Some("stop" | "pause"))
}

struct ControlSlot;

fn control_pool() -> &'static (std::sync::Mutex<bool>, std::sync::Condvar) {
    static POOL: std::sync::OnceLock<(std::sync::Mutex<bool>, std::sync::Condvar)> = std::sync::OnceLock::new();
    POOL.get_or_init(Default::default)
}

impl Drop for ControlSlot {
    fn drop(&mut self) {
        let (busy, freed) = control_pool();
        *busy.lock().unwrap_or_else(|error| error.into_inner()) = false;
        freed.notify_one();
    }
}

pub const NO_CONTROL_SLOT_IN_TIME: &str = "this Process control waited 10 minutes for the control slot while another control held it, so it never ran. \
     Call it again; if it waits again, the operator checks the daemon log for a control that does not finish.";

fn control_slot() -> Result<ControlSlot, &'static str> {
    control_slot_within(TOOL_SLOT_WAIT_AT_MOST)
}

fn control_slot_within(most: std::time::Duration) -> Result<ControlSlot, &'static str> {
    let began = std::time::Instant::now();
    let (busy, freed) = control_pool();
    let mut held = busy.lock().unwrap_or_else(|error| error.into_inner());
    loop {
        dispatch_allowed()?;
        if *held && began.elapsed() >= most {
            return Err(NO_CONTROL_SLOT_IN_TIME);
        }
        if !*held { *held = true; return Ok(ControlSlot); }
        held = freed.wait_timeout(held, std::time::Duration::from_millis(25)).unwrap_or_else(|error| error.into_inner()).0;
    }
}

pub fn run_on_ticket(
    ticket: SlotTicket,
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
    waiver: crate::sandbox::run::Waiver,
) -> Outcome {
    run_on_ticket_checked(ticket, tool, args, cwd, session, waiver, None)
}

pub(crate) fn run_on_ticket_checked(
    ticket: SlotTicket,
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
    waiver: crate::sandbox::run::Waiver,
    expected_submit: Option<&super::process::ExpectedSubmit>,
) -> Outcome {
    if reserved_control(tool, args, session.and_then(|context| context.canary_control.as_ref())) {
        drop(ticket);
        let _reserved = match control_slot() {
            Ok(slot) => slot,
            Err(why) => return Outcome::before_dispatch(why, std::time::Instant::now()),
        };
        return run_in_a_tool_slot_checked(tool, args, cwd, session, waiver, expected_submit);
    }
    if tool == "Process" {
        drop(ticket);
        return run_in_a_tool_slot_checked(tool, args, cwd, session, waiver, expected_submit);
    }
    if tool == "Orchestrate" && session.is_some_and(|context| context.canary_control.is_some()) {
        return run_direct(ticket, tool, args, cwd, session, waiver);
    }
    if tool != "Process" && let Some(context) = session {
        return super::pending::run(ticket, tool, args, cwd, context, waiver);
    }
    run_direct(ticket, tool, args, cwd, session, waiver)
}

pub(crate) fn run_direct(
    ticket: SlotTicket,
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
    waiver: crate::sandbox::run::Waiver,
) -> Outcome {
    let _slot = match slot_for_ticket(ticket) {
        Ok(slot) => slot,
        Err(why) => return Outcome::before_dispatch(why, std::time::Instant::now()),
    };
    run_in_a_tool_slot(tool, args, cwd, session, waiver)
}

pub(crate) fn slot_for_ticket(ticket: SlotTicket) -> Result<ToolSlot, &'static str> {
    let slot = match ticket {
        SlotTicket::Held(slot) => slot,
        SlotTicket::Queued { .. } => a_slot_unless_told_to_stop(tool_slots())?,
    };
    dispatch_allowed()?;
    Ok(slot)
}

pub const TOOL_SLOT_WAIT_AT_MOST: std::time::Duration = std::time::Duration::from_secs(10 * 60);

pub const NO_TOOL_SLOT_IN_TIME: &str = "this call waited 10 minutes for a tool slot while other calls held every one, so it never ran. \
     Call it again once those calls have finished; the operator can raise `daemon.max_concurrent_tool_executions`, how many tools run at once.";

fn a_slot_unless_told_to_stop(slots: &ToolSlots) -> Result<ToolSlot, &'static str> {
    a_slot_within(slots, TOOL_SLOT_WAIT_AT_MOST)
}

fn a_slot_within(slots: &ToolSlots, most: std::time::Duration) -> Result<ToolSlot, &'static str> {
    let began = std::time::Instant::now();
    let turn_deadline = crate::sandbox::kill::turn_deadline_of_this_thread();
    let mut running = slots.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while *running >= slots.limit.load(std::sync::atomic::Ordering::SeqCst) {
        dispatch_allowed()?;
        if began.elapsed() >= most {
            return Err(NO_TOOL_SLOT_IN_TIME);
        }
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            return Err("the session was stopped while this call waited for a tool slot, so it never ran");
        }
        if turn_deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Err(
                "the turn's --timeout or timeout_sec ran out while this call waited for a tool \
                 slot, so it never ran",
            );
        }
        running = slots
            .freed
            .wait_timeout(running, std::time::Duration::from_millis(100))
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0;
    }
    dispatch_allowed()?;
    *running += 1;
    Ok(ToolSlot { waited_behind: None })
}

#[cfg(test)]
pub(crate) fn run_waived(
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
    waiver: crate::sandbox::run::Waiver,
) -> Outcome {
    let slot = take_a_tool_slot();
    let mut outcome = run_in_a_tool_slot(tool, args, cwd, session, waiver);
    if let Some((limit, running)) = slot.waited_behind {
        outcome.events.push(("resource_limit_hit".to_string(), queued_payload(limit, running, None)));
    }
    outcome
}

pub(crate) fn run_in_a_tool_slot(
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
    waiver: crate::sandbox::run::Waiver,
) -> Outcome {
    run_in_a_tool_slot_checked(tool, args, cwd, session, waiver, None)
}

fn run_in_a_tool_slot_checked(
    tool: &str,
    args: &Value,
    cwd: &std::path::Path,
    session: Option<&SessionContext<'_>>,
    waiver: crate::sandbox::run::Waiver,
    expected_submit: Option<&super::process::ExpectedSubmit>,
) -> Outcome {
    let started = std::time::Instant::now();
    if let Err(why) = dispatch_allowed() { return Outcome::before_dispatch(why, started); }

    let args = match schema::validate(tool, args) {
        Ok(args) => args,
        Err(err) => return Outcome::before_dispatch(format!("{err}"), started),
    };

    if tool == "Process" && str_arg(&args, "action") == Some("canary") {
        return give_a_job_its_canary(&args, session, started);
    }

    if tool == "Process" && let Some(answer) = super::pending::control(&args, session) {
        return answer;
    }

    if let Some(why)=crate::install::tools::install_call_refusal(tool,&Value::Object(args.clone())) { return Outcome::before_dispatch(why,started); }

    if tool == "Process" && str_arg(&args, "action") == Some("submit") && session.is_some() && expected_submit.is_none() {
        return Outcome::refuse_before_dispatch("Process input was not sent because this session call has no reviewed job expectation. Resolute must prepare the exact current job and input again; the operator must answer any new required question.", started);
    }

    if tool == "Git" && let Some(reason) = super::paths::git_project_write_refusal(&args, cwd) {
        return Outcome::refuse_before_dispatch(reason, started);
    }

    let egress = egress_for(session.map(|context| context.egress), cwd);
    let egress = match session {
        Some(context) => egress.with_connection_audit(&crate::daemon::log::file_this_process_writes(context.layout), context.session_id, context.call_id),
        None => egress,
    };
    let mut granted = session
        .map(|context| context.granted_paths.clone())
        .unwrap_or_default();
    if tool == "Git" {
        granted.extend(super::paths::the_enclosing_repository(cwd));
    }
    let _declared = crate::sandbox::run::declare_for_this_call(granted);
    let posture = crate::sandbox::run::Posture {
        waiver,
        sandboxed: sandboxed_for(session.map(|context| context.sandbox), cwd),
    };

    if !is_implemented(tool) {
        return Outcome::before_dispatch(
            format!("`{tool}` is a declared tool with no implementation in this build."),
            started,
        );
    }

    let installer = tool == "Bash" && str_arg(&args, "command").is_some_and(crate::install::tools::installation);
    if installer && bool_arg(&args,"background") { return Outcome::before_dispatch("Managed dependency installs must run in the foreground so their executables and startup hooks can be reviewed. Run the same install without background mode.",started); }
    let mut installation = match session.filter(|_|installer).map(|context| crate::install::tools::stage_install(context.layout.root())).transpose() {
        Ok(held)=>held, Err(why)=>return Outcome::before_dispatch(format!("Managed tools folder: {why}"),started),
    };
    let _managed_tools = match session.filter(|_|!installer).map(|context| crate::install::tools::for_call(context.layout.root(),false)).transpose() {
        Ok(held)=>held, Err(why)=>return Outcome::before_dispatch(format!("Managed tools folder: {why}"),started),
    };
    if let Some(context) = session
        && crate::agents::origin::withholds_the_shared_memory(context.layout, context.session_id)
        && let Some(why) = crate::agents::connector::refused_without_the_shared_shelf(context.layout, context.session_id, tool, &args, cwd, context.sandbox)
    {
        return Outcome::refuse_before_dispatch(why, started);
    }
    let source_refusals = crate::storage::obstacle::ToolRefusals::collect();
    let mut outcome = match tool {
        "Read" => read(&args, cwd, started),
        "Offer" => offer(&args, cwd, started),
        "Write" => write(&args, cwd, started),
        "Edit" => edit(&args, cwd, started),
        "Glob" => glob(&args, cwd, started),
        "Grep" => grep(&args, cwd, started),
        "Bash" => {
            let warning = str_arg(&args, "command").and_then(|command| crate::install::tools::pip_configuration_notice_under(command, cwd, std::path::Path::new("/"), std::env::var_os("XDG_CONFIG_DIRS").as_deref()));
            let mut outcome = bash(&args, cwd, started, posture, &egress, session, session.is_some_and(|context| context.unconfined_rebel_lift));
            crate::install::tools::append_project_pip_configuration_warning(&mut outcome, warning);
            outcome
        },
        "WebSearch" => {
            let _ = super::web::take_search_spend();
            let mut outcome = match super::web::search_under(&args, cwd, Some(&egress)) {
                Ok(result) => Outcome::ok(result, started),
                Err(err) => Outcome::fail(err, started),
            };
            outcome.events = super::web::take_search_spend();
            outcome
        },
        "WebFetch" => match super::web::fetch_under(&args, cwd, Some(&egress)) {
            Ok(result) => Outcome::ok(result, started),
            Err(err) => Outcome::fail(err, started),
        },
        "Tree" => match super::inspect::tree(&args, cwd) {
            Ok(result) => Outcome::ok(result, started),
            Err(err) => Outcome::fail(err, started),
        },
        "Diff" => match super::inspect::diff(&args, cwd, posture, &egress) {
            Ok(result) => Outcome::ok(result, started),
            Err(failed) => Outcome {
                ended_by_sigsys: failed.ended_by_sigsys,
                ..Outcome::fail(failed.message, started)
            },
        },
        "Patch" => match super::patch::run(&args, cwd) {
            Ok(result) => Outcome::ok(result, started),
            Err(err) => Outcome::fail(err, started),
        },
        "Git" => match super::inspect::git_as_called(&args, cwd, posture, &egress, !session.is_some_and(|context| context.operator_answered)) {
            Ok(result) => Outcome::ok(result, started),
            Err(failed) => Outcome {
                ended_by_sigsys: failed.ended_by_sigsys,
                ..Outcome::fail(failed.message, started)
            },
        },
        "Process" if str_arg(&args, "action") == Some("kill") && the_kept_job_named(&args, session).is_some() => stop_a_kept_job(&args, cwd, started, session),
        "Process" if str_arg(&args, "action") == Some("submit") && session.is_some() => {
            let (Some(context), Some(expected)) = (session, expected_submit) else {
                return Outcome::refuse_before_dispatch("Process input was not sent. Resolute must prepare and review this exact session call again before submitting it.", started);
            };
            match super::process::run_checked_submit(&args, context.call_id, expected) {
                Ok(result) => Outcome::ok(result, started),
                Err(super::process::CheckedSubmitFailure::Refused(message)) => Outcome::refuse_before_dispatch(message, started),
                Err(super::process::CheckedSubmitFailure::Failed(message)) => Outcome::fail(message, started),
            }
        },
        "Process" => match super::process::run(&args, cwd) {
            Ok(result) => Outcome::ok(result, started),
            Err(err) => Outcome::fail(err, started),
        },
        "Scan" => match super::scan::run(&args, cwd, posture, &egress) {
            Ok(produced) => Outcome {
                ended_by_sigsys: produced.ended_by_sigsys,
                ..Outcome::ok(produced.result, started)
            },
            Err(failed) => Outcome {
                ended_by_sigsys: failed.ended_by_sigsys,
                ..Outcome::fail(failed.message, started)
            },
        },
        "Convert" => match super::convert::run(&args, cwd, posture, &egress) {
            Ok(result) => Outcome::ok(result, started),
            Err(failed) => Outcome {
                ended_by_sigsys: failed.ended_by_sigsys,
                ..Outcome::fail(failed.message, started)
            },
        },
        "Orchestrate" if str_arg(&args, "action") == Some("run") => a_container_with_its_canary(&args, cwd, started, session),
        "Orchestrate" => match super::orchestrate::run(&args, cwd, session.map(|c| c.session_id)) {
            Ok(produced) if produced.timed_out => Outcome::timed_out(produced.result, started),
            Ok(produced) => Outcome::ok(produced.result, started),
            Err(err) => Outcome::fail(err, started),
        },
        "Notebook" => match super::notebook::run(&args, cwd, posture, &egress, !posture.sandboxed && !session.is_some_and(|context| context.operator_answered)) {
            Ok(result) => Outcome::ok(result, started),
            Err(failed) => Outcome {
                ended_by_sigsys: failed.ended_by_sigsys,
                ..Outcome::fail(failed.message, started)
            },
        },
        "Canary" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "Canary: no session context. A canary records the agent and session that \
                     created it, so this tool is only available inside a session. The manual explains this under \"When a canary cannot be created or changed\".",
                    started,
                );
            };
            let (ran, refused) = super::canary::actions::run_in_a_session_marked(
                session.layout,
                session.policy,
                session.session_id,
                session.agent,
                super::canary::actions::By::in_a_session(session.agent),
                &args,
                &egress,
            );
            match ran {
                Ok(ran) => Outcome {
                    ended_by_sigsys: false,
                    events: ran.events,
                    ..Outcome::ok(ran.result, started)
                },
                Err(err) => {
                    Outcome { refused, ..Outcome::fail(err, started) }
                },
            }
        }
        "Snapshot" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "Snapshot: no session context. A checkpoint is stored in the session \
                     directory, so this tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            if args.get("action").and_then(Value::as_str) == Some("undo") {
                return match super::snapshot::undo_a_write(session.layout, session.session_id, &args, cwd) {
                    Ok((result, events)) => Outcome { events, ..Outcome::ok(result, started) },
                    Err((why, events)) => Outcome { events, ..Outcome::fail(why, started) },
                };
            }
            match super::snapshot::run(
                session.layout,
                session.session_id,
                session.policy,
                &args,
                cwd,
                posture,
                &egress,
            ) {
                Ok(produced) => Outcome {
                    ended_by_sigsys: produced.ended_by_sigsys,
                    ..Outcome::ok(produced.result, started)
                },
                Err(failed) => Outcome {
                    ended_by_sigsys: failed.ended_by_sigsys,
                    result: failed.partial.unwrap_or_default(),
                    ..Outcome::fail(failed.message, started)
                },
            }
        }
        "FindTools" => Outcome::before_dispatch(
            "FindTools: this tool searches the tools a session's MCP servers listed and is only \
             available inside a session.",
            started,
        ),
        "Retrieve" => Outcome::before_dispatch(
            "Retrieve: this tool reads the session event log and is only available \
             inside a session.",
            started,
        ),
        "AskUser" => Outcome::before_dispatch(
            "AskUser: this tool needs an operator at a terminal and is only available \
             inside an interactive session.",
            started,
        ),
        "Report" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "Report: no session context. A metric records the session and sequence \
                     that reported it, so this tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            if session.project.is_some()
                && !crate::reporting::active(true, session.reporting_enabled)
            {
                return Outcome::before_dispatch(
                    "Report: reporting is switched off for this project. Set \
                     `reporting.enabled = true` to record metrics again.",
                    started,
                );
            }
            match super::report::run(
                cwd,
                session.project,
                session.agent,
                session.session_id,
                session.seq,
                &args,
            ) {
                Ok(reported) => {
                    let mut outcome = Outcome::ok(reported.result, started);
                    if let Some(warning) = outcome.result.get("warning").and_then(Value::as_str).map(str::to_string) {
                        outcome.operator_notes.push(warning);
                    }
                    outcome
                }
                Err(err) => Outcome::fail(err, started),
            }
        }
        "Project" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "Project: no session context. A project action is recorded with the session \
                     that took it, so this tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            match super::project::run(session.layout.root(), session.project_path, session.agent, session.session_id, session.call_id, &args) {
                Ok(result) => Outcome::ok(result, started),
                Err(err) => Outcome::fail(err, started),
            }
        }
        "Schedule" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "Schedule: no session context. The calendar is kept in the data directory of the \
                     session that reads it, so this tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            match super::schedule::keep_the_calendar_from_call(session.layout.root(), &args, Some((session.session_id, session.call_id))) {
                Ok(result) => Outcome::ok(result, started),
                Err(err) => Outcome::fail(err, started),
            }
        }
        "SendMessage" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "SendMessage: no session context. A message is an event in the sender's \
                     own log, so this tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            match super::message::run_from_call_approved(
                session.layout,
                session.policy,
                session.agent.unwrap_or(super::message::OPERATOR),
                &args,
                session.queue_limits,
                super::message::SenderRecord { session:Some(session.session_id), call:Some(session.call_id), approval:session.message_approval.clone() },
            ) {
                Ok(result) => Outcome::ok(result, started),
                Err(err) => Outcome::fail(err, started),
            }
        }
        "Todo" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "Todo: no session context. This tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            match super::todo::run(session.layout, session.session_id, &args) {
                Ok(result) => Outcome::ok(result, started),
                Err(err) => Outcome::fail(err, started),
            }
        }
        "memory" => {
            let Some(session) = session else {
                return Outcome::before_dispatch(
                    "memory: no session context. This tool is only available inside a session. The manual explains this under \"When a session or worker cannot start\".",
                    started,
                );
            };
            match crate::memory::tool::run(
                session.layout,
                session.project_path,
                session.session_id,
                session.agent,
                &args,
            ) {
                Ok(result) => Outcome::ok(result, started),
                Err(err) => Outcome::fail(err, started),
            }
        }
        _ => Outcome::fail(format!("`{tool}` has no body"), started),
    };
    if let Some(installation)=installation.as_mut() && outcome.success && outcome.result.get("exit_code").and_then(Value::as_i64)==Some(0) {
        match crate::install::tools::installation_review(installation) {
            Ok(review)=>{ outcome.result.insert("managed_install".into(),review.review_value()); }
            Err(why)=>{outcome.success=false;outcome.error=Some(format!("Managed installation was not published: {why}"));}
        }
    }
    if !outcome.success && source_refusals.was_refused() { outcome.refused = true; }
    if matches!(tool, "Process" | "Orchestrate") && outcome.success
        && (outcome.result.get("killed").and_then(Value::as_bool) == Some(true) || outcome.result.get("stopped").and_then(Value::as_bool) == Some(true))
        && let Some(context) = session
        && let Some(job) = if tool == "Orchestrate" { outcome.result.get("container_id").and_then(Value::as_str).or_else(|| str_arg(&args, "container_id")) } else { str_arg(&args, "session_id") }
    {
        match super::canary::actions::settle_stopped_job(context.layout, context.policy, context.session_id, job) {
            Ok(_) => {}
            Err(why) => outcome.operator_notes.push(why),
        }
    }
    if matches!(tool, "Process" | "Orchestrate") && outcome.success
        && (outcome.result.get("killed").and_then(Value::as_bool) == Some(true)
            || outcome.result.get("stopped").and_then(Value::as_bool) == Some(true)
            || (str_arg(&args, "action") == Some("pause") && outcome.result.get("paused").and_then(Value::as_bool) == Some(true)))
    {
        if let Some(control) = session.and_then(|session| session.canary_control.as_ref()) {
            let reason = control.says(str_arg(&args, "action") == Some("pause"));
            outcome.result.insert("reason".into(), json!(reason));
            outcome.result.insert("canary_id".into(), json!(control.canary));
            outcome.result.insert("canary_rule".into(), json!(control.rule));
            outcome.operator_notes.push(reason);
            if str_arg(&args, "action") == Some("pause") {
                outcome.operator_notes.push("The job waits paused for the owner. A canary-woken session detaches when all its remaining jobs are paused. Attach to the creating session and use Process resume or Orchestrate unpause, or its ordinary stop control. See the manual section \"Host measurements and actions\".".into());
            }
        } else if let Some(reason) = str_arg(&args, "reason") {
            outcome.result.insert("model_reason".into(), json!(reason));
        }
    }
    outcome
}

fn str_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn int_arg(args: &Map<String, Value>, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

fn bool_arg(args: &Map<String, Value>, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn resolve(cwd: &std::path::Path, path: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

pub(crate) fn path_for_open(cwd: &std::path::Path, path: &str) -> std::io::Result<std::path::PathBuf> {
    use std::path::Component;
    let given = std::path::Path::new(path);
    let full = if given.is_absolute() {
        given.to_path_buf()
    } else {
        cwd.canonicalize()
            .map_err(|err| std::io::Error::new(err.kind(), format!("the session's project directory {} cannot be resolved ({err}); the operator restores it, so say so and stop", cwd.display())))?
            .join(given)
    };
    if full.components().any(|part| part == Component::ParentDir) {
        let parent = full.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "the path names no parent"))?.canonicalize()?;
        return Ok(parent.join(full.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "the path names no file"))?));
    }
    Ok(full.components().collect())
}

#[derive(Debug)]
struct DestinationChanged(String);

impl std::fmt::Display for DestinationChanged {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for DestinationChanged {}

fn a_checked_path_moved(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP) || error.get_ref().is_some_and(|inner| inner.is::<DestinationChanged>())
}

fn open_checked(full: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(full)?;
    let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    if opened != full {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, DestinationChanged(format!("{} changed its destination after it was checked. Nothing was read; name the current destination and try again.", full.display()))));
    }
    Ok(file)
}

pub(crate) fn open_checked_file(full: &std::path::Path) -> std::io::Result<std::fs::File> {
    let file = open_checked(full)?;
    if !file.metadata()?.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "The source is not a regular file. Nothing was read.")); }
    Ok(file)
}

pub(crate) fn open_checked_file_refusing(full: &std::path::Path) -> std::io::Result<std::fs::File> {
    open_checked_file(full).map_err(|error| match a_checked_path_moved(&error) {
        true => crate::storage::obstacle::refuse(error),
        false => error,
    })
}

pub(crate) fn checked_bytes_within(full: &std::path::Path, most: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = open_checked_file_refusing(full)?;
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("The input exceeds the byte limit of {most} bytes."))); }
    Ok(bytes)
}

pub(crate) fn checked_text_within(full: &std::path::Path, most: u64) -> std::io::Result<String> {
    String::from_utf8(checked_bytes_within(full, most)?).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("The input is not valid UTF-8: {why}.")))
}

pub(crate) const MAX_TOOL_FILE_BYTES: u64 = 64 * 1024 * 1024;

fn checked_text(full: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let file = open_checked_file_refusing(full)?;
    let mut body = String::new();
    file.take(MAX_TOOL_FILE_BYTES + 1).read_to_string(&mut body)?;
    if body.len() as u64 > MAX_TOOL_FILE_BYTES { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "The source exceeds the 64 MiB byte limit. Nothing was edited.")); }
    Ok(body)
}

fn offer(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant) -> Outcome {
    let made = (|| -> Result<Map<String, Value>, String> {
        let path = str_arg(args, "path").ok_or("Offer: `path` is required")?;
        let full = path_for_open(cwd, path).map_err(|why| why.to_string())?;
        let file = open_checked_file_refusing(&full).map_err(|why| super::said_for_io("Offer", &full, &why))?;
        let name = full.file_name().ok_or("Offer: the path has no file name")?.to_string_lossy();
        let media_type = super::offer::media_type(&full);
        let metadata = file.metadata().map_err(|why| why.to_string())?;
        let mut fields = json!({"offer_id": format!("offer_{}", crate::session::live::new_id()), "name": name, "media_type": media_type, "bytes": metadata.len(), "path": full, "source_identity": super::offer::identity(&file, &metadata)}).as_object().unwrap().clone();
        if let Some(caption) = str_arg(args, "caption") { fields.insert("caption".into(), json!(caption)); }
        Ok(fields)
    })();
    match made {
        Err(why) => Outcome::fail(why, started),
        Ok(fields) => {
            let mut result = fields.clone();
            result.remove("path");
            result.remove("source_identity");
            result.insert("message".into(), json!("The operator sees a Download, with an inline view for images, audio and video."));
            let mut outcome = Outcome::ok(result, started);
            outcome.events.push(("file_offer".into(), fields));
            outcome
        }
    }
}

fn read(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant) -> Outcome {
    let Some(path) = str_arg(args, "path") else {
        return Outcome::fail("Read: `path` is required", started);
    };
    let full = match path_for_open(cwd, path) {
        Ok(full) => full,
        Err(err) => return Outcome::fail(super::said_for_io("Read", std::path::Path::new(path), &err), started),
    };
    let offset = int_arg(args, "offset").unwrap_or(1).max(1) as usize;
    let limit = int_arg(args, "limit").unwrap_or(500).max(1) as usize;
    let start = offset.saturating_sub(1);
    let wanted = start..start.saturating_add(limit);

    let read = open_checked_file_refusing(&full).and_then(|mut file| {
        let mut hashing = crate::events::log::Sha256Reader::hashing(&mut file);
        let read = lines_in(&mut hashing, &wanted)?;
        Ok((read, hashing.sha256_hex_so_far(), file))
    });
    let (read, file_sha256, mut file) = match read {
        Ok(read) => read,
        Err(err) => return Outcome::fail(super::said_for_io("Read", &full, &err), started),
    };
    let file_size = read.bytes;

    if (read.binary || (read.head.starts_with(b"%PDF-") && file_size <= MAX_TOOL_FILE_BYTES))
        && let Some(outcome) = read_document(&read, &mut file, &file_sha256, &wanted, started) {
        return outcome;
    }

    let total_lines = read.total as u64;
    let end = wanted.end.min(read.total);
    let slice = read.kept;
    let truncated = end < read.total;

    let mut out = Map::new();
    out.insert("content".into(), json!(slice.join("\n")));
    out.insert("total_lines".into(), json!(total_lines));
    out.insert("file_size".into(), json!(file_size));
    out.insert("truncated".into(), json!(truncated));
    out.insert("is_binary".into(), json!(false));
    out.insert("file_sha256".into(), json!(file_sha256));
    if read.head.starts_with(b"%PDF-") && file_size > MAX_TOOL_FILE_BYTES {
        out.insert("note".into(), json!("PDF extraction was not attempted for this text because it exceeds the 64 MiB document limit; content shows the original source text. The operator can split a document or use Convert for a text copy."));
    }
    if read.not_utf8 {
        out.insert(
            "not_utf8".into(),
            json!("lines here are not UTF-8 text, so the characters that could not be read are shown as U+FFFD; an Edit built from them will not match the file"),
        );
    }
    if truncated {
        out.insert("next_offset".into(), json!(end + 1));
    }
    Outcome::ok(out, started)
}

fn read_document(read: &LinesRead, file: &mut std::fs::File, file_sha256: &str, wanted: &std::ops::Range<usize>, started: std::time::Instant) -> Option<Outcome> {
    let (kind, note) = extract::identify(file).unwrap_or_else(|why| (extract::Kind::Other, Some(format!("Binary identification is unavailable ({why})."))));
    let mut out = Map::new();
    out.insert("file_size".into(), json!(read.bytes));
    out.insert("file_sha256".into(), json!(file_sha256));
    if !kind.is_document() {
        if !read.binary { return None; }
        let name = if kind == extract::Kind::Ole { kind.name() } else if read.head.starts_with(b"\x89PNG") { "PNG image" } else if read.head.starts_with(b"\xff\xd8\xff") { "JPEG image" } else if read.head.starts_with(b"PK") { "ZIP archive" } else { "binary data" };
        out.insert("content".into(), json!(format!("This file contains {name}; Read cannot extract its text.")));
        out.insert("note".into(), json!(note.unwrap_or_else(|| if kind == extract::Kind::Ole { "Legacy OLE .doc, .xls and .ppt are not read. The operator can use Convert to make a supported document or text copy.".into() } else { "Text extraction is unavailable for this binary format. The operator can use Convert to make a supported document or text copy.".into() })));
        out.insert("total_lines".into(), json!(1));
        out.insert("truncated".into(), json!(false));
        out.insert("is_binary".into(), json!(true));
        return Some(Outcome::ok(out, started));
    }
    let bytes = match extract::bytes(file) {
        Ok(bytes) => bytes,
        Err(why) => return Some(Outcome::fail(why, started)),
    };
    if sha256_hex(&bytes) != file_sha256 { return Some(Outcome::fail("Read: the document changed during extraction. Read it again.", started)); }
    let extracted = match extract::extract(kind, &bytes) {
        Ok(text) => text,
        Err(_) if kind == extract::Kind::Pdf && !read.binary && std::str::from_utf8(&bytes).is_ok() => return None,
        Err(why) => return Some(Outcome::fail(format!("Read: {why}"), started)),
    };
    let total = extracted.text.lines().count();
    let end = wanted.end.min(total);
    let selected: Vec<_> = extracted.text.lines().skip(wanted.start).take(wanted.end.saturating_sub(wanted.start)).collect();
    out.insert("content".into(), json!(selected.join("\n")));
    out.insert("total_lines".into(), json!(total));
    out.insert("truncated".into(), json!(end < total));
    out.insert("is_binary".into(), json!(false));
    out.insert("extracted_from".into(), json!(extracted.from));
    out.insert("note".into(), json!(extracted.note));
    if end < total { out.insert("next_offset".into(), json!(end + 1)); }
    Some(Outcome::ok(out, started))
}

struct LinesRead {
    kept: Vec<String>,
    total: usize,
    bytes: u64,
    binary: bool,
    not_utf8: bool,
    head: Vec<u8>,
}

fn keep_read_line(read: &mut LinesRead, line: &[u8], wanted: &std::ops::Range<usize>) {
    if wanted.contains(&read.total) {
        let text = match line.strip_suffix(b"\n") {
            Some(ended) => ended.strip_suffix(b"\r").unwrap_or(ended),
            None => line,
        };
        read.not_utf8 |= std::str::from_utf8(text).is_err();
        read.kept.push(String::from_utf8_lossy(text).into_owned());
    }
    read.total += 1;
}

fn lines_in(source: impl std::io::Read, wanted: &std::ops::Range<usize>) -> std::io::Result<LinesRead> {
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(source);
    let mut read = LinesRead { kept: Vec::new(), total: 0, bytes: 0, binary: false, not_utf8: false, head: Vec::new() };
    let mut line = Vec::new();
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            if !read.binary && !line.is_empty() { keep_read_line(&mut read, &line, wanted); }
            return Ok(read);
        }
        let taken = chunk.len();
        let head_wanted = 8usize.saturating_sub(read.head.len()).min(taken);
        read.head.extend_from_slice(&chunk[..head_wanted]);
        read.bytes += taken as u64;
        read.binary |= chunk.contains(&0);
        if read.binary {
            read.kept.clear();
            line.clear();
        } else {
            let mut at = 0;
            while at < taken {
                let newline = chunk[at..].iter().position(|&b| b == b'\n');
                let end = newline.map_or(taken, |offset| at + offset + 1);
                if line.len() as u64 + (end - at) as u64 > MAX_TOOL_FILE_BYTES { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "A line of the source exceeds the 64 MiB byte limit. Nothing was returned.")); }
                line.extend_from_slice(&chunk[at..end]);
                if newline.is_some() { keep_read_line(&mut read, &line, wanted); line.clear(); }
                at = end;
            }
        }
        reader.consume(taken);
    }
}

fn write(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant) -> Outcome {
    let (Some(path), Some(content)) = (str_arg(args, "path"), str_arg(args, "content")) else {
        return Outcome::fail("Write: `path` and `content` are required", started);
    };
    let full = resolve(cwd, path);

    if let Err(why) = extract::refuse_overwrite(&full) { return Outcome::refuse(format!("Write: {why}"), started); }

    let before_hash = match crate::storage::atomic::open_regular_file(&full, false).and_then(crate::events::log::sha256_hex_of) {
        Ok(hash) => Some(hash),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Outcome::refuse(
                format!(
                    "Write: {} is there and cannot be read ({err}), so what it holds could not be kept for undo. Nothing was written. The operator can make it readable, or replace it by hand.",
                    full.display()
                ),
                started,
            );
        }
    };
    let is_new_file = before_hash.is_none();

    if let Err(err) = super::beneath::write(cwd, &full, content.as_bytes()) {
        return Outcome::fail(super::said_for_io("Write", &full, &err), started);
    }

    let mut out = Map::new();
    out.insert("bytes_written".into(), json!(content.len()));
    out.insert(
        "before_hash".into(),
        before_hash.map(Value::from).unwrap_or(Value::Null),
    );
    out.insert("after_hash".into(), json!(sha256_hex(content.as_bytes())));
    out.insert("is_new_file".into(), json!(is_new_file));
    Outcome::ok(out, started)
}

struct Edited {
    full: std::path::PathBuf,
    body: String,
    updated: String,
    old: String,
    new: String,
    replacements: usize,
    fuzzy: bool,
}

fn edited(args: &Map<String, Value>, cwd: &std::path::Path) -> Result<Edited, String> {
    let (Some(path), Some(old), Some(new)) = (
        str_arg(args, "path"),
        str_arg(args, "old_string"),
        str_arg(args, "new_string"),
    ) else {
        return Err("Edit: `path`, `old_string` and `new_string` are required".to_string());
    };
    if old.is_empty() {
        return Err("Edit: `old_string` is empty, so it would match between every character of the file. \
                    Nothing was edited. Name the text to replace; to add text, include a neighboring line \
                    in both `old_string` and `new_string`."
            .to_string());
    }
    let full = path_for_open(cwd, path).map_err(|err| super::said_for_io("Edit", std::path::Path::new(path), &err))?;
    extract::refuse_overwrite(&full)?;
    let replace_all = bool_arg(args, "replace_all");

    let body = checked_text(&full).map_err(|err| super::said_for_io("Edit", &full, &err))?;

    let new = in_the_files_line_endings(&body, new);
    let occurrences = body.matches(old).count();
    if occurrences == 0 {
        return match loosely_matched(&body, old, &new, replace_all) {
            Loose::Replaced { updated, replacements } => Ok(Edited { full, body, updated, old: old.to_string(), new, replacements, fuzzy: true }),
            Loose::Ambiguous(count) => Err(format!(
                "Edit: `old_string` matches {count} places once whitespace is set aside. \
                 Pass `replace_all` or extend the string until it is unique."
            )),
            Loose::Absent => Err("Edit: old_string not found in file.".to_string()),
            Loose::TooLarge { bytes, replacements } => Err(too_large_an_edit(bytes, replacements)),
        };
    }
    if occurrences > 1 && !replace_all {
        return Err(format!(
            "Edit: `old_string` appears {occurrences} times. Pass `replace_all` \
             or extend the string until it is unique."
        ));
    }

    let replacements = if replace_all { occurrences } else { 1 };
    let grows_to = body.len() as u64 - (replacements * old.len()) as u64 + replacements as u64 * new.len() as u64;
    if grows_to > MAX_TOOL_FILE_BYTES {
        return Err(too_large_an_edit(grows_to, replacements));
    }
    let updated = if replace_all {
        body.replace(old, &new)
    } else {
        body.replacen(old, &new, 1)
    };
    Ok(Edited { full, body, updated, old: old.to_string(), new, replacements, fuzzy: false })
}

fn too_large_an_edit(bytes: u64, replacements: usize) -> String {
    format!(
        "Edit: making {replacements} replacement(s) would grow the file to about {bytes} bytes, past \
         the {MAX_TOOL_FILE_BYTES}-byte limit a tool edits, so nothing was built or edited. Replace \
         fewer places at a time with a longer `old_string`, or use a shorter `new_string`."
    )
}

pub(crate) fn an_edits_text_before_and_after(args: &Map<String, Value>, cwd: &std::path::Path) -> Option<(String, String)> {
    edited(args, cwd).ok().map(|edit| (edit.body, edit.updated))
}

fn edit(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant) -> Outcome {
    let Edited { full, body, updated, old, new, replacements, fuzzy } = match edited(args, cwd) {
        Ok(edit) => edit,
        Err(said) => return Outcome::fail(said, started),
    };
    if let Err(err) = super::beneath::write(cwd, &full, updated.as_bytes()) {
        return Outcome::fail(super::said_for_io("Edit", &full, &err), started);
    }

    let mut out = Map::new();
    out.insert("diff".into(), json!(unified_snippet(&old, &new)));
    out.insert("replacements_made".into(), json!(replacements));
    if fuzzy {
        out.insert("fuzzy".into(), json!(true));
    }
    out.insert("before_hash".into(), json!(sha256_hex(body.as_bytes())));
    out.insert("after_hash".into(), json!(sha256_hex(updated.as_bytes())));
    Outcome::ok(out, started)
}

enum Loose {
    Replaced { updated: String, replacements: usize },
    Ambiguous(usize),
    Absent,
    TooLarge { bytes: u64, replacements: usize },
}

fn indent_of(line: &str) -> &str {
    line.strip_suffix(line.trim_start()).unwrap_or_default()
}

fn usual_line_ending(body: &str) -> &'static str {
    if body.matches("\r\n").count() * 2 > body.matches('\n').count() { "\r\n" } else { "\n" }
}

fn in_the_files_line_endings(body: &str, text: &str) -> String {
    match usual_line_ending(body) {
        "\r\n" => text.replace("\r\n", "\n").replace('\n', "\r\n"),
        _ => text.to_string(),
    }
}

fn each_place_the_lines_follow_in_turn(lines: &[&str], wanted: &[&str]) -> Vec<usize> {
    let mut fallback = vec![0usize; wanted.len()];
    let mut held = 0;
    for at in 1..wanted.len() {
        while held > 0 && wanted[at] != wanted[held] {
            held = fallback[held - 1];
        }
        if wanted[at] == wanted[held] {
            held += 1;
        }
        fallback[at] = held;
    }
    let mut starts = Vec::new();
    let mut matched = 0;
    for (at, line) in lines.iter().enumerate() {
        while matched > 0 && *line != wanted[matched] {
            matched = fallback[matched - 1];
        }
        if *line == wanted[matched] {
            matched += 1;
        }
        if matched == wanted.len() {
            starts.push(at + 1 - wanted.len());
            matched = 0;
        }
    }
    starts
}

fn loosely_matched(body: &str, old: &str, new: &str, replace_all: bool) -> Loose {
    let wanted: Vec<&str> = old.trim_end_matches('\n').lines().collect();
    if wanted.iter().all(|line| line.trim().is_empty()) {
        return Loose::Absent;
    }
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let bare: Vec<&str> = lines.iter().map(|line| line.trim_end_matches(['\n', '\r']).trim()).collect();
    let wanted_bare: Vec<&str> = wanted.iter().map(|line| line.trim()).collect();
    let starts = each_place_the_lines_follow_in_turn(&bare, &wanted_bare);
    match (starts.len(), replace_all) {
        (0, _) => return Loose::Absent,
        (count, false) if count > 1 => return Loose::Ambiguous(count),
        _ => {}
    }
    let old_indent = indent_of(wanted[0]);
    let ending_used = usual_line_ending(body);
    let mut updated = String::with_capacity(body.len());
    let mut next = 0;
    for start in &starts {
        updated.extend(lines[next..*start].iter().copied());
        let file_indent = indent_of(lines[*start]);
        let last = lines[start + wanted.len() - 1];
        let ending = last
            .strip_prefix(last.trim_end_matches(['\n', '\r']))
            .unwrap_or_default();
        let at_most = updated.len() + lines[next..*start].iter().map(|line| line.len()).sum::<usize>() + new.len() * 2 + new.lines().count() * file_indent.len() + ending.len();
        if at_most as u64 > MAX_TOOL_FILE_BYTES {
            return Loose::TooLarge { bytes: at_most as u64, replacements: starts.len() };
        }
        let replacement: Vec<String> = new
            .trim_end_matches('\n')
            .lines()
            .map(|line| match line.strip_prefix(old_indent) {
                Some(rest) if !line.trim().is_empty() => format!("{file_indent}{rest}"),
                _ => line.to_string(),
            })
            .collect();
        updated.push_str(&replacement.join(ending_used));
        updated.push_str(ending);
        next = start + wanted.len();
    }
    updated.extend(lines[next..].iter().copied());
    Loose::Replaced {
        updated,
        replacements: starts.len(),
    }
}

fn unified_snippet(old: &str, new: &str) -> String {
    let mut out = String::new();
    for line in old.lines() {
        out.push_str(&format!("-{line}\n"));
    }
    for line in new.lines() {
        out.push_str(&format!("+{line}\n"));
    }
    out
}

fn glob(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant) -> Outcome {
    let Some(pattern) = str_arg(args, "pattern") else {
        return Outcome::fail("Glob: `pattern` is required", started);
    };
    let root = str_arg(args, "path")
        .map(|p| resolve(cwd, p))
        .unwrap_or_else(|| cwd.to_path_buf());

    let compiled = match Glob::compiled("Glob", pattern) {
        Ok(compiled) => compiled,
        Err(refused) => return Outcome::fail(refused, started),
    };
    let mut files = Vec::new();
    let mut notes = WalkNotes::within(&root, cwd);
    walk(&root, &root, &|rel| compiled.matches(rel), &mut files, 0, &mut notes);
    if crate::sandbox::kill::this_thread_is_told_to_stop() {
        return Outcome::fail("Glob was stopped before it finished.", started);
    }
    let mut dated: Vec<(std::time::SystemTime, String)> = files
        .into_iter()
        .map(|(rel, _)| {
            let modified = std::fs::symlink_metadata(root.join(&rel))
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (modified, rel)
        })
        .collect();
    dated.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let files: Vec<String> = dated.into_iter().map(|(_, rel)| rel).collect();
    let total = files.len();

    let mut out = Map::new();
    out.insert("files".into(), json!(files));
    out.insert("total_files".into(), json!(total));
    notes.note_what_was_skipped(&mut out);
    Outcome::ok(out, started)
}

const SKIPPED_DIRECTORIES: [&str; 3] = [".git", "target", "node_modules"];

const WALK_FILE_CAP: usize = 5000;

#[derive(Default)]
struct WalkNotes {
    skipped: std::collections::BTreeSet<&'static str>,
    capped: bool,
    may_follow: Vec<std::path::PathBuf>,
    entered: super::paths::DirectoriesEntered,
    links_leading_out: Vec<String>,
    links_already_walked: Vec<String>,
    out_of_time: bool,
    too_deep: Vec<String>,
    unreadable: Vec<String>,
}

impl WalkNotes {
    fn within(walk_root: &std::path::Path, project_root: &std::path::Path) -> WalkNotes {
        WalkNotes {
            may_follow: super::paths::walk_may_follow(walk_root, project_root),
            entered: super::paths::DirectoriesEntered::starting_at(walk_root),
            ..WalkNotes::default()
        }
    }

    fn note_what_was_skipped(&self, out: &mut Map<String, Value>) {
        if !self.skipped.is_empty() {
            out.insert("skipped_directories".into(), json!(self.skipped));
        }
        if !self.links_leading_out.is_empty() {
            out.insert("links_outside_the_project_not_followed".into(), json!(self.links_leading_out));
        }
        if !self.links_already_walked.is_empty() {
            out.insert("links_to_directories_already_walked".into(), json!(self.links_already_walked));
        }
        if self.capped {
            out.insert("stopped_after_files".into(), json!(WALK_FILE_CAP));
        }
        if self.out_of_time {
            out.insert("stopped_when_the_turn_ran_out_of_time".into(), json!(true));
        }
        if !self.too_deep.is_empty() {
            out.insert("directories_below_the_depth_limit".into(), json!(self.too_deep));
            out.insert("depth_limit".into(), json!(MAX_WALK_DEPTH));
        }
        if !self.unreadable.is_empty() {
            out.insert("directories_that_could_not_be_read".into(), json!(self.unreadable));
        }
    }
}

const MAX_WALK_DEPTH: usize = 24;

fn walk(
    root: &std::path::Path,
    dir: &std::path::Path,
    wanted: &dyn Fn(&str) -> bool,
    out: &mut Vec<(String, std::path::PathBuf)>,
    depth: usize,
    notes: &mut WalkNotes,
) {
    if out.len() > WALK_FILE_CAP {
        notes.capped = true;
        return;
    }
    let rel = || dir.strip_prefix(root).unwrap_or(dir).to_string_lossy().to_string();
    if depth > MAX_WALK_DEPTH {
        notes.too_deep.push(rel());
        return;
    }
    let mut listing: Vec<std::fs::DirEntry> = match std::fs::read_dir(dir) {
        Ok(listing) => listing.flatten().collect(),
        Err(err) => {
            notes.unreadable.push(format!("{}: {err}", rel()));
            return;
        }
    };
    super::paths::directories_before_links(&mut listing);
    for item in listing {
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            return;
        }
        if crate::sandbox::kill::this_turn_has_run_out() {
            notes.out_of_time = true;
            return;
        }
        let path = item.path();
        let name = item.file_name().to_string_lossy().to_string();
        if let Some(skipped) = SKIPPED_DIRECTORIES.iter().find(|skip| **skip == name) {
            notes.skipped.insert(skipped);
            continue;
        }
        if super::paths::a_link_leading_out(&item, &notes.may_follow) {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            notes.links_leading_out.push(rel.to_string_lossy().to_string());
            continue;
        }
        if path.is_dir() {
            if notes.entered.a_link_to_one_already_entered(&item) {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                notes.links_already_walked.push(rel.to_string_lossy().to_string());
                continue;
            }
            walk(root, &path, wanted, out, depth + 1, notes);
        } else {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            if wanted(&rel.to_string_lossy()) {
                match path.canonicalize() {
                    Ok(resolved) if notes.may_follow.iter().any(|root| resolved.starts_with(root)) => out.push((rel.to_string_lossy().to_string(), resolved)),
                    Ok(_) => notes.links_leading_out.push(rel.to_string_lossy().to_string()),
                    Err(err) => notes.unreadable.push(format!("{}: {err}", rel.display())),
                }
            }
        }
    }
}

#[cfg(test)]
pub fn matches_glob(pattern: &str, path: &str) -> bool {
    Glob::compiled("Glob", pattern).is_ok_and(|compiled| compiled.matches(path))
}

const MOST_GLOB_BYTES: usize = 1024;
const MOST_GLOB_BRACE_GROUPS: usize = 32;
const MOST_GLOB_EXPANDED_BYTES: usize = 4096;

enum GlobPart {
    AnyDepth,
    Named(Vec<GlobToken>),
}

pub(crate) struct Glob {
    alternatives: Vec<Vec<GlobPart>>,
    names_folders: bool,
}

impl Glob {
    pub(crate) fn compiled(tool: &str, pattern: &str) -> Result<Glob, String> {
        let refused = |what: String| format!("{tool}: the pattern {what}, so it was not matched against any file. Use a shorter pattern with fewer `{{...}}` groups, or several calls.");
        if pattern.len() > MOST_GLOB_BYTES {
            return Err(refused(format!("is {} bytes, past the {MOST_GLOB_BYTES} a pattern may have", pattern.len())));
        }
        let groups = pattern.matches('{').count();
        if groups > MOST_GLOB_BRACE_GROUPS {
            return Err(refused(format!("has {groups} `{{` groups, past the {MOST_GLOB_BRACE_GROUPS} a pattern may have")));
        }
        let expanded = glob_alternatives(pattern);
        let bytes: usize = expanded.iter().map(String::len).sum();
        if bytes > MOST_GLOB_EXPANDED_BYTES {
            return Err(refused(format!("expands to {bytes} bytes, past the {MOST_GLOB_EXPANDED_BYTES} it may expand to")));
        }
        let alternatives = expanded
            .iter()
            .map(|one| {
                let mut parts: Vec<GlobPart> = Vec::new();
                for part in one.split('/').filter(|part| !part.is_empty() && *part != ".") {
                    match part {
                        "**" if matches!(parts.last(), Some(GlobPart::AnyDepth)) => {}
                        "**" => parts.push(GlobPart::AnyDepth),
                        named => parts.push(GlobPart::Named(glob_tokens(named))),
                    }
                }
                parts
            })
            .collect();
        Ok(Glob { alternatives, names_folders: pattern.contains('/') })
    }

    pub(crate) fn matches(&self, path: &str) -> bool {
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        self.alternatives.iter().any(|wanted| components_match(wanted, &parts))
    }

    fn matches_file(&self, path: &str) -> bool {
        match self.names_folders {
            true => self.matches(path),
            false => self.matches(path.rsplit('/').next().unwrap_or(path)),
        }
    }
}

const MOST_BRACE_EXPANSIONS: usize = 256;

fn glob_alternatives(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let Some(open) = chars.iter().position(|c| *c == '{') else {
        return vec![pattern.to_string()];
    };
    let mut depth = 0usize;
    let mut commas = Vec::new();
    let mut close = None;
    for (at, c) in chars.iter().enumerate().skip(open) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(at);
                    break;
                }
            }
            ',' if depth == 1 => commas.push(at),
            _ => {}
        }
    }
    let Some(close) = close else {
        return vec![pattern.to_string()];
    };
    let before: String = chars[..open].iter().collect();
    let after: String = chars[close + 1..].iter().collect();
    let mut cuts = vec![open];
    cuts.extend(commas);
    cuts.push(close);
    let mut out = Vec::new();
    for pair in cuts.windows(2) {
        let choice: String = chars[pair[0] + 1..pair[1]].iter().collect();
        for one in glob_alternatives(&format!("{before}{choice}{after}")) {
            if out.len() >= MOST_BRACE_EXPANSIONS {
                return out;
            }
            out.push(one);
        }
    }
    out
}

fn components_match(wanted: &[GlobPart], parts: &[&str]) -> bool {
    let close = |reached: &mut Vec<bool>| {
        for at in 0..wanted.len() {
            if reached[at] && matches!(wanted[at], GlobPart::AnyDepth) {
                reached[at + 1] = true;
            }
        }
    };
    let mut reached = vec![false; wanted.len() + 1];
    reached[0] = true;
    close(&mut reached);
    for part in parts {
        let mut next = vec![false; wanted.len() + 1];
        for at in (0..wanted.len()).filter(|at| reached[*at]) {
            match &wanted[at] {
                GlobPart::AnyDepth => next[at] = true,
                GlobPart::Named(tokens) => next[at + 1] |= segment_matches(tokens, part),
            }
        }
        close(&mut next);
        if !next.iter().any(|held| *held) {
            return false;
        }
        reached = next;
    }
    reached[wanted.len()]
}

enum GlobToken {
    Char(char),
    One,
    Any,
    Class { negated: bool, ranges: Vec<(char, char)> },
}

impl GlobToken {
    fn takes(&self, c: char) -> bool {
        match self {
            GlobToken::Char(want) => *want == c,
            GlobToken::One => true,
            GlobToken::Any => false,
            GlobToken::Class { negated, ranges } => {
                ranges.iter().any(|(low, high)| *low <= c && c <= *high) != *negated
            }
        }
    }
}

fn glob_tokens(pattern: &str) -> Vec<GlobToken> {
    let p: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    let mut no_class_closes = false;
    while at < p.len() {
        match p[at] {
            '[' if no_class_closes => {
                tokens.push(GlobToken::Char('['));
                at += 1;
            }
            '*' => {
                tokens.push(GlobToken::Any);
                at += 1;
            }
            '?' => {
                tokens.push(GlobToken::One);
                at += 1;
            }
            '[' => {
                let mut inner = at + 1;
                let negated = inner < p.len() && (p[inner] == '!' || p[inner] == '^');
                if negated {
                    inner += 1;
                }
                let first = inner;
                let mut end = None;
                let mut look = first;
                while look < p.len() {
                    if p[look] == ']' && look > first {
                        end = Some(look);
                        break;
                    }
                    look += 1;
                }
                let Some(end) = end else {
                    no_class_closes = true;
                    tokens.push(GlobToken::Char('['));
                    at += 1;
                    continue;
                };
                let mut ranges = Vec::new();
                let mut next = first;
                while next < end {
                    if next + 2 < end && p[next + 1] == '-' {
                        ranges.push((p[next], p[next + 2]));
                        next += 3;
                    } else {
                        ranges.push((p[next], p[next]));
                        next += 1;
                    }
                }
                tokens.push(GlobToken::Class { negated, ranges });
                at = end + 1;
            }
            c => {
                tokens.push(GlobToken::Char(c));
                at += 1;
            }
        }
    }
    tokens
}

fn segment_matches(p: &[GlobToken], text: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);

    while ti < t.len() {
        if pi < p.len() && p[pi].takes(t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && matches!(p[pi], GlobToken::Any) {
            star = pi;
            mark = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && matches!(p[pi], GlobToken::Any) {
        pi += 1;
    }
    pi == p.len()
}

fn grep(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant) -> Outcome {
    let config = crate::config::held::for_the_session(cwd).ok();
    let redactor = crate::sandbox::redaction::from_config(config.as_ref());
    let file_cap = config
        .as_ref()
        .and_then(|config| config.get(GREP_FILE_CAP_KEY))
        .and_then(|entry| entry.node.as_integer())
        .filter(|bytes| *bytes >= 1)
        .map_or(GREP_FILE_CAP_BYTES, |bytes| bytes as u64);
    let Some(pattern) = str_arg(args, "pattern") else {
        return Outcome::fail("Grep: `pattern` is required", started);
    };
    let re = match regex::Regex::new(pattern) {
        Ok(re) => re,
        Err(err) => return Outcome::fail(format!("Grep: bad pattern: {err}"), started),
    };
    let root = match path_for_open(cwd, str_arg(args, "path").unwrap_or(".")) {
        Ok(root) => root,
        Err(err) => return Outcome::fail(format!("Grep: {err}"), started),
    };
    if let Err(err) = open_checked(&root) {
        return Outcome::fail(super::said_for_io("Grep", &root, &err), started);
    }
    let checked_root = root.clone();
    let target = str_arg(args, "target").unwrap_or("content");
    let file_glob = str_arg(args, "file_glob");
    let limit = int_arg(args, "limit").unwrap_or(50).max(1) as usize;
    let context = int_arg(args, "context").unwrap_or(0).clamp(0, 20) as usize;

    let one_file = root
        .is_file()
        .then(|| root.file_name().map(|name| name.to_string_lossy().to_string()))
        .flatten();
    let root = match &one_file {
        Some(_) => root.parent().map(std::path::Path::to_path_buf).unwrap_or_else(|| cwd.to_path_buf()),
        None => root,
    };
    let mut candidates = Vec::new();
    let mut notes = WalkNotes::within(&root, cwd);
    notes.may_follow = vec![root.clone()];
    if let Ok(project) = cwd.canonicalize() && root.starts_with(&project) {
        notes.may_follow.push(project);
    }
    let file_glob = match file_glob.map(|glob| Glob::compiled("Grep's `file_glob`", glob)).transpose() {
        Ok(compiled) => compiled,
        Err(refused) => return Outcome::fail(refused, started),
    };
    let wanted = |rel: &str| file_glob.as_ref().is_none_or(|glob| glob.matches_file(rel));
    match &one_file {
        Some(name) => candidates.push((name.clone(), checked_root)),
        None => walk(&root, &root, &wanted, &mut candidates, 0, &mut notes),
    }
    if crate::sandbox::kill::this_thread_is_told_to_stop() {
        return Outcome::fail("Grep was stopped before it finished.", started);
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let cut_any = std::cell::Cell::new(false);
    let shown = |line: &str| {
        let held = redactor.redact(line).0;
        match held.char_indices().nth(GREP_LINE_CHARS) {
            Some((edge, _)) => {
                cut_any.set(true);
                held[..crate::cli::ui::sanitize::cluster_start_at_or_before(&held, edge)].to_string()
            }
            None => held,
        }
    };
    let shown_around_the_match = |line: &str| {
        let held = redactor.redact(line).0;
        let Some(found) = re.find(&held) else {
            return shown(line);
        };
        let starts_at = held[..found.start()].chars().count();
        if starts_at + found.as_str().chars().count() <= GREP_LINE_CHARS {
            return shown(line);
        }
        cut_any.set(true);
        let byte_at = |chars: usize| held.char_indices().nth(chars).map_or(held.len(), |(at, _)| at);
        let from = starts_at.saturating_sub(GREP_LINE_CHARS / 5);
        let start = crate::cli::ui::sanitize::cluster_start_at_or_after(&held, byte_at(from));
        let end = crate::cli::ui::sanitize::cluster_start_at_or_before(&held, byte_at(from + GREP_LINE_CHARS - 3)).max(start);
        let more = if end < held.len() { "..." } else { "" };
        format!("...{}{more}", &held[start..end])
    };

    let mut matches = Vec::new();
    let mut files_matched = Vec::new();
    let mut total = 0usize;

    let mut too_large = Vec::new();
    let mut not_utf8 = Vec::new();
    let mut unread = Vec::new();
    #[cfg(test)]
    tests::after_grep_walk();
    for (rel, full) in &candidates {
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            return Outcome::fail("Grep was stopped before it finished.", started);
        }
        if crate::sandbox::kill::this_turn_has_run_out() {
            notes.out_of_time = true;
            break;
        }
        let file = match open_checked_file(full) {
            Ok(file) => file,
            Err(err) => {
                unread.push(format!("{rel}: {err}"));
                continue;
            }
        };
        if file.metadata().is_ok_and(|meta| meta.len() > file_cap) {
            too_large.push(rel.clone());
            continue;
        }
        let body = match (|| {
            use std::io::Read;
            let mut body = String::new();
            file.take(file_cap.saturating_add(1)).read_to_string(&mut body)?;
            Ok::<_, std::io::Error>(body)
        })() {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                not_utf8.push(rel.clone());
                continue;
            }
            Err(err) => {
                unread.push(format!("{rel}: {err}"));
                continue;
            }
        };
        if body.len() as u64 > file_cap {
            too_large.push(rel.clone());
            continue;
        }
        let mut hit = false;
        let lines: Vec<&str> = body.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            if !re.is_match(line) {
                continue;
            }
            hit = true;
            total += 1;
            if matches.len() < limit && target == "content" {
                let mut found = Map::new();
                found.insert("file".into(), json!(rel));
                found.insert("line".into(), json!(n + 1));
                found.insert("content".into(), json!(shown_around_the_match(line)));
                if context > 0 {
                    let before: Vec<String> =
                        lines[n.saturating_sub(context)..n].iter().map(|l| shown(l)).collect();
                    let after: Vec<String> = lines[n + 1..(n + 1 + context).min(lines.len())]
                        .iter()
                        .map(|l| shown(l))
                        .collect();
                    found.insert("before".into(), json!(before));
                    found.insert("after".into(), json!(after));
                }
                matches.push(Value::Object(found));
            }
        }
        if hit {
            files_matched.push(rel.clone());
        }
    }

    let mut out = Map::new();
    let listed_past_the_limit = match target == "files" {
        true => files_matched.len() > limit,
        false => total > limit,
    };
    if target == "files" {
        out.insert("matches".into(), json!(files_matched.iter().take(limit).collect::<Vec<_>>()));
    } else {
        out.insert("matches".into(), json!(matches));
    }
    out.insert("total_matches".into(), json!(total));
    out.insert("files_matched".into(), json!(files_matched.len()));
    out.insert("truncated".into(), json!(listed_past_the_limit || notes.capped || notes.out_of_time));
    if cut_any.get() {
        out.insert("lines_cut_to_chars".into(), json!(GREP_LINE_CHARS));
    }
    notes.note_what_was_skipped(&mut out);
    if !too_large.is_empty() {
        out.insert("files_too_large_to_search".into(), json!(too_large));
        out.insert("largest_file_searched_bytes".into(), json!(file_cap));
    }
    if !not_utf8.is_empty() {
        out.insert("files_not_searched_not_utf8".into(), json!(not_utf8));
    }
    if !unread.is_empty() {
        out.insert("files_that_could_not_be_read".into(), json!(unread));
    }
    Outcome::ok(out, started)
}

const A_CANARY_WITHOUT_A_BACKGROUND_JOB: &str = "Bash: `canary` is read only with `background: true`, \
because only a background job is watched by one. Nothing was run.";

fn a_background_call_brings_its_canary(args: &Value) -> Result<(), String> {
    if args.get("background").and_then(Value::as_bool) == Some(true) && args.get("timeout").is_some_and(|value| !value.is_null()) {
        return Err("Bash: timeout is a foreground hard limit and cannot be combined with background:true. Run in the foreground with timeout, or omit timeout and use a canary with Process controls for background work. Nothing was started.".into());
    }

    if let Some(launcher) = args.get("command").and_then(Value::as_str).and_then(crate::sandbox::classifier::hands_work_to_a_service) {
        return Err(super::canary::actions::a_service_cannot_carry_a_canary(&launcher));
    }
    if args.get("background").and_then(Value::as_bool).unwrap_or(false) {
        return super::canary::actions::job_rules(args.get("canary"), super::canary::actions::JobFor::Starting).map(drop);
    }
    if args.get("canary").is_some_and(|given| !given.is_null()) {
        return Err(A_CANARY_WITHOUT_A_BACKGROUND_JOB.to_string());
    }
    Ok(())
}

fn a_job_brings_its_canary(args: &Value, tool: &str, starts_a_job: bool, which: &str) -> Result<(), String> {
    if starts_a_job {
        return super::canary::actions::job_rules(args.get("canary"), super::canary::actions::JobFor::Starting)
            .map(drop)
            .map_err(|why| format!("{tool}: {why}"));
    }
    if args.get("canary").is_some_and(|given| !given.is_null()) {
        return Err(format!(
            "{tool}: `canary` is read only with {which}, because only that starts work that keeps running. Nothing was run."
        ));
    }
    Ok(())
}

fn a_container_with_its_canary(
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    started: std::time::Instant,
    session: Option<&SessionContext<'_>>,
) -> Outcome {
    let starting = super::canary::actions::JobFor::Starting;
    let rules = match super::canary::actions::job_rules(args.get("canary"), starting) {
        Ok(rules) => rules,
        Err(why) => return Outcome::before_dispatch(format!("Orchestrate: {why}"), started),
    };
    let Some(session) = session else {
        return Outcome::before_dispatch(
            "Orchestrate: a container's canary reports to the session that started it, so `run` is only available inside a session. Nothing was started. The manual explains this under \"When a canary cannot be created or changed\".",
            started,
        );
    };
    let _room = match super::canary::actions::room_for_a_job(session.layout, session.session_id, session.agent, starting) {
        Ok(room) => room,
        Err(why) => return Outcome::refuse_before_dispatch(format!("Orchestrate: {why}"), started),
    };
    let produced = match super::orchestrate::run(args, cwd, Some(session.session_id)) {
        Ok(produced) if produced.timed_out => return Outcome::timed_out(produced.result, started),
        Ok(produced) => produced,
        Err(err) => return Outcome::fail(err, started),
    };
    let mut out = produced.result;
    let Some(container) = out.get("container_id").and_then(Value::as_str).map(str::to_string) else {
        return Outcome::ok(out, started);
    };
    let Some(pid) = super::orchestrate::main_pid(&container, cwd) else {
        let status = super::orchestrate::status_of(&container, cwd);
        if let Some(ended) = status.as_deref().filter(|status| matches!(*status, "exited" | "dead")) {
            out.insert("canary".into(), json!({"status": "not_needed", "reason": format!("the container had already ended (`{ended}`) when its canary was set")}));
            return Outcome::ok(out, started);
        }
        let seen = status.map_or_else(|| "its state could not be read".to_string(), |status| format!("the runtime reports it `{status}`"));
        return Outcome::fail(
            match stop_the_container(&container, cwd, session.session_id) {
                true => format!("Orchestrate: the main process of container `{container}` could not be read ({seen}), so no canary could watch it. The container was stopped, so nothing is left running without a canary. The operator must restore local runtime process visibility and PID attribution before running it again; the manual explains this under \"When a canary cannot be created or changed\"."),
                false => format!("Orchestrate: the main process of container `{container}` could not be read ({seen}), so no canary could watch it, and the container could not be stopped: it runs with no canary. The operator must stop it with Orchestrate `stop` and restore local runtime process visibility and PID attribution before retrying; the manual explains this under \"When a canary cannot be created or changed\"."),
            },
            started,
        )
        .with_result(out);
    };
    super::jobs::a_container(&container, session.session_id, pid);
    let watched = super::canary::actions::watch_a_job(session.layout, session.policy, session.session_id, session.agent, &container, &rules);
    let events = match watched {
        Ok(ran) => {
            out.insert("canary".into(), Value::Object(ran.result));
            ran.events
        }
        Err(why) => {
            return Outcome::fail(
                match stop_the_container(&container, cwd, session.session_id) {
                    true => format!("Orchestrate: {why} The container was stopped, so nothing is left running without a canary."),
                    false => format!("Orchestrate: {why} The container `{container}` could not be stopped and runs with no canary; stop it with Orchestrate `stop`. The manual explains this under \"When a canary cannot be created or changed\"."),
                },
                started,
            )
            .with_result(out);
        }
    };
    Outcome { events, ..Outcome::ok(out, started) }
}

fn stop_the_container(container: &str, cwd: &std::path::Path, session_id: &str) -> bool {
    let asked: Map<String, Value> = [("action".to_string(), json!("stop")), ("container_id".to_string(), json!(container))].into_iter().collect();
    super::orchestrate::run(&asked, cwd, Some(session_id)).is_ok_and(|produced| produced.result.get("stopped") == Some(&json!(true)))
}

fn the_kept_job_named(args: &Map<String, Value>, session: Option<&SessionContext<'_>>) -> Option<super::jobs::Kept> {
    super::jobs::kept_job_of(str_arg(args, "session_id")?, session?.session_id)
}

fn stop_a_kept_job(args: &Map<String, Value>, cwd: &std::path::Path, started: std::time::Instant, session: Option<&SessionContext<'_>>) -> Outcome {
    let (Some(id), Some(context)) = (str_arg(args, "session_id"), session) else {
        return Outcome::fail("Process: action `kill` requires `session_id`, the background job's id.", started);
    };
    let because = context.canary_control.as_ref().map(|control| control.says(false));
    match super::jobs::stop_a_kept_job(context.session_id, id, cwd, because.as_deref()) {
        Some(Ok(out)) => Outcome::ok(out, started),
        Some(Err(why)) => Outcome::fail(format!("Process: {why}"), started),
        None => Outcome::fail(format!("Process: no background job with id `{id}`. Call `list` to see what is running."), started),
    }
}

fn give_a_job_its_canary(args: &Map<String, Value>, session: Option<&SessionContext<'_>>, started: std::time::Instant) -> Outcome {
    let Some(id) = str_arg(args, "session_id") else {
        return Outcome::fail("Process: action `canary` requires `session_id`, the background job's id.", started);
    };
    let rules = match super::canary::actions::job_rules(args.get("canary"), super::canary::actions::JobFor::Moved(id)) {
        Ok(rules) => rules,
        Err(why) => return Outcome::fail(why, started),
    };
    let Some(session) = session else {
        return Outcome::fail("Process: a canary reports to the session that owns the job, so `canary` is only available inside a session. The manual explains this under \"When a canary cannot be created or changed\".", started);
    };
    let running = super::jobs::job_owned_by(id, session.session_id) && super::jobs::running_now(id).is_some_and(|now| now.alive);
    if !running {
        return Outcome::fail(format!("Process: no running background job of this session has the id `{id}`. Call `list` to see the jobs and their ids."), started);
    }
    match super::canary::actions::watch_a_job(session.layout, session.policy, session.session_id, session.agent, id, &rules) {
        Ok(ran) => Outcome { events: ran.events, ..Outcome::ok(ran.result, started) },
        Err(why) => Outcome::fail(why, started),
    }
}

pub const GREP_FILE_CAP_BYTES: u64 = 64 * 1024 * 1024;

pub const GREP_FILE_CAP_KEY: &str = "limits.grep_file_bytes";

const GREP_LINE_CHARS: usize = 500;

pub const SHELL_MISSING: &str = "No executable bash candidate was found on the daemon's PATH. The file may be absent or lack executable permissions; the operator must check PATH, permissions and the bash installation, then retry. Install the bash package only if it is absent. Bash and Process normally launch bash; restricted Git reads use the Git reader.";

pub fn the_shell_is_missing(path: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    use std::os::unix::fs::PermissionsExt;
    let found = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .any(|dir| std::fs::metadata(dir.join("bash")).is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0));
    (!found).then_some(SHELL_MISSING)
}

fn names_daemon_socket_access(command: &str, layout: &crate::storage::Layout) -> bool {
    let named = [layout.root().to_path_buf(), layout.socket(), layout.root().join("mcp.sock")];
    if named.iter().any(|path| !path.as_os_str().is_empty() && command.contains(path.to_string_lossy().as_ref()))
        || command.contains("mcp.sock")
    {
        return true;
    }
    command.split([';', '|', '&', '\n']).any(|part| {
        let words: Vec<&str> = part.split_whitespace().skip_while(|word| {
            word.split_once('=').is_some_and(|(name, _)| {
                let mut chars = name.chars();
                chars.next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
                    && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            })
        }).collect();
        let Some(program) = words.first().map(|word| word.trim_matches(['\'', '"']).rsplit('/').next().unwrap_or(word)) else {
            return false;
        };
        let executable = std::env::current_exe().ok().and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()));
        if program == "resolute" || executable.as_deref() == Some(program) {
            return true;
        }
        match program {
            "nc" => words[1..].iter().any(|word| word.trim_matches(['\'', '"']) == "-U"),
            "socat" => words[1..].iter().any(|word| word.trim_matches(['\'', '"']).starts_with("UNIX")),
            _ => false,
        }
    })
}

fn a_background_job_with_its_canary(
    command: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    started: std::time::Instant,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
    session: Option<&SessionContext<'_>>,
) -> Outcome {
    let rules = match super::canary::actions::job_rules(args.get("canary"), super::canary::actions::JobFor::Starting) {
        Ok(rules) => rules,
        Err(why) => return Outcome::before_dispatch(why, started),
    };
    let Some(session) = session else {
        return Outcome::before_dispatch(
            "Bash: a background job's canary reports to the session that started it, so a background job is only started inside a session. Nothing was started.",
            started,
        );
    };
    let _room = match super::canary::actions::room_for_a_job(session.layout, session.session_id, session.agent, super::canary::actions::JobFor::Starting) {
        Ok(room) => room,
        Err(why) => return Outcome::refuse_before_dispatch(why, started),
    };
    let automatic = !posture.sandboxed && !session.operator_answered;
    let launched = if automatic { super::process::spawn_automatic(command, cwd, posture, egress) }
        else if session.operator_answered { super::process::spawn_approved(command, cwd, posture, egress) }
        else { super::process::spawn(command, cwd, posture, egress) };
    let id = match launched {
        Ok(id) => id,
        Err(err) if automatic => return Outcome::refuse(format!("The automatic background filesystem boundary could not be built or installed: {err}. Nothing ran. The operator must repair isolation with resolute setup and resolute doctor, or explicitly approve a fresh call."), started),
        Err(err) => return Outcome::fail(err, started),
    };
    let watched = if super::jobs::running_now(&id).is_some_and(|now| now.alive) {
        super::canary::actions::watch_a_job(session.layout, session.policy, session.session_id, session.agent, &id, &rules).map(Some)
    } else {
        Ok(None)
    };
    let ran = match watched {
        Ok(ran) => ran,
        Err(why) if super::process::stop(&id) => {
            return Outcome::fail(format!("{why} The job was stopped, so nothing is left running without a canary."), started);
        }
        Err(why) => return Outcome::fail(format!("{why} The job had already ended. The manual explains this under \"When a canary cannot be created or changed\"."), started),
    };
    let mut out = Map::new();
    out.insert("stdout".into(), json!(""));
    out.insert("stderr".into(), json!(""));
    out.insert("exit_code".into(), Value::Null);
    out.insert("background_session_id".into(), json!(id));
    let Some(ran) = ran else {
        out.insert("canary".into(), json!({"status": "not_needed", "reason": "the job ended before there was anything to watch; poll it for its output"}));
        return Outcome::ok(out, started);
    };
    out.insert("canary".into(), Value::Object(ran.result));
    Outcome { events: ran.events, ..Outcome::ok(out, started) }
}

pub(crate) fn bash_entry_option(sandboxed: bool, lifted: bool) -> &'static str {
    if lifted && !crate::sandbox::classifier::filesystem_held(sandboxed) {
        // SAFETY: identity getters take no pointers and do not change process state.
        let same_identity = unsafe { libc::getuid() == libc::geteuid() && libc::getgid() == libc::getegid() };
        if same_identity { "-pc" } else { "-c" }
    } else if crate::install::tools::current().is_some() { "-c" } else { "-lc" }
}

pub(crate) fn project_bash_entry_option(command: &str, cwd: &std::path::Path, sandboxed: bool, lifted: bool) -> &'static str {
    match bash_entry_option(sandboxed, lifted) {
        "-lc" if cwd.canonicalize().is_ok_and(|project| crate::install::tools::project_install(command, &project)) => "-c",
        other => other,
    }
}

pub(crate) fn bash(
    args: &Map<String, Value>,
    cwd: &std::path::Path,
    started: std::time::Instant,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
    session: Option<&SessionContext<'_>>,
    lifted: bool,
) -> Outcome {
    let layout = session.map(|context| context.layout);
    let Some(command) = str_arg(args, "command") else {
        return Outcome::before_dispatch("Bash: `command` is required", started);
    };
    let evidence = session.is_some_and(|context| context.evidence && !context.operator_answered);
    if bool_arg(args, "background") {
        return a_background_job_with_its_canary(command, args, cwd, started, posture, egress, session);
    }
    if let Err(why) = a_background_call_brings_its_canary(&Value::Object(args.clone())) {
        return Outcome::before_dispatch(why, started);
    }

    let asked = int_arg(args, "timeout").map(|s| s.max(0) as u64);
    let timeout = crate::sandbox::kill::tool_timeout_in(cwd, "Bash", asked).as_secs();

    let mut confinement = crate::sandbox::run::Confinement::standard().with_wall_time(timeout);
    let mut scale_notice = None;
    if let Some((limits, notice)) =
        crate::sandbox::manifest::session_limits("Bash", session_memory_budget_mb(cwd))
    {
        confinement.limits = crate::sandbox::policy::ResourceLimits {
            wall_time_secs: timeout,
            ..limits
        };
        scale_notice = notice;
    }
    let mut confinement = confinement.in_its_own_tree().with_messages_in_english().for_posture(posture);
    confinement.protect_git_automation = !session.is_some_and(|context| context.operator_answered);
    if evidence {
        confinement.evidence = true;
        confinement.own_tree = true;
        confinement.no_new_privs = true;
        confinement.seccomp = true;
    }
    if let Some(missing) = the_shell_is_missing(std::env::var_os("PATH").as_deref()) {
        return Outcome::before_dispatch(format!("Bash tool unavailable: {missing}"), started);
    }
    let mut ssh_launch: Option<crate::security::ssh_transport::Launch> = None;
    let private_client = if egress.private_lease.is_some() {
        let Some(context) = session.filter(|context| crate::security::private_egress::session_may_lease(context.layout, context.session_id)) else {
            return Outcome::refuse_before_dispatch("The private network approval is no longer valid. The operator can approve a fresh call from their dashboard, CLI or paired private chat.", started);
        };
        if !context.sandbox || posture.waiver != crate::sandbox::run::Waiver::None || lifted {
            return Outcome::refuse_before_dispatch("Private network access requires the standard sandbox. The operator can retry from a confined session.", started);
        }
        let local = crate::security::local::interface_addresses();
        if !local.is_ok_and(|addresses| egress.private_lease.as_ref().is_some_and(|lease| {
            crate::security::private_egress::private_peer(lease.destination.peer.ip(), &addresses) == Ok(true)
        })) {
            return Outcome::refuse_before_dispatch("The destination can no longer receive a private network lease. The operator can approve a fresh call to a separate LAN or tailnet machine.", started);
        }
        let Some(mut words) = crate::sandbox::plain_shape::private_egress_simple_words(command) else {
            return Outcome::refuse_before_dispatch("The private network approval requires a plain client command. The operator can approve a fresh plain call.", started);
        };
        if let Some(lease) = egress.private_lease.as_ref().filter(|lease|matches!(lease.destination.transport,crate::security::private_egress::Transport::Ssh|crate::security::private_egress::Transport::Tcp)) {
            let Some(token)=lease.token() else {return Outcome::refuse_before_dispatch("The SSH capability is unavailable. The operator can approve a fresh foreground call.",started);};
            ssh_launch=match crate::security::ssh_transport::launch(&words,&lease.destination,token,context,lease.approved_ssh.as_ref()) {
                Ok(launch)=>Some(launch),Err(why)=>return Outcome::refuse_before_dispatch(why.to_string(),started),
            };
            let launch=ssh_launch.as_ref().unwrap();
            confinement.protect_git_automation = true;
            Some((launch.program.clone(),launch.arguments.clone()))
        } else {
        let (program, config) = match words[0].as_str() {
            "curl" => ("/usr/bin/curl", Some("-q")),
            "wget" => ("/usr/bin/wget", Some("--no-config")),
            "git" => ("/usr/bin/git", None),
            _ => return Outcome::refuse_before_dispatch("This private network transport has no approved launcher. The operator can retry with a supported client.", started),
        };
        words.remove(0);
        if program == "/usr/bin/git" {
            words = crate::security::private_egress::git_launch_arguments(words, "/usr/bin/false");
        }
        if let Some(config) = config {
            words.insert(0, config.into());
        }
        confinement.protect_git_automation = true;
        Some((program.to_string(), words))
        }
    } else {
        None
    };
    let operation_state = if evidence { Vec::new() } else { git_operation_state_held_read_only(cwd, &confinement) };
    let mut disk = match crate::sandbox::disk::Scope::for_command(cwd, command) {
        Ok(scope) => scope,
        Err(why) => return Outcome::refuse_before_dispatch(format!("Bash: {why}"), started),
    };
    let git_lease = match if evidence { Ok(None) } else { super::paths::git_registry::lease_for_a_foreground_call_watching(cwd, session.is_some_and(|context| context.operator_answered), confinement.protect_git_automation && confinement.own_tree && crate::sandbox::spawn::Sandbox::available(), crate::session::turn::a_line_runs_opaque_code(command)) } {
        Ok(lease) => lease,
        Err(why) => return Outcome::refuse_before_dispatch(format!("Bash: {why}"), started),
    };
    let call = crate::sandbox::kill::one_call_scoped();
    let automatic = !evidence && !posture.sandboxed && !session.is_some_and(|context| context.operator_answered);
    let done =
        match if let Some((program, arguments)) = private_client {
            let args = arguments.iter().map(String::as_str).collect::<Vec<_>>();
            crate::sandbox::run::confined(&program, &args, cwd, confinement, egress)
        } else if let Some(arguments) = crate::sandbox::git_read::bash_read_arguments(command) {
            let prepared = crate::sandbox::git_read::read_command(&arguments, cwd);
            if automatic {
                crate::sandbox::run::bounded_git_read_under_automatic(prepared, cwd, std::time::Duration::from_secs(timeout), confinement, egress)
            } else {
                crate::sandbox::run::bounded_git_read_under(prepared, std::time::Duration::from_secs(timeout), confinement, egress)
            }
        } else if automatic {
            crate::sandbox::run::confined_automatic_bash("bash", &[project_bash_entry_option(command, cwd, posture.sandboxed, lifted), command], cwd, confinement, egress)
        } else {
            crate::sandbox::run::confined("bash", &[project_bash_entry_option(command, cwd, posture.sandboxed, lifted), command], cwd, confinement, egress)
        } {
            Ok(done) => done,
            Err(err) if !evidence && !posture.sandboxed && !session.is_some_and(|context| context.operator_answered) => return Outcome::refuse(format!("The automatic filesystem boundary could not be built or installed: {err}. Nothing ran. The operator must repair isolation with resolute setup and resolute doctor, or review and explicitly approve a fresh call."), started),
            Err(err) => return Outcome::fail(format!("Bash: {err}"), started),
        };
    drop(ssh_launch);
    let left_running = call.stop_what_it_left_running();
    drop(call);
    let git_notice = git_lease.and_then(|lease| lease.finish().notice());

    if let Some(why) = disk.finish() { return Outcome::refuse(why, started); }

    if let Some(breach) = done.breach.as_ref().filter(|breach| breach.limit != crate::sandbox::cgroup::Limit::Pids) {
        return Outcome::limit(breach.clone(), started).with_result(done.observed_result());
    }

    let throttle_note = done.throttle_note(started.elapsed());

    let mut out = Map::new();
    out.insert("stdout".into(), json!(cap(&done.stdout)));
    let mut stderr = cap(&done.stderr);
    if let Some(note) = done.limit_note() { stderr.push_str(&format!("\n{note}")); }
    if let Some(notice) = disk.notice() { stderr.push_str(&format!("\n{notice}")); }
    if let Some(notice) = &git_notice { stderr.push_str(&format!("\n{notice}")); }
    if evidence && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied")) {
        stderr.push_str("\nEvidence policy: project and granted folders are read-only; executables must come from system paths. A permission error alone does not identify the failed operation. The command author can keep this call read-only; the operator can repair file permissions or review and approve a write or project-execution call.");
    }
    if !evidence && automatic && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied")) {
        stderr.push_str("\nThis call had no operator answer and ran with project and granted-folder access. A permission error alone does not identify which operation failed. The operator should inspect the command and named paths, repair ordinary file permissions or configure an existing unprotected folder grant, and run intended host operations in their own shell. Protected places cannot be added by a folder grant.");
    }
    if posture.sandboxed
        && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied"))
        && {
            let discovered;
            let layout = match layout {
                Some(layout) => Some(layout),
                None => {
                    let config = crate::config::load_for_cwd(cwd).ok();
                    discovered = crate::storage::Layout::held_by_this_process().map(|held| held.as_configured(config.as_ref()));
                    discovered.as_ref()
                }
            };
            layout.is_some_and(|layout| names_daemon_socket_access(command, layout))
        }
    {

        stderr.push_str("\nSandbox policy: local sockets belonging to the daemon (the control socket and MCP socket) are not available to tools. The sandbox can refuse local socket access before the daemon receives a connection, so there may be no daemon-side refusal log. Use the operator's own shell for daemon control; retrying will not change that. Say exactly what is needed in your result. A permission error alone does not identify which operation failed.");
    }
    let exit_code = if done.timed_out {
        stderr.push_str(&format!(
            "\n... killed: the command exceeded {} ...",
            done.what_it_ran_past(timeout)
        ));
        if let Some(note) = &throttle_note {
            stderr.push_str(&format!(
                "\n{}", crate::sandbox::run::timeout_throttle_note(note)
            ));
        }
        124
    } else {
        done.exit_code.unwrap_or(-1)
    };
    let kill_note = if done.timed_out {
        None
    } else {
        done.kill_note()
    };
    if let Some(note) = &kill_note {
        stderr.push_str(&format!("\n{note}"));
    }
    if exit_code != 0 && let Some(notice) = git_operation_state_notice(&operation_state, cwd, &stderr) {
        stderr.push_str(&format!("\n{notice}"));
    }
    out.insert("stderr".into(), json!(stderr));
    out.insert("exit_code".into(), json!(exit_code));
    if let Some(asked) = asked.filter(|asked| *asked != timeout) {
        out.insert("timeout_asked_secs".into(), json!(asked));
        out.insert("timeout_used_secs".into(), json!(timeout));
    }
    if let Some(receipt) = done.resource_limit_receipt() { out.insert("resource_limit".into(), receipt); }
    let notes: Vec<String> = [scale_notice, throttle_note, kill_note, done.limit_note()]
        .into_iter()
        .flatten()
        .collect();
    let cap = crate::sandbox::kill::configured_daemon_max(cwd);
    let ended_at_the_ceiling = done.timed_out && !done.turn_ran_out && !cap.is_zero() && timeout == cap.as_secs() && asked.is_none_or(|asked| asked > timeout);
    let base = if ended_at_the_ceiling {
        Outcome::fail(crate::sandbox::kill::past_the_operators_ceiling(cap), started).with_result(out)
    } else if left_running > 0 {
        Outcome::fail(super::canary::actions::a_left_running_job_needs_a_canary(left_running), started).with_result(out)
    } else if done.timed_out {
        Outcome::timed_out(out, started)
    } else {
        Outcome::ok(out, started)
    };
    Outcome {
        operator_notes: notes,
        limit_breach: done.breach.clone(),
        ended_by_sigsys: !done.timed_out && done.ended_by_sigsys(),
        ..base
    }
}

fn session_memory_budget_mb(cwd: &std::path::Path) -> u64 {
    crate::config::held::for_the_session(cwd)
        .ok()
        .and_then(|c| {
            c.get("daemon.session_memory_budget_mb")
                .and_then(|e| e.node.as_integer())
        })
        .map(|v| v.max(1) as u64)
        .unwrap_or(crate::sandbox::policy::DEFAULT_LIMITS.memory_mb)
}

const GIT_OPERATIONS_IN_PROGRESS: [&str; 3] = ["rebase-merge", "rebase-apply", "sequencer"];

const GIT_HISTORY_STATE: [&str; 3] = ["shallow", "objects/info/commit-graph", "objects/info/commit-graphs"];

pub(crate) fn git_operation_state_held_read_only(cwd: &std::path::Path, confinement: &crate::sandbox::run::Confinement) -> Vec<std::path::PathBuf> {
    if !confinement.protect_git_automation || !confinement.own_tree || !crate::sandbox::spawn::Sandbox::available() {
        return Vec::new();
    }
    crate::tools::paths::git_automation_roots(cwd)
        .into_iter()
        .filter(|held| GIT_OPERATIONS_IN_PROGRESS.iter().chain(&GIT_HISTORY_STATE).any(|name| held.ends_with(name)))
        .collect()
}

fn a_failure_names(stderr: &str, held: &std::path::Path, shown: &str) -> bool {
    let whole = held.display().to_string();
    let below_the_repository = whole.find("/.git/").map(|at| &whole[at + 1..]);
    names_at_a_boundary(stderr, shown) || names_at_a_boundary(stderr, &whole) || below_the_repository.is_some_and(|tail| names_at_a_boundary(stderr, tail))
}

fn names_at_a_boundary(text: &str, path: &str) -> bool {
    !path.is_empty() && text.match_indices(path).any(|(at, _)| {
        let rest = text[at..].strip_prefix(path).unwrap_or_default();
        let mut after = rest.chars();
        match after.next() {
            None => true,
            Some('.') => rest.starts_with(&crate::storage::lock::lock_name_of("")) || !after.next().is_some_and(|next| next.is_alphanumeric()),
            Some(next) => !(next.is_alphanumeric() || next == '-' || next == '_'),
        }
    })
}

pub(crate) fn git_operation_state_notice(held: &[std::path::PathBuf], cwd: &std::path::Path, stderr: &str) -> Option<String> {
    let project = cwd.canonicalize().ok();
    let named: Vec<String> = held
        .iter()
        .map(|held| (held, project.as_ref().and_then(|project| held.strip_prefix(project).ok()).unwrap_or(held).display().to_string()))
        .filter(|(held, shown)| a_failure_names(stderr, held, shown))
        .map(|(_, shown)| shown)
        .collect();
    (!named.is_empty()).then(|| format!(
        "Git operation state was held read-only for this call: {}. A call the operator has not answered cannot change it, so a rebase, cherry-pick or revert in progress cannot continue or abort here, and shallow history or a commit graph cannot be rewritten. Retrying will not change that. Only a call the operator approves runs without this boundary: the operator can approve the continue, or read the todo for `exec` lines and finish the operation in their own shell.",
        named.join(", ")
    ))
}

fn cap(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_checked_path_that_moved_is_marked_as_a_refusal() {
        use std::os::unix::fs::OpenOptionsExt;
        let root = crate::storage::scratch::root().join(format!("moved-marker-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::write(root.join("real/held.txt"), "held").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("via")).unwrap();
        let moved = super::open_checked(&root.join("via/held.txt")).unwrap_err();
        let looped = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(root.join("via")).map(|_| ()).unwrap_err();
        let _ = std::fs::remove_dir_all(&root);
        assert!(super::a_checked_path_moved(&moved) && moved.to_string().contains("changed its destination"), "the control failed: a destination change was not marked: {moved}");
        assert!(super::a_checked_path_moved(&looped), "the control failed: a final link (ELOOP) was not marked: {looped}");
        for ordinary in [std::io::Error::new(std::io::ErrorKind::PermissionDenied, "a permission error a later step made, with no errno"), std::io::Error::from_raw_os_error(libc::EACCES)] {
            assert!(!super::a_checked_path_moved(&ordinary), "an ordinary permission error was marked as a moved path, so the operator is told of an escape that did not happen: {ordinary}");
        }
    }


    #[test]
    fn a_stopped_worker_never_dispatches_an_in_process_write() {
        for expired in [false, true] {
            let root = tmp("stopped-worker");
            let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (arrived, waiting) = std::sync::mpsc::channel();
            let (release, released) = std::sync::mpsc::channel();
            let flag = stopped.clone();
            let folder = root.clone();
            let worker = std::thread::spawn(move || {
                let _stop = crate::sandbox::kill::cancel_processes_scoped(Some(flag));
                let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(expired.then(|| std::time::Instant::now() + std::time::Duration::from_millis(100)));
                let slot = slot_for_ticket(tickets_for(1).pop().unwrap()).unwrap();
                arrived.send(()).unwrap();
                released.recv().unwrap();
                let result = run_in_a_tool_slot("Write", &json!({"path":"control", "content":"changed"}), &folder, None, crate::sandbox::run::Waiver::None);
                drop(slot);
                result
            });
            waiting.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            if expired { std::thread::sleep(std::time::Duration::from_millis(150)); }
            else { stopped.store(true, std::sync::atomic::Ordering::SeqCst); }
            release.send(()).unwrap();
            assert!(!worker.join().unwrap().success);
            assert!(!root.join("control").exists());
            let _stop = crate::sandbox::kill::cancel_processes_scoped(Some(stopped.clone()));
            if !expired { assert!(slot_for_ticket(tickets_for(1).pop().unwrap()).is_err()); }
            drop(_stop);
            let control = run_in_a_tool_slot("Write", &json!({"path":"control", "content":"allowed"}), &root, None, crate::sandbox::run::Waiver::None);
            assert!(control.success, "{:?}", control.error);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_queued_worker_rechecks_its_authority_after_revocation() {
        for revoked in [false, true] {
            let root = tmp("authority-worker");
            let revision = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let approved = WorkerAuthority::approved(&revision);
            let pool = std::sync::Arc::new(ToolSlots {
                limit: std::sync::atomic::AtomicUsize::new(1),
                running: std::sync::Mutex::new(1),
                freed: std::sync::Condvar::new(),
            });
            let occupied = pool.clone();
            let (arrived, waiting) = std::sync::mpsc::channel();
            let (release, released) = std::sync::mpsc::channel();
            let folder = root.clone();
            let worker = std::thread::spawn(move || {
                let _authority = WorkerAuthority::enter(Some(approved));
                arrived.send(()).unwrap();
                released.recv().unwrap();
                match a_slot_unless_told_to_stop(&pool) {
                    Ok(slot) => {
                        std::mem::forget(slot);
                        run_in_a_tool_slot("Write", &json!({"path":"control", "content":"changed"}), &folder, None, crate::sandbox::run::Waiver::None)
                    },
                    Err(why) => Outcome::fail(why, std::time::Instant::now()),
                }
            });
            waiting.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            if revoked { revision.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
            *occupied.running.lock().unwrap() = 0;
            occupied.freed.notify_one();
            release.send(()).unwrap();
            let result = worker.join().unwrap();
            assert_eq!(result.success, !revoked, "{:?}", result.error);
            assert_eq!(root.join("control").exists(), !revoked);
            if revoked { assert_eq!(result.error.as_deref(), Some(AUTHORITY_CHANGED)); }
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn only_trusted_container_protection_uses_the_reserved_lane() {
        let trusted = CanaryControl { canary: "c_control".into(), rule: "runtime_over".into() };
        for action in ["stop", "pause", "run", "build", "exec", "unpause"] {
            let args = json!({"action":action, "container_id":"owned"});
            assert_eq!(reserved_control("Orchestrate", &args, Some(&trusted)), matches!(action, "stop" | "pause"));
            assert!(!reserved_control("Orchestrate", &args, None));
            assert!(!reserved_control("Bash", &args, Some(&trusted)));
        }
        let _first = control_slot().unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(std::time::Instant::now() + std::time::Duration::from_millis(150)));
            sent.send(control_slot().is_err()).unwrap();
        });
        assert!(received.recv_timeout(std::time::Duration::from_secs(2)).unwrap(), "reserved controls must remain bounded");
        worker.join().unwrap();
    }

    #[test]
    fn a_model_or_mcp_argument_cannot_construct_canary_provenance() {
        let mut call = crate::mcp::ExternalCall {
            call_id: "mcp_control".into(), client: "canary rule".into(),
            client_name: json!({"canary_id":"c_control", "rule":"runtime_over"}).to_string(),
            tool: "Process".into(), args: json!({"reason":"stopped by canary rule runtime_over"}).as_object().unwrap().clone(),
        };
        assert!(super::CanaryControl::from_call(&call).is_none());
        call.call_id = "canary_control".into();
        let trusted = super::CanaryControl::from_call(&call).unwrap();
        assert_eq!(trusted.requested_by(), "canary rule runtime_over of canary c_control");
        call.client = "external".into();
        assert!(super::CanaryControl::from_call(&call).is_none());
    }

    #[test]
    fn a_queued_payload_carries_every_required_field_of_its_event() {
        let payload = super::queued_payload(4, 4, Some("call_9"));
        let schema = crate::events::lookup("resource_limit_hit").expect("the event is declared");
        for field in schema.fields.iter().filter(|f| f.required) {
            assert!(
                payload.contains_key(field.name),
                "queued_payload omits the required field `{}`, so the queued event is refused in silence",
                field.name
            );
        }
        assert_eq!(payload.get("action_taken").and_then(|v| v.as_str()), Some("tool_queued"));
    }

    use super::*;

    #[test]
    fn a_missing_path_tells_the_model_to_name_one_that_exists_and_a_forbidden_one_names_the_operator() {
        use std::os::unix::fs::PermissionsExt;
        let project = std::fs::canonicalize(tmp("io-said")).unwrap();
        let missing = project.join("absent.txt");
        let args = json!({"path": missing.display().to_string()});
        let read_missing = read(args.as_object().unwrap(), &project, std::time::Instant::now());
        let edit_args = json!({"path": missing.display().to_string(), "old_string": "a", "new_string": "b"});
        let edit_missing = edit(edit_args.as_object().unwrap(), &project, std::time::Instant::now());
        let held = project.join("held.txt");
        std::fs::write(&held, "kept\n").unwrap();
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&held).is_ok();
        let args = json!({"path": held.display().to_string()});
        let read_forbidden = read(args.as_object().unwrap(), &project, std::time::Instant::now());
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&project);
        for (what, outcome) in [("Read", &read_missing), ("Edit", &edit_missing)] {
            let said = outcome.error.clone().unwrap_or_default();
            assert!(!outcome.success, "{what}: the control failed: a missing file was read");
            assert!(said.contains("name a path that exists"), "{what} of a missing path gives no repair: {said}");
            if what == "Read" && missing.starts_with("/tmp") {
                assert!(said.contains("not found in Read's filesystem view") && said.contains("Bash /tmp is private") && said.contains("project folder"), "{said}");
            } else {
                assert!(said.contains("does not exist"), "{said}");
            }
        }
        if readable_anyway {
            eprintln!("stood down: this account reads a mode 000 file, so the forbidden half cannot be measured here");
            return;
        }
        let said = read_forbidden.error.clone().unwrap_or_default();
        assert!(!read_forbidden.success);
        assert!(said.contains("the operator") && said.contains("do not retry"), "a file this account may not open is reported as if the model could fix it: {said}");
    }

    #[test]
    fn a_file_swapped_for_a_link_after_it_was_checked_is_not_read_through_it() {
        let project = std::fs::canonicalize(tmp("swapped-read")).unwrap();
        let outside = std::fs::canonicalize(tmp("swapped-read-outside")).unwrap();
        let secret = outside.join("held.txt");
        std::fs::write(&secret, "THE OUTSIDE FILE'S OWN WORDS\n").unwrap();
        let checked = project.join("notes.txt");
        std::fs::write(&checked, "an ordinary line\n").unwrap();
        let args = json!({"path": checked.display().to_string()});
        let control = read(args.as_object().unwrap(), &project, std::time::Instant::now());
        assert!(control.success && control.result["content"].to_string().contains("ordinary"), "the control: Read did not read the checked file: {:?}", control.error);
        std::fs::remove_file(&checked).unwrap();
        std::os::unix::fs::symlink(&secret, &checked).unwrap();
        let read_through = read(args.as_object().unwrap(), &project, std::time::Instant::now());
        let edit_args = json!({"path": checked.display().to_string(), "old_string": "OWN", "new_string": "own"});
        let edited = edit(edit_args.as_object().unwrap(), &project, std::time::Instant::now());
        let after = std::fs::read_to_string(&secret).unwrap();
        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&outside);
        assert!(
            !serde_json::Value::Object(read_through.result.clone()).to_string().contains("OUTSIDE FILE"),
            "Read returned a file outside the project through a link put where the checked file was"
        );
        assert!(!edited.success && after.contains("OWN"), "Edit changed a file outside the project through a link put where the checked file was");
    }

    #[test]
    fn file_calls_refuse_a_changed_parent_before_reading_content() {
        let project = tmp("changed-parent").canonicalize().unwrap();
        let outside = tmp("changed-parent-outside").canonicalize().unwrap();
        std::fs::create_dir(project.join("sub")).unwrap();
        std::fs::write(project.join("sub/held.txt"), "ordinary line\n").unwrap();
        std::fs::write(outside.join("held.txt"), "outside words\n").unwrap();
        let path = project.join("sub/held.txt");
        let calls = [
            ("Read", json!({"path":path})),
            ("Edit", json!({"path":path, "old_string":"outside", "new_string":"changed"})),
            ("Grep", json!({"path":path, "pattern":"outside"})),
        ];
        std::fs::rename(project.join("sub"), project.join("saved")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("sub")).unwrap();
        let mut failures = Vec::new();
        for (tool, args) in calls {
            let outcome = run(tool, &args, &project);
            let refused_before_reading = !outcome.success && outcome.error.as_deref().is_some_and(|error| error.contains("changed its destination after it was checked"));
            eprintln!("{tool}: changed parent {} before content was read", if refused_before_reading { "refused" } else { "accepted" });
            if !refused_before_reading { failures.push(format!("{tool}: {:?}", outcome.error)); }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!(std::fs::read_to_string(outside.join("held.txt")).unwrap(), "outside words\n");
        std::fs::remove_dir_all(project).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn file_calls_refuse_a_changed_leaf_before_reading_content() {
        let project = tmp("changed-leaf").canonicalize().unwrap();
        let outside = tmp("changed-leaf-outside").canonicalize().unwrap();
        std::fs::write(project.join("held.txt"), "ordinary line\n").unwrap();
        std::fs::write(outside.join("held.txt"), "outside words\n").unwrap();
        let path = project.join("held.txt");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(outside.join("held.txt"), &path).unwrap();
        let mut failures = Vec::new();
        for (tool, args) in [
            ("Read", json!({"path":path})),
            ("Edit", json!({"path":path, "old_string":"absent", "new_string":"changed"})),
            ("Grep", json!({"path":path, "pattern":"outside"})),
        ] {
            let outcome = run(tool, &args, &project);
            let refused_before_reading = !outcome.success && outcome.error.as_deref().is_some_and(|error| error.contains("is a symbolic link; name the file it points to"));
            eprintln!("{tool}: changed leaf {} before content was read", if refused_before_reading { "refused" } else { "accepted" });
            if !refused_before_reading { failures.push(format!("{tool}: {:?}", outcome.error)); }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!(std::fs::read_to_string(outside.join("held.txt")).unwrap(), "outside words\n");
        std::fs::remove_dir_all(project).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn file_calls_accept_parent_relative_paths_and_a_linked_project() {
        let project = tmp("relative-file-calls").canonicalize().unwrap();
        std::fs::create_dir(project.join("sub")).unwrap();
        let linked = project.with_extension("linked");
        std::os::unix::fs::symlink(&project, &linked).unwrap();
        for cwd in [&project, &linked] {
            std::fs::write(project.join("held.txt"), "ordinary line\n").unwrap();
            for (tool, args) in [
                ("Read", json!({"path":"sub/../held.txt"})),
                ("Grep", json!({"path":"sub/../held.txt", "pattern":"ordinary"})),
                ("Edit", json!({"path":"sub/../held.txt", "old_string":"ordinary", "new_string":"updated"})),
            ] {
                let outcome = run(tool, &args, cwd);
                assert!(outcome.success, "{tool} from {}: {:?}", cwd.display(), outcome.error);
                eprintln!("{tool}: parent-relative path accepted from {}", cwd.display());
            }
            assert_eq!(std::fs::read_to_string(project.join("held.txt")).unwrap(), "updated line\n");
        }
        std::fs::remove_file(linked).unwrap();
        std::fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn grep_follows_a_link_between_project_directories() {
        let project = tmp("grep-project-link").canonicalize().unwrap();
        let outside = tmp("grep-project-link-outside").canonicalize().unwrap();
        for name in ["search", "other"] { std::fs::create_dir(project.join(name)).unwrap(); }
        std::fs::write(project.join("other/held.txt"), "ordinary control\n").unwrap();
        std::fs::write(outside.join("held.txt"), "outside words\n").unwrap();
        std::os::unix::fs::symlink(project.join("other"), project.join("search/linked")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("search/outside")).unwrap();
        let outcome = run("Grep", &json!({"path":"search", "pattern":"ordinary|outside"}), &project);
        assert!(outcome.success, "{:?}", outcome.error);
        assert_eq!(outcome.result["total_matches"], 1, "a link between directories in the same project was not searched");
        assert!(!json!(outcome.result).to_string().contains("outside words"));
        eprintln!("Grep: link between project directories searched; link outside the project left alone");
        std::fs::remove_dir_all(project).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    fn walked_within_a_turn_deadline(tool: &'static str, args: Value, project: std::path::PathBuf) -> Outcome {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(std::time::Instant::now() + std::time::Duration::from_secs(3)));
            let _ = tx.send(run(tool, &args, &project));
        });
        rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap_or_else(|_| panic!("{tool} kept walking past its turn deadline"))
    }

    fn walks_each_linked_directory_once(tool: &'static str, args: Value, matched: &str, found: u64) {
        let project = tmp(&format!("{tool}-self-links")).canonicalize().unwrap();
        std::fs::create_dir(project.join("inner")).unwrap();
        std::fs::write(project.join("inner/kept.txt"), "kept\n").unwrap();
        for at in [project.clone(), project.join("inner")] {
            for n in 0..3 {
                std::os::unix::fs::symlink(".", at.join(format!("again{n}"))).unwrap();
            }
        }
        let started = std::time::Instant::now();
        let outcome = walked_within_a_turn_deadline(tool, args, project.clone());
        std::fs::remove_dir_all(&project).unwrap();
        eprintln!("{tool}: answered in {:?}: {}", started.elapsed(), json!(outcome.result).to_string().chars().take(300).collect::<String>());
        assert!(outcome.success, "{tool}: {:?}", outcome.error);
        assert!(outcome.result.get("stopped_when_the_turn_ran_out_of_time").is_none(), "{tool} walked self-links until the turn ran out");
        assert_eq!(outcome.result[matched], found, "{tool} counted a file more than once");
        assert_eq!(outcome.result["links_to_directories_already_walked"].as_array().map(Vec::len), Some(6), "{tool} did not name the links it did not walk again");
    }

    #[test]
    fn glob_walks_each_linked_directory_once() {
        walks_each_linked_directory_once("Glob", json!({"pattern":"**/*.absent"}), "total_files", 0);
    }

    #[test]
    fn grep_walks_each_linked_directory_once() {
        walks_each_linked_directory_once("Grep", json!({"pattern":"kept"}), "total_matches", 1);
    }

    fn walks_a_real_directory_first_reached_through_a_link(tool: &str, args: Value, matched: &str) {
        let project = tmp(&format!("{tool}-real-after-link")).canonicalize().unwrap();
        std::fs::create_dir_all(project.join("a")).unwrap();
        std::fs::create_dir_all(project.join("x/deep")).unwrap();
        std::fs::write(project.join("x/deep/kept.txt"), "kept\n").unwrap();
        std::os::unix::fs::symlink("../x/deep", project.join("a/l")).unwrap();
        let outcome = run(tool, &args, &project);
        std::fs::remove_dir_all(&project).unwrap();
        assert!(outcome.success, "{tool}: {:?}", outcome.error);
        assert!(outcome.result.get("links_to_directories_already_walked").is_none(), "{tool} called a real directory a link: {}", json!(outcome.result));
        assert_eq!(outcome.result[matched], 2, "{tool} did not reach the real directory's file: {}", json!(outcome.result));
    }

    #[test]
    fn glob_walks_a_real_directory_first_reached_through_a_link() {
        walks_a_real_directory_first_reached_through_a_link("Glob", json!({"pattern":"**/*.txt"}), "total_files");
    }

    #[test]
    fn grep_walks_a_real_directory_first_reached_through_a_link() {
        walks_a_real_directory_first_reached_through_a_link("Grep", json!({"pattern":"kept"}), "total_matches");
    }

    std::thread_local! {
        static GREP_WALK_FINISHED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn after_grep_walk() {
        GREP_WALK_FINISHED.with(|held| {
            if let Some(change) = held.borrow_mut().take() { change(); }
        });
    }

    #[test]
    fn grep_checks_each_file_after_the_walk() {
        for parent in [false, true] {
            let project = tmp(&format!("grep-after-walk-{parent}")).canonicalize().unwrap();
            let outside = tmp(&format!("grep-after-walk-outside-{parent}")).canonicalize().unwrap();
            std::fs::create_dir(project.join("sub")).unwrap();
            std::fs::write(project.join("sub/notes.txt"), "ordinary line\n").unwrap();
            std::fs::write(project.join("good.txt"), "ordinary control\n").unwrap();
            std::fs::write(outside.join("notes.txt"), "outside words\n").unwrap();
            GREP_WALK_FINISHED.with(|held| *held.borrow_mut() = Some(Box::new({
                let project = project.clone();
                let outside = outside.clone();
                move || {
                    if parent {
                        std::fs::rename(project.join("sub"), project.join("saved")).unwrap();
                        std::os::unix::fs::symlink(&outside, project.join("sub")).unwrap();
                    } else {
                        std::fs::remove_file(project.join("sub/notes.txt")).unwrap();
                        std::os::unix::fs::symlink(outside.join("notes.txt"), project.join("sub/notes.txt")).unwrap();
                    }
                }
            })));
            let outcome = run("Grep", &json!({"path":".", "pattern":"ordinary|outside"}), &project);
            assert!(outcome.success, "{:?}", outcome.error);
            assert!(!json!(outcome.result.clone()).to_string().contains("outside words"), "content changed after the walk was read without checking its descriptor");
            assert_eq!(outcome.result["total_matches"], 1);
            assert!(outcome.result["files_that_could_not_be_read"].is_array(), "a refused file was not named: {:?}", outcome.result);
            eprintln!("Grep after walk, changed {}: refused before content was read; unchanged control searched", if parent { "parent" } else { "file" });
            std::fs::remove_dir_all(project).unwrap();
            std::fs::remove_dir_all(outside).unwrap();
        }
    }

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = crate::storage::scratch::root()
            .join(format!("resolute-exec-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_bash_call_that_plants_absent_git_automation_has_it_moved_aside_before_its_result() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("absent git automation fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let d = tmp("git-plant");
        let project = d.join("project");
        std::fs::create_dir_all(project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let project = project.canonicalize().unwrap();
        let registry = std::sync::Arc::new(crate::tools::paths::git_registry::Registry::at(&d.join("state")).unwrap());
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(registry));
        let planted = run("Bash", &json!({"command": "mkdir .git/rebase-apply && printf 'exec touch planted' > .git/rebase-apply/todo; printf ok > .pre-commit-config.yaml"}), &project);
        let ordinary = run("Bash", &json!({"command": "printf ok > notes.txt"}), &project);
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
        let gone = [".git/rebase-apply", ".pre-commit-config.yaml"].map(|name| std::fs::symlink_metadata(project.join(name)).is_err());
        let ordinary_kept = project.join("notes.txt").is_file();
        let _ = std::fs::remove_dir_all(&d);
        let stderr = |outcome: &Outcome| outcome.result.get("stderr").and_then(Value::as_str).unwrap_or_default().to_string();
        assert_eq!(planted.result.get("exit_code"), Some(&json!(0)), "the control failed: the planting command did not run: {:?} {}", planted.error, stderr(&planted));
        assert_eq!(gone, [true, true], "{}", stderr(&planted));
        assert!(stderr(&planted).contains("exec or x lines before restoring"), "{}", stderr(&planted));
        assert!(ordinary_kept && !stderr(&ordinary).contains("moved aside"), "{}", stderr(&ordinary));
    }

    #[test]
    fn read_returns_every_declared_field() {
        let d = tmp("read");
        std::fs::write(d.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        let o = run("Read", &json!({"path": "a.txt"}), &d);
        assert!(o.success, "{:?}", o.error);
        for field in [
            "content",
            "total_lines",
            "file_size",
            "truncated",
            "is_binary",
        ] {
            assert!(o.result.contains_key(field), "missing {field}");
        }
        assert_eq!(o.result["content"], json!("one\ntwo\nthree"));
        assert_eq!(o.result["total_lines"], json!(3));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn read_paginates_and_reports_where_to_resume() {
        let d = tmp("page");
        let body: String = (1..=10).map(|n| format!("line{n}\n")).collect();
        std::fs::write(d.join("a.txt"), body).unwrap();
        let o = run(
            "Read",
            &json!({"path": "a.txt", "offset": 3, "limit": 2}),
            &d,
        );
        assert_eq!(o.result["content"], json!("line3\nline4"));
        assert_eq!(o.result["truncated"], json!(true));
        assert_eq!(
            o.result["next_offset"],
            json!(5),
            "line5 is the next unread line"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_binary_file_is_reported_not_mangled_into_lossy_text() {
        let d = tmp("bin");
        std::fs::write(d.join("b.bin"), [0u8, 159, 146, 150]).unwrap();
        let o = run("Read", &json!({"path": "b.bin"}), &d);
        assert_eq!(o.result["is_binary"], json!(true));
        assert!(o.result["content"].as_str().unwrap().contains("binary data"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_records_both_hashes_so_the_change_is_auditable() {
        let d = tmp("write");
        let o = run("Write", &json!({"path": "n.txt", "content": "hello"}), &d);
        assert!(o.success, "{:?}", o.error);
        assert_eq!(o.result["is_new_file"], json!(true));
        assert_eq!(o.result["before_hash"], Value::Null);
        assert_eq!(std::fs::read_to_string(d.join("n.txt")).unwrap(), "hello");

        let o = run("Write", &json!({"path": "n.txt", "content": "again"}), &d);
        assert_eq!(o.result["is_new_file"], json!(false));
        assert!(
            o.result["before_hash"].is_string(),
            "overwrite lost the before hash"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn edit_refuses_an_ambiguous_match_rather_than_guessing() {
        let d = tmp("edit-ambig");
        std::fs::write(d.join("a.txt"), "x\nx\n").unwrap();
        let o = run(
            "Edit",
            &json!({"path": "a.txt", "old_string": "x", "new_string": "y"}),
            &d,
        );
        assert!(!o.success);
        assert!(o.error.unwrap().contains("appears 2 times"));
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "x\nx\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn edit_replaces_once_or_all_on_request() {
        let d = tmp("edit");
        std::fs::write(d.join("a.txt"), "keep\nold\nkeep\n").unwrap();
        let o = run(
            "Edit",
            &json!({"path": "a.txt", "old_string": "old", "new_string": "new"}),
            &d,
        );
        assert!(o.success, "{:?}", o.error);
        assert_eq!(o.result["replacements_made"], json!(1));
        assert!(
            std::fs::read_to_string(d.join("a.txt"))
                .unwrap()
                .contains("new")
        );

        std::fs::write(d.join("b.txt"), "a\na\na\n").unwrap();
        let o = run(
            "Edit",
            &json!({"path": "b.txt", "old_string": "a", "new_string": "b", "replace_all": true}),
            &d,
        );
        assert_eq!(o.result["replacements_made"], json!(3));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_edit_that_would_grow_the_file_past_the_limit_is_refused_before_it_is_built() {
        let d = tmp("edit-growth");
        std::fs::write(d.join("same.txt"), "a".repeat(2 * 1024 * 1024)).unwrap();
        std::fs::write(d.join("lines.txt"), "a\n".repeat(200_000)).unwrap();
        std::fs::write(d.join("small.txt"), "a".repeat(1024)).unwrap();
        let control = run("Edit", &json!({"path": "small.txt", "old_string": "a", "new_string": "bb", "replace_all": true}), &d);
        assert!(control.success, "the control failed: an ordinary replace_all was refused: {:?}", control.error);
        let mut failed = Vec::new();
        for (shape, args) in [
            ("an empty old_string", json!({"path": "small.txt", "old_string": "", "new_string": "x".repeat(65536), "replace_all": true})),
            ("one character in a file made of it", json!({"path": "same.txt", "old_string": "a", "new_string": "x".repeat(40), "replace_all": true})),
            ("a whitespace-loose match on every line", json!({"path": "lines.txt", "old_string": " a ", "new_string": "x".repeat(400), "replace_all": true})),
        ] {
            let before = [std::fs::read(d.join("small.txt")).unwrap(), std::fs::read(d.join("same.txt")).unwrap(), std::fs::read(d.join("lines.txt")).unwrap()];
            let started = crate::enforcement::processor_time();
            let prepared = an_edits_text_before_and_after(args.as_object().unwrap(), &d).map(|(_, after)| after.len());
            let o = run("Edit", &args, &d);
            let took = crate::enforcement::processor_time().saturating_sub(started);
            let said = o.error.clone().unwrap_or_default();
            eprintln!("{shape}: prepared {prepared:?}, answered in {took:?}: {said}");
            let after = [std::fs::read(d.join("small.txt")).unwrap(), std::fs::read(d.join("same.txt")).unwrap(), std::fs::read(d.join("lines.txt")).unwrap()];
            if prepared.is_some() { failed.push(format!("{shape}: the edit was built ({prepared:?} bytes) while the call was prepared, before any question")); }
            if o.success || after != before { failed.push(format!("{shape}: the edit was made")); }
            if !(said.contains("old_string") && (said.contains("is empty") || said.contains(&MAX_TOOL_FILE_BYTES.to_string()))) { failed.push(format!("{shape}: the refusal does not say what was too large and what to do: {said}")); }
            if took >= std::time::Duration::from_secs(5) { failed.push(format!("{shape}: refusing took {took:?} of processor time")); }
        }
        let _ = std::fs::remove_dir_all(&d);
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn a_loose_edit_search_takes_time_in_proportion_to_the_file() {
        let d = tmp("edit-loose-search");
        std::fs::write(d.join("same.txt"), "a\n".repeat(2_000_000)).unwrap();
        std::fs::write(d.join("small.txt"), "  one();\n  two();\n  one();\n  three();\n").unwrap();
        let control = run("Edit", &json!({"path": "small.txt", "old_string": "one();\nthree();", "new_string": "one();\nfour();"}), &d);
        assert!(control.success && std::fs::read_to_string(d.join("small.txt")).unwrap().contains("  four();"), "the control failed: a loose match was not found: {:?}", control.error);
        let args = json!({"path": "same.txt", "old_string": format!("{}b", "a\n".repeat(20_000)), "new_string": "c"});
        let root = d.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = crate::enforcement::processor_time();
            let prepared = an_edits_text_before_and_after(args.as_object().unwrap(), &root).is_some();
            let o = run("Edit", &args, &root);
            let _ = sender.send((prepared, o.success, o.error.unwrap_or_default(), crate::enforcement::processor_time().saturating_sub(started)));
        });
        let answer = receiver.recv_timeout(std::time::Duration::from_secs(30));
        let _ = std::fs::remove_dir_all(&d);
        let (prepared, success, error, took) = answer.expect("an old_string of 20000 lines that never matches, in a file of 2000000 equal lines, was still being searched for after 30s");
        eprintln!("searched 2000000 lines for 20001 twice in {took:?}: {error}");
        assert!(!prepared && !success && error.contains("not found"), "{error}");
        assert!(took < std::time::Duration::from_secs(5), "searching took {took:?}");
    }

    #[test]
    fn edit_on_a_missing_string_changes_nothing() {
        let d = tmp("edit-miss");
        std::fs::write(d.join("a.txt"), "hello\n").unwrap();
        let o = run(
            "Edit",
            &json!({"path": "a.txt", "old_string": "nope", "new_string": "x"}),
            &d,
        );
        assert!(!o.success);
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "hello\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn glob_finds_by_pattern_and_skips_the_noise_directories() {
        let d = tmp("glob");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        std::fs::write(d.join("src/lib.rs"), "").unwrap();
        std::fs::write(d.join("README.md"), "").unwrap();
        std::fs::write(d.join(".git/config.rs"), "").unwrap();

        let o = run("Glob", &json!({"pattern": "**/*.rs"}), &d);
        let files: Vec<String> = serde_json::from_value(o.result["files"].clone()).unwrap();
        assert!(files.iter().any(|f| f.ends_with("main.rs")), "{files:?}");
        assert!(files.iter().any(|f| f.ends_with("lib.rs")), "{files:?}");
        assert!(!files.iter().any(|f| f.contains(".git")), "{files:?}");
        assert!(!files.iter().any(|f| f.ends_with(".md")), "{files:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn edit_tolerates_indentation_the_model_got_wrong_and_keeps_the_files() {
        let d = tmp("editfuzzy");
        let file = d.join("a.py");
        std::fs::write(&file, "def f():\n\tif x:\n\t\treturn 1\n\treturn 2\n").unwrap();
        let o = run(
            "Edit",
            &json!({"path": "a.py", "old_string": "    if x:\n        return 1", "new_string": "    if y:\n        return 3"}),
            &d,
        );
        assert!(o.success, "{:?}", o.error);
        assert_eq!(o.result["fuzzy"], json!(true));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "def f():\n\tif y:\n\t    return 3\n\treturn 2\n"
        );
        let absent = run(
            "Edit",
            &json!({"path": "a.py", "old_string": "if z:", "new_string": "if w:"}),
            &d,
        );
        assert_eq!(absent.error.as_deref(), Some("Edit: old_string not found in file."));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_edit_to_a_crlf_file_writes_its_new_lines_with_crlf() {
        let d = tmp("editcrlf");
        let exact = d.join("exact.txt");
        std::fs::write(&exact, "one\r\ntwo\r\nthree\r\n").unwrap();
        let edited = run("Edit", &json!({"path": "exact.txt", "old_string": "two", "new_string": "two\nand a half"}), &d);
        assert!(edited.success, "{:?}", edited.error);
        let loose = d.join("loose.txt");
        std::fs::write(&loose, "fn a() {\r\n    one();\r\n    two();\r\n}\r\n").unwrap();
        let fuzzy = run("Edit", &json!({"path": "loose.txt", "old_string": "one();\ntwo();", "new_string": "one();\nthree();\ntwo();"}), &d);
        assert!(fuzzy.success, "{:?}", fuzzy.error);
        let exact_now = std::fs::read_to_string(&exact).unwrap();
        let loose_now = std::fs::read_to_string(&loose).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(exact_now, "one\r\ntwo\r\nand a half\r\nthree\r\n", "an exact Edit wrote a bare LF into a CRLF file");
        assert_eq!(loose_now, "fn a() {\r\n    one();\r\n    three();\r\n    two();\r\n}\r\n", "a loose Edit wrote bare LFs into a CRLF file");
    }

    #[test]
    fn a_loose_match_in_two_places_is_refused_unless_every_one_is_asked_for() {
        let d = tmp("editfuzzytwo");
        let file = d.join("a.txt");
        std::fs::write(&file, "  a\n  b\nx\n\ta\n\tb\n").unwrap();
        let once = run("Edit", &json!({"path": "a.txt", "old_string": "a\nb", "new_string": "c"}), &d);
        assert!(!once.success, "an ambiguous loose match was applied");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "  a\n  b\nx\n\ta\n\tb\n");
        let all = run(
            "Edit",
            &json!({"path": "a.txt", "old_string": "a\nb", "new_string": "c", "replace_all": true}),
            &d,
        );
        assert!(all.success, "{:?}", all.error);
        assert_eq!(all.result["replacements_made"], json!(2));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "  c\nx\n\tc\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn fifty_files_twice(tag: &str) -> std::path::PathBuf {
        let d = tmp(tag);
        for side in ["a", "b"] {
            std::fs::create_dir_all(d.join(side)).unwrap();
            for n in 0..50 {
                std::fs::write(d.join(side).join(format!("f{n}.txt")), "NEEDLE\n").unwrap();
            }
        }
        d
    }

    fn with_the_turn_already_out_of_time<T>(work: impl FnOnce() -> T) -> T {
        let spent = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(5))
            .expect("an instant a moment ago");
        let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(spent));
        work()
    }

    #[test]
    fn the_walking_tools_stop_when_the_turn_time_has_run_out_and_say_so() {
        let d = fifty_files_twice("walkdeadline");
        let late = |tool: &str, args: Value| with_the_turn_already_out_of_time(|| run(tool, &args, &d));
        let grep = late("Grep", json!({"pattern": "NEEDLE", "path": "a"}));
        let glob = late("Glob", json!({"pattern": "**/*.txt"}));
        let tree = late("Tree", json!({"path": "."}));
        let diff = late("Diff", json!({"source": "a/", "target": "b/"}));
        for (tool, done) in [("Grep", &grep), ("Glob", &glob), ("Tree", &tree), ("Diff", &diff)] {
            assert!(!done.success, "{tool} started after its deadline");
            assert!(done.error.as_deref().is_some_and(|why| why.contains("before this call started") && why.contains("operator can increase the timeout")), "{tool}: {:?}", done.error);
            assert!(done.result.is_empty(), "{tool} claimed work after launch was refused: {:?}", done.result);
        }
        let (grep, glob, tree, diff) = with_the_turn_already_out_of_time(|| {
            let started = std::time::Instant::now();
            (
                super::grep(json!({"pattern": "NEEDLE", "path": "a"}).as_object().unwrap(), &d, started),
                super::glob(json!({"pattern": "**/*.txt"}).as_object().unwrap(), &d, started),
                super::super::inspect::tree(json!({"path": "."}).as_object().unwrap(), &d).unwrap(),
                super::super::inspect::diff(json!({"source": "a/", "target": "b/"}).as_object().unwrap(), &d, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap(),
            )
        });
        let _ = std::fs::remove_dir_all(&d);
        assert!(grep.success && glob.success);
        for (tool, result) in [("Grep", &grep.result), ("Glob", &glob.result), ("Tree", &tree), ("Diff", &diff)] {
            assert_eq!(result["stopped_when_the_turn_ran_out_of_time"], json!(true), "{tool}: {result:?}");
        }
        assert_eq!(grep.result["truncated"], json!(true), "{:?}", grep.result);
        assert_eq!(diff["is_identical"], json!(false), "a compare the turn cut short was reported identical: {diff:?}");
    }

    #[test]
    fn control_the_walking_tools_finish_with_time_left() {
        let d = fifty_files_twice("walkintime");
        let grep = run("Grep", &json!({"pattern": "NEEDLE", "path": "a"}), &d);
        let glob = run("Glob", &json!({"pattern": "**/*.txt"}), &d);
        let diff = run("Diff", &json!({"source": "a/", "target": "b/"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(grep.result["total_matches"], json!(50), "{:?}", grep.result);
        assert_eq!(glob.result["total_files"], json!(100), "{:?}", glob.result);
        assert_eq!(diff.result["is_identical"], json!(true), "{:?}", diff.result);
        for done in [&grep, &glob, &diff] {
            assert!(done.result.get("stopped_when_the_turn_ran_out_of_time").is_none(), "{:?}", done.result);
        }
    }

    #[test]
    fn tree_counts_the_files_it_does_not_list_and_names_what_lay_below_the_depth() {
        let d = tmp("treecounts");
        std::fs::create_dir_all(d.join("one/two/three")).unwrap();
        std::fs::write(d.join("top.txt"), "12345").unwrap();
        std::fs::write(d.join("one/in_one.txt"), "123").unwrap();
        std::fs::write(d.join("one/two/three/deep.txt"), "1").unwrap();
        let unlisted = run("Tree", &json!({"path": ".", "include_files": false, "depth": 2}), &d);
        let listed = run("Tree", &json!({"path": ".", "include_files": true, "depth": 2}), &d);
        let whole = run("Tree", &json!({"path": ".", "include_files": true, "depth": 10}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(unlisted.result["total_files"], json!(2), "files left off the listing were not counted: {:?}", unlisted.result);
        assert_eq!(unlisted.result["total_size"], json!(8), "{:?}", unlisted.result);
        assert_eq!(listed.result["total_files"], unlisted.result["total_files"], "{:?}", listed.result);
        assert_eq!(listed.result["directories_below_the_depth_not_opened"], json!(1), "{:?}", listed.result);
        assert_eq!(whole.result["total_files"], json!(3), "control: {:?}", whole.result);
        assert!(whole.result.get("directories_below_the_depth_not_opened").is_none(), "control: {:?}", whole.result);
    }

    #[test]
    fn grep_names_a_file_too_large_to_search_and_searches_the_rest() {
        let d = tmp("greplarge");
        std::fs::write(d.join("small.txt"), "NEEDLE here\n").unwrap();
        let large = std::fs::File::create(d.join("large.txt")).unwrap();
        large.set_len(GREP_FILE_CAP_BYTES + 1).unwrap();
        let o = run("Grep", &json!({"pattern": "NEEDLE", "path": "."}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert!(o.success, "{:?}", o.error);
        assert_eq!(o.result["files_too_large_to_search"], json!(["large.txt"]), "{:?}", o.result);
        assert_eq!(o.result["total_matches"], json!(1), "control: the small file was not searched: {:?}", o.result);
    }

    #[test]
    fn a_line_that_is_not_utf8_is_flagged_and_a_clean_file_is_not() {
        let d = tmp("notutf8");
        let latin = d.join("latin1.txt");
        std::fs::write(&latin, b"caf\xe9 au lait\n").unwrap();
        let clean = d.join("clean.txt");
        std::fs::write(&clean, "caf\u{e9} au lait\n").unwrap();
        let flagged = lines_in(std::fs::File::open(&latin).unwrap(), &(0..usize::MAX)).unwrap().not_utf8;
        let control = lines_in(std::fs::File::open(&clean).unwrap(), &(0..usize::MAX)).unwrap().not_utf8;
        let _ = std::fs::remove_dir_all(&d);
        assert!(flagged, "a Latin-1 line was handed over as if it were text");
        assert!(!control, "the control: a UTF-8 file was flagged");
    }

    #[test]
    fn lines_read_one_at_a_time_are_the_lines_of_the_whole_text() {
        let texts: [&[u8]; 9] = [
            b"",
            b"one",
            b"one\n",
            b"one\r\ntwo\r\n",
            b"one\rstill one\ntwo\r",
            b"\n\n\n",
            b"caf\xc3\xa9\n\xff\xfe broken\nlast",
            b"trailing cr\r",
            b"a\r\r\nb",
        ];
        for bytes in texts {
            let whole = String::from_utf8_lossy(bytes);
            let expected: Vec<&str> = whole.lines().collect();
            let d = tmp("linesin");
            let path = d.join("text");
            std::fs::write(&path, bytes).unwrap();
            let read = lines_in(std::fs::File::open(&path).unwrap(), &(0..usize::MAX)).unwrap();
            assert_eq!(read.kept, expected, "{bytes:?}");
            assert_eq!(read.total, expected.len(), "{bytes:?}");
            assert_eq!(read.bytes, bytes.len() as u64, "{bytes:?}");
            let window = lines_in(std::fs::File::open(&path).unwrap(), &(1..2)).unwrap();
            assert_eq!(window.kept, expected.iter().skip(1).take(1).copied().collect::<Vec<_>>(), "{bytes:?}");
            assert_eq!(window.total, expected.len(), "{bytes:?}");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_call_waiting_for_a_slot_gives_up_when_the_turn_time_runs_out() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let full = ToolSlots {
                limit: std::sync::atomic::AtomicUsize::new(1),
                running: std::sync::Mutex::new(1),
                freed: std::sync::Condvar::new(),
            };
            let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(
                std::time::Instant::now() + std::time::Duration::from_millis(300),
            ));
            let _ = tx.send(a_slot_unless_told_to_stop(&full).map(std::mem::forget));
        });
        let waited = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a call waiting on a full pool was still waiting 5s into a turn given 300ms");
        let why = waited.expect_err("a call got a slot from a full pool");
        assert!(why.contains("turn's --timeout or timeout_sec ran out"), "{why}");
    }

    #[test]
    fn a_call_waiting_for_a_slot_with_no_turn_time_gives_up_at_its_own_bound_and_says_so() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let full = ToolSlots {
                limit: std::sync::atomic::AtomicUsize::new(1),
                running: std::sync::Mutex::new(1),
                freed: std::sync::Condvar::new(),
            };
            assert!(crate::sandbox::kill::turn_deadline_of_this_thread().is_none(), "the control: this thread carries a turn deadline, so the bound below is not the only one");
            let _ = tx.send(a_slot_within(&full, std::time::Duration::from_millis(300)).map(std::mem::forget));
        });
        let waited = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a call waiting on a full pool with no turn deadline was still waiting 5s past a 300ms bound");
        let why = waited.expect_err("a call got a slot from a full pool");
        assert!(why.contains("waited 10 minutes for a tool slot") && why.contains("never ran") && why.contains("Call it again"), "{why}");
        assert_eq!(TOOL_SLOT_WAIT_AT_MOST, std::time::Duration::from_secs(600), "the refusal names 10 minutes and the bound is something else");
    }

    #[test]
    fn a_process_control_waiting_for_the_control_slot_gives_up_at_its_own_bound_and_says_so() {
        let held = control_slot().expect("the control: the control slot was not free at the start");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(control_slot_within(std::time::Duration::from_millis(300)).map(std::mem::forget));
        });
        let waited = rx.recv_timeout(std::time::Duration::from_secs(5));
        drop(held);
        let why = waited
            .expect("a control waiting on a held control slot was still waiting 5 s past a 300 ms bound")
            .expect_err("a control got the slot while another held it");
        assert!(why.contains("waited 10 minutes for the control slot") && why.contains("never ran"), "{why}");
    }

    #[test]
    fn control_a_call_waiting_for_a_slot_takes_the_one_freed() {
        let pool = std::sync::Arc::new(ToolSlots {
            limit: std::sync::atomic::AtomicUsize::new(1),
            running: std::sync::Mutex::new(1),
            freed: std::sync::Condvar::new(),
        });
        let freeing = std::sync::Arc::clone(&pool);
        let freer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            *freeing.running.lock().unwrap() -= 1;
            freeing.freed.notify_all();
        });
        let waited = {
            let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(
                std::time::Instant::now() + std::time::Duration::from_secs(30),
            ));
            a_slot_unless_told_to_stop(&pool)
        };
        freer.join().unwrap();
        let taken = waited.expect("a freed slot was not taken");
        std::mem::forget(taken);
        assert_eq!(*pool.running.lock().unwrap(), 1);
    }

    #[test]
    fn no_more_tools_run_at_once_than_the_daemon_allows() {
        limit_concurrent_tool_executions(2);
        let first = take_a_tool_slot();
        let second = take_a_tool_slot();
        let (tx, rx) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            let third = take_a_tool_slot();
            tx.send(third.waited_behind).unwrap();
            drop(third);
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(),
            "a third tool ran while two held the only slots"
        );
        drop(first);
        assert!(
            matches!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(Some((2, _)))),
            "a freed slot was never handed on, or the wait behind the limit of two went unrecorded"
        );
        waiting.join().unwrap();
        drop(second);
        limit_concurrent_tool_executions(usize::MAX);
    }

    #[test]
    fn grep_reports_file_line_and_content() {
        let d = tmp("grep");
        std::fs::write(d.join("a.txt"), "alpha\nbeta\ngamma\n").unwrap();
        let o = run("Grep", &json!({"pattern": "^be"}), &d);
        assert!(o.success, "{:?}", o.error);
        assert_eq!(o.result["total_matches"], json!(1));
        assert_eq!(o.result["matches"][0]["line"], json!(2));
        assert_eq!(o.result["matches"][0]["content"], json!("beta"));
        assert!(o.result["matches"][0].get("before").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn grep_context_brings_the_lines_around_each_match() {
        let d = tmp("grepcontext");
        std::fs::write(d.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
        let o = run("Grep", &json!({"pattern": "^three$", "context": 1}), &d);
        assert_eq!(o.result["matches"][0]["before"], json!(["two"]));
        assert_eq!(o.result["matches"][0]["after"], json!(["four"]));
        let edge = run("Grep", &json!({"pattern": "^one$", "context": 3}), &d);
        assert_eq!(edge.result["matches"][0]["before"], json!([]));
        assert_eq!(edge.result["matches"][0]["after"], json!(["two", "three", "four"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn grep_and_glob_say_which_directories_they_did_not_look_in() {
        let d = tmp("grepskips");
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target/built.rs"), "needle\n").unwrap();
        std::fs::write(d.join("src.rs"), "hay\n").unwrap();
        let grep = run("Grep", &json!({"pattern": "needle"}), &d);
        assert_eq!(grep.result["total_matches"], json!(0));
        assert_eq!(grep.result["skipped_directories"], json!(["target"]));
        let glob = run("Glob", &json!({"pattern": "**/*.rs"}), &d);
        assert_eq!(glob.result["skipped_directories"], json!(["target"]));
        let quiet = tmp("grepnoskips");
        std::fs::write(quiet.join("a.rs"), "hay\n").unwrap();
        let none = run("Grep", &json!({"pattern": "needle"}), &quiet);
        assert!(none.result.get("skipped_directories").is_none(), "{:?}", none.result);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&quiet);
    }

    #[test]
    fn grep_and_glob_name_what_they_could_not_search_rather_than_leave_it_out() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("unsearched");
        std::fs::write(d.join("latin.txt"), b"caf\xe9 needle\n").unwrap();
        std::fs::write(d.join("plain.txt"), "needle\n").unwrap();
        let mut deep = d.clone();
        for level in 0..30 {
            deep = deep.join(format!("d{level}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("low.txt"), "needle\n").unwrap();
        std::fs::create_dir_all(d.join("sealed")).unwrap();
        std::fs::write(d.join("sealed/inside.txt"), "needle\n").unwrap();
        std::fs::set_permissions(d.join("sealed"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read_dir(d.join("sealed")).is_ok();

        let grep = run("Grep", &json!({"pattern": "needle", "target": "files"}), &d);
        let glob = run("Glob", &json!({"pattern": "**/*.txt"}), &d);
        std::fs::set_permissions(d.join("sealed"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&d);

        assert_eq!(
            grep.result.get("files_not_searched_not_utf8").cloned().unwrap_or_default(),
            json!(["latin.txt"]),
            "a file that is not UTF-8 was left out of Grep without a word: {:?}",
            grep.result
        );
        for (tool, result) in [("Grep", &grep.result), ("Glob", &glob.result)] {
            let below = result.get("directories_below_the_depth_limit").cloned().unwrap_or_default().to_string();
            assert!(
                below.contains("d0/d1/d2"),
                "{tool} left out a directory below its depth limit without a word: {result:?}"
            );
        }
        if readable_anyway {
            crate::enforcement::stood_down(
                "a directory this account may not list",
                Some("this account listed a mode-000 directory, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        for (tool, result) in [("Grep", &grep.result), ("Glob", &glob.result)] {
            assert!(
                result.get("directories_that_could_not_be_read").cloned().unwrap_or_default().to_string().contains("sealed"),
                "{tool} left out a directory it could not read without a word: {result:?}"
            );
        }
    }

    #[test]
    fn a_sandboxed_continue_of_a_conflicted_rebase_names_the_read_only_operation_state() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).expect("fixture free space cannot be measured") < 10_500_000_000 {
            crate::enforcement::stood_down("the Git operation state notice", Some("scratch has less than 10.5 GB free"), "this row after the operator frees scratch space");
            return;
        }
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("the Git operation state notice", crate::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let git = |d: &std::path::Path, args: &[&str]| std::process::Command::new("git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "core.editor=true", "-c", "init.defaultBranch=base"]).args(args).current_dir(d).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
        let repository = |tag: &str, conflicting: bool| {
            let d = tmp(tag);
            git(&d, &["init", "-q"]);
            std::fs::write(d.join("notes"), "first\n").unwrap();
            git(&d, &["add", "notes"]);
            git(&d, &["commit", "-qm", "first"]);
            git(&d, &["checkout", "-qb", "topic"]);
            std::fs::write(d.join("notes"), "topic\n").unwrap();
            git(&d, &["commit", "-qam", "topic"]);
            git(&d, &["checkout", "-q", "base"]);
            std::fs::write(d.join(if conflicting { "notes" } else { "other" }), "base\n").unwrap();
            git(&d, &["add", "."]);
            git(&d, &["commit", "-qm", "base"]);
            git(&d, &["checkout", "-q", "topic"]);
            d
        };
        let continued = "git -c user.name=fixture -c user.email=fixture@example.invalid -c core.editor=true rebase --continue";
        let conflicted = repository("rebase-conflicted", true);
        let stopped = git(&conflicted, &["rebase", "base"]);
        let stopped_mid_rebase = !stopped.status.success() && conflicted.join(".git/rebase-merge").is_dir();
        std::fs::write(conflicted.join("notes"), "resolved\n").unwrap();
        git(&conflicted, &["add", "notes"]);
        let held = run("Bash", &json!({"command": continued}), &conflicted);
        let clean = repository("rebase-clean", false);
        let rebased = run("Bash", &json!({"command": "git -c user.name=fixture -c user.email=fixture@example.invalid rebase base"}), &clean);
        let still_mid_rebase = conflicted.join(".git/rebase-merge").is_dir();
        let _ = std::fs::remove_dir_all(&conflicted);
        let _ = std::fs::remove_dir_all(&clean);
        let stderr = |outcome: &Outcome| outcome.result.get("stderr").and_then(Value::as_str).unwrap_or_default().to_string();
        assert!(stopped_mid_rebase, "the control failed: the fixture rebase did not stop on its conflict: {}", String::from_utf8_lossy(&stopped.stderr));
        assert_eq!(rebased.result.get("exit_code"), Some(&json!(0)), "the control failed: a rebase with no conflict did not finish in the sandbox: {}", stderr(&rebased));
        assert!(!stderr(&rebased).contains("Git operation state was held read-only"), "a rebase with no conflict was told its operation state was held: {}", stderr(&rebased));
        assert_ne!(held.result.get("exit_code"), Some(&json!(0)), "the control failed: the continue finished, so the operation state was not held read-only: {}", stderr(&held));
        assert!(still_mid_rebase, "the control failed: the held continue moved the rebase on");
        eprintln!("measured a held rebase continue: {}", stderr(&held));
        assert!(stderr(&held).contains("Git operation state was held read-only for this call: .git/rebase-merge") && stderr(&held).contains("the operator can approve the continue"), "a continue that failed on the read-only rebase state named no fix: {}", stderr(&held));
    }

    #[test]
    fn the_operation_state_notice_names_what_was_held_and_who_lifts_it() {
        let project = tmp("operation-state-notice").canonicalize().unwrap();
        let held = [project.join(".git/rebase-merge"), project.join(".git/objects/info/commit-graphs")];
        let graph_only = [project.join(".git/objects/info/commit-graph"), project.join(".git/objects/info/commit-graphs")];
        let shallow = [project.join(".git/shallow")];
        let shallow_lock = git_operation_state_notice(&shallow, &project, &format!("error: could not commit '{}': Device or resource busy", crate::storage::lock::lock_name_of(".git/shallow")));
        let refused_rebase = "warning: unable to access '.git/rebase-merge/end': Read-only file system\nerror: could not remove '.git/rebase-merge'";
        let continued = git_operation_state_notice(&held, &project, refused_rebase);
        let from_a_subdirectory = git_operation_state_notice(&held, &project, &format!("error: could not remove '{}'", project.join(".git/rebase-merge").display()));
        let grep_found_nothing = git_operation_state_notice(&held, &project, "");
        let a_test_failed = git_operation_state_notice(&held, &project, "test failed: cannot write /usr/share/x: Read-only file system");
        let graph_refused = git_operation_state_notice(&graph_only, &project, "fatal: unable to create '.git/objects/info/commit-graphs/tmp_graph_x': Read-only file system");
        let nothing = git_operation_state_notice(&[], &project, refused_rebase);
        let _ = std::fs::remove_dir_all(&project);
        assert_eq!(nothing, None, "the control failed: a call that held nothing was told something was held");
        assert_eq!(grep_found_nothing, None, "a search that found nothing during a rebase was told the rebase state was held");
        assert_eq!(a_test_failed, None, "a failure that refused a write elsewhere during a rebase was told the rebase state was held");
        let continued = continued.unwrap_or_default();
        assert!(continued.contains("held read-only for this call: .git/rebase-merge.") && continued.contains("Only a call the operator approves") && continued.contains("read the todo for `exec` lines"), "a failure writing the rebase state named nothing held or no fix: {continued}");
        assert!(!continued.contains("commit-graphs"), "a refused rebase write also named a commit graph the failure never touched: {continued}");
        assert!(from_a_subdirectory.unwrap_or_default().contains(".git/rebase-merge"), "a refusal printed with the absolute path did not name the rebase state");
        let graph_refused = graph_refused.unwrap_or_default();
        assert!(graph_refused.contains("for this call: .git/objects/info/commit-graphs. "), "a refused write to the commit-graph chain did not name it alone, or also named the single commit-graph file it never touched: {graph_refused}");
        assert!(shallow_lock.unwrap_or_default().contains("for this call: .git/shallow. "), "a refused write to the shallow lock did not name the held shallow file");
    }

    #[test]
    fn glob_lists_the_newest_file_first() {
        let d = tmp("globnewest");
        let now = std::time::SystemTime::now();
        for (name, age) in [("a_old.rs", 300), ("b_new.rs", 0), ("c_mid.rs", 100)] {
            let path = d.join(name);
            std::fs::write(&path, "").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(now - std::time::Duration::from_secs(age))
                .unwrap();
        }
        let o = run("Glob", &json!({"pattern": "*.rs"}), &d);
        assert_eq!(o.result["files"], json!(["b_new.rs", "c_mid.rs", "a_old.rs"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_shell_whose_asked_timeout_was_clamped_to_the_ceiling_and_then_ran_out_names_the_ceiling() {
        let d = tmp("ceilingclamp");
        let _configured = crate::config::held::hold_for_this_session(&d, crate::config::from_str_for_test("[limits]\ntool_wall_time_max_secs = 1\n"));
        let clamped = run("Bash", &json!({"command": "sleep 30", "timeout": 30}), &d);
        let own = run("Bash", &json!({"command": "sleep 30", "timeout": 1}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(clamped.error.as_deref(), Some(crate::sandbox::kill::past_the_operators_ceiling(std::time::Duration::from_secs(1)).as_str()), "{:?}", clamped.error);
        assert_eq!(clamped.result.get("timeout_asked_secs"), Some(&json!(30)));
        assert_eq!(clamped.result.get("timeout_used_secs"), Some(&json!(1)));
        assert_eq!(clamped.result.get("exit_code"), Some(&json!(124)));
        assert_eq!(own.error.as_deref(), Some(crate::sandbox::kill::TOOL_TIMEOUT_ERROR), "a timeout the model chose itself, at the ceiling, is still its own: {:?}", own.error);
    }

    #[test]
    fn a_bash_command_runs_with_messages_in_english_so_the_socket_note_can_read_them() {
        let d = tmp("englishmessages");
        let ran = run("Bash", &json!({"command": "printf '%s' \"$LC_ALL\""}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(ran.result.get("stdout"), Some(&json!("C")), "the Bash tool runs in the operator's locale, so a translated permission error is never matched: {:?}", ran.result);
    }

    #[test]
    fn a_host_with_no_bash_on_its_path_is_told_which_shell_is_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("nobash");
        let installed = ["/usr/bin/bash", "/bin/bash"].into_iter().find(|path| std::path::Path::new(path).is_file()).expect("this host has a bash to link");
        for (place, bash) in [("only-sh", None), ("with-bash", Some(installed))] {
            std::fs::create_dir_all(d.join(place)).unwrap();
            std::os::unix::fs::symlink("/bin/sh", d.join(place).join("sh")).unwrap();
            if let Some(bash) = bash {
                std::os::unix::fs::symlink(bash, d.join(place).join("bash")).unwrap();
            }
        }
        std::fs::create_dir_all(d.join("not-runnable")).unwrap();
        std::fs::write(d.join("not-runnable/bash"), "").unwrap();
        std::fs::set_permissions(d.join("not-runnable/bash"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let only_sh = super::the_shell_is_missing(Some(d.join("only-sh").as_os_str()));
        let with_bash = super::the_shell_is_missing(Some(d.join("with-bash").as_os_str()));
        let not_runnable = super::the_shell_is_missing(Some(d.join("not-runnable").as_os_str()));
        let no_path = super::the_shell_is_missing(None);
        let _ = std::fs::remove_dir_all(&d);
        assert!(only_sh.is_some_and(|said| said.contains("executable bash candidate") && said.contains("permissions")), "{only_sh:?}");
        assert_eq!(with_bash, None, "the control failed: a PATH holding bash was called shell-less");
        assert!(not_runnable.is_some(), "a bash this account cannot run was taken as installed");
        assert!(no_path.is_some(), "an empty PATH was taken as holding bash");
    }

    #[test]
    fn a_bash_timeout_held_to_the_ceiling_says_so_and_one_within_it_says_nothing() {
        let d = tmp("bashtimeout");
        let _configured = crate::config::held::hold_for_this_session(&d, crate::config::from_str_for_test("[limits]\ntool_wall_time_max_secs = 600\n"));
        let held = run("Bash", &json!({"command": "echo hi", "timeout": 86400}), &d);
        let within = run("Bash", &json!({"command": "echo hi", "timeout": 5}), &d);
        let _ = std::fs::remove_dir_all(&d);
        let ceiling = crate::sandbox::kill::DAEMON_MAX_TOOL_WALL_TIME.as_secs();
        assert_eq!(
            held.result.get("timeout_used_secs"),
            Some(&json!(ceiling)),
            "a timeout lowered to the ceiling came back without a word: {:?}",
            held.result
        );
        assert_eq!(held.result.get("timeout_asked_secs"), Some(&json!(86400)));
        assert!(within.result.get("timeout_used_secs").is_none(), "{:?}", within.result);
    }

    #[test]
    fn a_grep_line_cut_short_is_said() {
        let d = tmp("grepcut");
        std::fs::create_dir_all(d.join("long")).unwrap();
        std::fs::create_dir_all(d.join("short")).unwrap();
        std::fs::write(d.join("long/long.txt"), format!("needle {}\n", "x".repeat(700))).unwrap();
        std::fs::write(d.join("short/short.txt"), "needle\n").unwrap();
        let cut = run("Grep", &json!({"pattern": "needle", "path": "long"}), &d);
        let whole = run("Grep", &json!({"pattern": "needle", "path": "short"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(cut.result.get("lines_cut_to_chars"), Some(&json!(500)), "{:?}", cut.result);
        assert!(whole.result.get("lines_cut_to_chars").is_none(), "{:?}", whole.result);
    }

    #[test]
    fn a_grep_window_never_ends_inside_a_flag_and_says_it_was_cut() {
        let d = tmp("grepflag");
        let flags = "\u{1F1FA}\u{1F1F8}".repeat(5);
        std::fs::write(d.join("wide.txt"), format!("{}needle_here{}{flags}{}\n", "x".repeat(900), "y".repeat(383), "z".repeat(100))).unwrap();
        let o = run("Grep", &json!({"pattern": "needle_here", "path": "wide.txt"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        let shown = o.result["matches"][0]["content"].as_str().unwrap_or_default().to_string();
        assert!(shown.contains("needle_here") && shown.contains('\u{1F1FA}'), "the control failed: the window does not reach the flags: {shown:?}");
        let halves = shown.chars().filter(|c| ('\u{1F1E6}'..='\u{1F1FF}').contains(c)).count();
        assert_eq!(halves % 2, 0, "the window ends inside a flag: {shown:?}");
        assert!(shown.ends_with("..."), "a window cut on the right is not marked: {shown:?}");
    }

    #[test]
    fn a_match_past_the_cut_of_a_long_line_is_still_shown() {
        let d = tmp("grepfar");
        std::fs::write(d.join("min.js"), format!("{}needle_here{}\n", "x".repeat(900), "y".repeat(900))).unwrap();
        let o = run("Grep", &json!({"pattern": "needle_here", "path": "min.js"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        let shown = o.result["matches"][0]["content"].as_str().unwrap_or_default().to_string();
        assert!(shown.contains("needle_here"), "the shown line does not hold the match it was asked for: {shown:?}");
        assert!(shown.chars().count() <= 504, "the window grew past the cut: {}", shown.chars().count());
        assert_eq!(o.result.get("lines_cut_to_chars"), Some(&json!(500)));
    }

    #[test]
    fn grep_given_one_file_as_its_path_searches_that_file() {
        let d = tmp("grepone");
        std::fs::write(d.join("one.txt"), "hay\nneedle\n").unwrap();
        let o = run("Grep", &json!({"pattern": "needle", "path": "one.txt"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(o.result["total_matches"], json!(1), "a file named as Grep's path was not searched: {:?}", o.result);
        assert_eq!(o.result["matches"][0]["file"], json!("one.txt"), "{:?}", o.result);
        assert!(o.result.get("directories_that_could_not_be_read").is_none(), "{:?}", o.result);
    }

    #[test]
    fn greps_file_list_and_its_truncated_flag_agree() {
        let d = tmp("grepfilescap");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(d.join(name), "needle\nneedle\nneedle\n").unwrap();
        }
        let capped = run("Grep", &json!({"pattern": "needle", "target": "files", "limit": 2}), &d);
        let whole = run("Grep", &json!({"pattern": "needle", "target": "files", "limit": 5}), &d);
        let _ = std::fs::remove_dir_all(&d);
        let listed = |o: &Outcome| o.result["matches"].as_array().map(Vec::len).unwrap_or(0);
        assert_eq!(listed(&capped), 2, "`limit` did not cap the file list: {:?}", capped.result);
        assert_eq!(capped.result["truncated"], json!(true), "{:?}", capped.result);
        assert_eq!(listed(&whole), 3, "{:?}", whole.result);
        assert_eq!(
            whole.result["truncated"],
            json!(false),
            "a complete file list is called truncated because the line count passed `limit`: {:?}",
            whole.result
        );
    }

    #[test]
    fn a_quality_the_converter_does_not_read_is_said() {
        let d = tmp("convertquality");
        std::fs::write(d.join("table.csv"), "a,b\n1,2\n").unwrap();
        let o = run("Convert", &json!({"source": "table.csv", "target_format": "json", "quality": "high"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert!(o.success, "the fixture: {:?}", o.result);
        assert_eq!(o.result.get("quality_not_used"), Some(&json!(true)), "{:?}", o.result);
    }

    #[test]
    fn a_session_tool_called_with_no_session_refuses_by_name_and_touches_nothing() {
        let d = tmp("nosession");
        let cases = [
            ("Canary", json!({"action": "list"}), "Canary: no session context"),
            ("Snapshot", json!({"action": "capture", "name": "before"}), "Snapshot: no session context"),
            ("Retrieve", json!({"seq": 1}), "Retrieve: this tool reads the session event log"),
            ("AskUser", json!({"question": "go on?"}), "AskUser: this tool needs an operator at a terminal"),
            ("Report", json!({"metric": "rows", "value": 3}), "Report: no session context"),
            ("SendMessage", json!({"recipient": "scout", "message_type": "status", "content": "hi"}), "SendMessage: no session context"),
            ("Todo", json!({"action": "read"}), "Todo: no session context"),
            ("memory", json!({"action": "list"}), "memory: no session context"),
        ];
        let mut said = Vec::new();
        for (tool, args, expected) in &cases {
            let o = run(tool, args, &d);
            said.push((tool.to_string(), o.success, o.error.clone().unwrap_or_default(), expected.to_string()));
        }
        let left: Vec<String> = std::fs::read_dir(&d)
            .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(&d);
        for (tool, success, error, expected) in &said {
            assert!(!success, "{tool} ran with no session to hold what it records");
            assert!(
                error.contains(expected.as_str()) && error.contains("inside"),
                "{tool} refused without saying it needs a session: {error}"
            );
        }
        assert!(left.is_empty(), "a refused call left something in the project: {left:?}");
    }

    #[test]
    fn grep_target_files_returns_paths_not_lines() {
        let d = tmp("grepf");
        std::fs::write(d.join("a.txt"), "needle\n").unwrap();
        std::fs::write(d.join("b.txt"), "nothing\n").unwrap();
        let o = run("Grep", &json!({"pattern": "needle", "target": "files"}), &d);
        let files: Vec<String> = serde_json::from_value(o.result["matches"].clone()).unwrap();
        assert_eq!(files, vec!["a.txt".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bad_regex_is_an_error_not_a_panic() {
        let d = tmp("badre");
        let o = run("Grep", &json!({"pattern": "([unclosed"}), &d);
        assert!(!o.success);
        assert!(o.error.unwrap().contains("bad pattern"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bash_keeps_the_observed_exit_beside_a_process_limit_receipt() {
        let d = tmp("bash-process-limit");
        for code in [0, 7] {
            let args = json!({"command":format!("printf observed; exit {code}")}).as_object().unwrap().clone();
            let control = bash(&args, &d, std::time::Instant::now(), crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &Default::default(), None, false);
            crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit: crate::sandbox::cgroup::Limit::Pids, limit_value: "16".into(), current_value: "1".into() }));
            let measured = bash(&args, &d, std::time::Instant::now(), crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &Default::default(), None, false);
            crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
            assert_eq!(control.result["exit_code"], code);
            assert_eq!(measured.result["exit_code"], code, "the process-count observation lost the actual exit status");
            assert_eq!(measured.result["stdout"], control.result["stdout"]);
            assert_eq!(measured.success, control.success);
            assert_eq!(measured.limit_breach.unwrap().action_taken(), "process_creation_refused");
            assert!(measured.result["stderr"].as_str().unwrap().contains("process-count"));
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn bash_returns_stdout_stderr_and_exit_code() {
        let d = tmp("bash");
        let o = run(
            "Bash",
            &json!({"command": "echo hi; echo oops >&2; exit 3"}),
            &d,
        );
        assert!(o.success, "{:?}", o.error);
        assert!(o.result["stdout"].as_str().unwrap().contains("hi"));
        assert!(o.result["stderr"].as_str().unwrap().contains("oops"));
        assert_eq!(o.result["exit_code"], json!(3));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bash_runs_in_the_session_working_directory() {
        let d = tmp("bashcwd");
        std::fs::write(d.join("marker.txt"), "").unwrap();
        let o = run("Bash", &json!({"command": "ls"}), &d);
        assert!(o.result["stdout"].as_str().unwrap().contains("marker.txt"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hanging_command_is_killed_rather_than_hanging_the_session() {
        let d = tmp("bashto");
        let o = run("Bash", &json!({"command": "sleep 30", "timeout": 1}), &d);
        assert_eq!(o.result["exit_code"], json!(124), "{:?}", o.result);
        assert!(o.duration_ms < 10_000, "took {}ms", o.duration_ms);
        let stderr = o.result["stderr"].as_str().unwrap_or_default();
        assert!(stderr.contains("wall-time limit"), "{stderr}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_timed_out_command_is_a_failure_and_says_timeout() {
        let d = tmp("bashtofail");
        let o = run("Bash", &json!({"command": "sleep 30", "timeout": 1}), &d);
        assert!(
            !o.success,
            "a killed tool was reported as a successful call: {:?}",
            o.result
        );
        assert_eq!(
            o.error.as_deref(),
            Some(crate::sandbox::kill::TOOL_TIMEOUT_ERROR),
            "the error field does not carry the declared token"
        );
        assert_eq!(o.result["exit_code"], json!(124));
        assert!(
            o.result["stderr"]
                .as_str()
                .unwrap_or_default()
                .contains("wall-time limit"),
            "{:?}",
            o.result
        );
    }

    #[test]
    fn a_command_that_finishes_in_time_is_still_a_success() {
        let d = tmp("bashintime");
        let o = run("Bash", &json!({"command": "echo done", "timeout": 30}), &d);
        assert!(o.success, "{:?}", o.result);
        assert_eq!(o.error, None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_self_sent_sigsys_is_recorded_without_confirming_its_cause() {
        let d = tmp("self-sigsys");
        let out = run("Bash", &json!({"command": "kill -SYS $$"}), &d);
        let stderr = out.result["stderr"].as_str().unwrap_or_default().to_string();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(out.ended_by_sigsys, "the observed signal was lost");
        assert!(stderr.contains("SIGSYS") && stderr.contains("not confirmed"), "{stderr}");
    }

    #[test]
    fn a_bash_command_killed_by_the_syscall_filters_signal_says_so() {
        let d = tmp("bashsigsys");
        let o = run("Bash", &json!({"command": "kill -SYS $$; sleep 5"}), &d);
        let stderr = o.result["stderr"].as_str().unwrap_or_default();
        assert!(stderr.contains("seccomp filter"), "{:?}", o.result);
        assert!(stderr.contains("SIGSYS"), "{stderr}");
        assert!(
            o.operator_notes
                .iter()
                .any(|n| n.contains("seccomp filter")),
            "{:?}",
            o.operator_notes
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_sigsys_death_is_carried_structurally_out_of_the_tool_body() {
        let d = tmp("bashsigsysflag");
        let killed = run("Bash", &json!({"command": "kill -SYS $$; sleep 5"}), &d);
        assert!(
            killed.ended_by_sigsys,
            "the observed SIGSYS was lost: {:?}",
            killed.operator_notes
        );

        let failed = run("Bash", &json!({"command": "exit 3"}), &d);
        assert!(
            !failed.ended_by_sigsys,
            "an ordinary non-zero exit was reported as a syscall-filter kill"
        );

        let timed = run("Bash", &json!({"command": "sleep 30", "timeout": 1}), &d);
        assert!(
            !timed.ended_by_sigsys,
            "a wall-time kill was reported as a syscall-filter kill"
        );

        let faked = run("Bash", &json!({"command": "exit 159"}), &d);
        assert!(
            !faked.ended_by_sigsys,
            "exit code 159 was read as a signal death"
        );

        let _ = std::fs::remove_dir_all(&d);
    }

    fn which_python() -> Option<std::path::PathBuf> {
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("python3"))
                .find(|candidate| {
                    std::fs::metadata(candidate).is_ok_and(|held| {
                        held.is_file()
                            && std::os::unix::fs::PermissionsExt::mode(&held.permissions()) & 0o111
                                != 0
                    })
                })
        })
    }

    #[test]
    fn waiving_the_syscall_filter_lets_a_blacklisted_call_through() {
        let d = tmp("bashwaiver");
        let command = "python3 -c \"import ctypes; \
                       print('rc='+str(ctypes.CDLL(None).syscall(101,0,0,0,0)))\"";
        let args = json!({ "command": command, "timeout": 30 });

        let confined = run("Bash", &args, &d);
        let confined_out = confined.result["stdout"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !confined_out.contains("rc=") {
            let _ = std::fs::remove_dir_all(&d);
            assert!(
                which_python().is_none(),
                "the interpreter the probe needs is on this machine and the probe \
                 produced no result, so neither half of the waiver is measured: \
                 the blacklist returning a refusal rather than a kill, and the \
                 waiver removing the filter. What it printed: {confined_out:?}"
            );
            return;
        }
        assert!(
            !confined.ended_by_sigsys,
            "the blacklist killed the process; it must return EPERM"
        );
        assert!(
            confined_out.contains("rc=-1"),
            "a blacklisted ptrace was not refused under the filter: {confined_out:?}"
        );

        let waived = run_waived(
            "Bash",
            &args,
            &d,
            None,
            crate::sandbox::run::Waiver::SyscallFilter,
        );
        let waived_out = waived.result["stdout"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            waived_out.contains("rc=0"),
            "the waiver did not remove the filter: the same blacklisted call \
             still returned {waived_out:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_timed_out_bash_is_not_also_reported_as_killed_from_outside() {
        let d = tmp("bashtokill");
        let o = run("Bash", &json!({"command": "sleep 30", "timeout": 1}), &d);
        let stderr = o.result["stderr"].as_str().unwrap_or_default();
        assert!(stderr.contains("wall-time limit"), "{stderr}");
        assert!(
            !stderr.contains("terminated from outside"),
            "the deadline's own SIGKILL was reported as somebody else's: {stderr}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unimplemented_tool_says_so_by_name() {
        let d = tmp("unimpl");
        let o = run("CodeExec", &json!({"code": "1", "language": "python"}), &d);
        assert!(!o.success);
        assert!(o.error.unwrap().contains("no implementation in this build"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn arguments_are_validated_against_the_schema_before_anything_runs() {
        let d = tmp("validate");
        let o = run("Read", &json!({}), &d);
        assert!(!o.success);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_glob_star_stays_in_one_directory_and_classes_and_braces_are_globs() {
        assert!(matches_glob("*.rs", "main.rs"));
        assert!(!matches_glob("*.rs", "src/main.rs"), "`*` crossed a `/`");
        assert!(matches_glob("src/*.rs", "src/a.rs"));
        assert!(!matches_glob("src/*.rs", "src/a/b/c.rs"), "`*` crossed a `/`");
        assert!(matches_glob("src/**", "src/a/b/c.rs"));
        assert!(matches_glob("src/**/c.rs", "src/c.rs"));
        assert!(matches_glob("src/**/c.rs", "src/a/b/c.rs"));
        assert!(matches_glob("*.{ts,tsx}", "app.ts"));
        assert!(matches_glob("*.{ts,tsx}", "app.tsx"));
        assert!(!matches_glob("*.{ts,tsx}", "app.js"));
        assert!(matches_glob("**/*.{ts,tsx}", "web/ui/app.tsx"));
        assert!(matches_glob("[Mm]akefile", "Makefile"));
        assert!(matches_glob("[Mm]akefile", "makefile"));
        assert!(!matches_glob("[Mm]akefile", "Rakefile"));
        assert!(matches_glob("log[0-9].txt", "log7.txt"));
        assert!(!matches_glob("log[!0-9].txt", "log7.txt"));
        assert!(matches_glob("log[!0-9].txt", "logx.txt"));
        assert!(matches_glob("a[b.txt", "a[b.txt"), "an unclosed class is not taken as one");
        let told = crate::tools::schema::arg_note("Glob", "pattern").unwrap_or_default();
        assert!(
            told.contains("`**`") && told.contains("{ts,tsx}") && told.contains("[a-z]"),
            "the model is not told which glob syntax the tool reads: {told}"
        );
        assert!(crate::tools::schema::arg_note("Grep", "file_glob").is_some_and(|note| note.contains("file name")));
    }

    #[test]
    fn the_glob_tool_and_greps_file_glob_answer_by_those_rules() {
        let d = tmp("globrules");
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("top.rs"), "needle\n").unwrap();
        std::fs::write(d.join("src/deep/low.rs"), "needle\n").unwrap();
        std::fs::write(d.join("view.tsx"), "needle\n").unwrap();
        let listed = |pattern: &str| -> Vec<String> {
            let mut files: Vec<String> =
                serde_json::from_value(run("Glob", &json!({"pattern": pattern}), &d).result["files"].clone()).unwrap();
            files.sort();
            files
        };
        let top = listed("*.rs");
        let deep = listed("**/*.rs");
        let braced = listed("*.{ts,tsx}");
        let grepped = run("Grep", &json!({"pattern": "needle", "target": "files", "file_glob": "*.rs"}), &d);
        let mut grep_files: Vec<String> = serde_json::from_value(grepped.result["matches"].clone()).unwrap();
        grep_files.sort();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(top, vec!["top.rs".to_string()], "`*.rs` reached below the top directory");
        assert_eq!(deep, vec!["src/deep/low.rs".to_string(), "top.rs".to_string()]);
        assert_eq!(braced, vec!["view.tsx".to_string()], "a brace pattern found nothing");
        assert_eq!(
            grep_files,
            vec!["src/deep/low.rs".to_string(), "top.rs".to_string()],
            "Grep's `file_glob` names files by their name at any depth, as file filters do"
        );
    }

    #[test]
    fn a_glob_pattern_answers_in_bounded_time_or_is_refused_with_its_size() {
        let d = tmp("glob-bounds");
        let deep = d.join(vec!["a"; 22].join("/"));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("x.rs"), "needle\n").unwrap();
        for at in 0..200 {
            std::fs::write(d.join(format!("f{at}.txt")), "needle\n").unwrap();
        }
        let timed = |tool: &'static str, args: Value| {
            let root = d.clone();
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(move || {
                let started = std::time::Instant::now();
                let o = run(tool, &args, &root);
                let _ = sender.send((o.success, o.error.unwrap_or_default(), o.result, started.elapsed()));
            }).unwrap();
            receiver.recv_timeout(std::time::Duration::from_secs(30))
        };
        let mut failed = Vec::new();
        let args = |tool: &str, pattern: String| match tool {
            "Glob" => json!({"pattern": pattern}),
            _ => json!({"pattern": "needle", "target": "files", "file_glob": pattern}),
        };
        let mut shapes: Vec<(&str, &'static str, Value, bool)> = Vec::new();
        for (shape, pattern, answers) in [
            ("`**/` thirty times before a missing name, against a path 23 folders deep", format!("{}zz", "**/".repeat(30)), true),
            ("a ten-thousand-character run of `[`", "[".repeat(10_000), false),
            ("`**/` a hundred thousand times", "**/".repeat(100_000), false),
            ("`{a}` twenty thousand times", "{a}".repeat(20_000), false),
        ] {
            for tool in ["Glob", "Grep"] {
                shapes.push((shape, tool, args(tool, pattern.clone()), answers));
            }
        }
        for (shape, tool, args, answers) in shapes {
            let before = failed.len();
            match timed(tool, args) {
                Err(_) => failed.push(format!("{tool}, {shape}: still running after 30s")),
                Ok((success, error, result, took)) => {
                    eprintln!("{tool}, {shape}: {success} in {took:?}: {error}");
                    let found_nothing = result.get("files").or(result.get("matches")).and_then(Value::as_array).is_some_and(|found| found.is_empty());
                    let refused_with_its_size = !success && error.contains("the pattern") && (error.contains("bytes") || error.contains("groups"));
                    if answers && !(success && found_nothing) { failed.push(format!("{tool}, {shape}: no empty answer: {error} {result:?}")); }
                    if !answers && !refused_with_its_size { failed.push(format!("{tool}, {shape}: not refused with its size: {error}")); }
                    if took >= std::time::Duration::from_secs(2) { failed.push(format!("{tool}, {shape}: took {took:?}")); }
                }
            }
            failed[before..].iter().for_each(|failure| eprintln!("FAILED {failure}"));
        }
        let control = run("Glob", &json!({"pattern": "**/*.rs"}), &d);
        let _ = std::fs::remove_dir_all(&d);
        assert!(control.success && control.result["files"].to_string().contains("x.rs"), "the control failed: `**/*.rs` did not find a file 22 folders deep: {:?}", control.result);
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn glob_matching_handles_star_question_and_doublestar() {
        assert!(matches_glob("*.rs", "main.rs"));
        assert!(!matches_glob("*.rs", "main.py"));
        assert!(matches_glob("**/*.rs", "src/deep/main.rs"));
        assert!(matches_glob("**/*.rs", "main.rs"));
        assert!(matches_glob("m?in.rs", "main.rs"));
        assert!(!matches_glob("m?in.rs", "mn.rs"));
        assert!(matches_glob("*", "anything"));
    }
}

#[cfg(test)]
mod preflight_gate {
    use super::*;

    #[test]
    fn the_action_shaped_list_matches_the_schema() {
        let from_schema: Vec<&str> = super::super::NATIVE
            .iter()
            .filter(|t| {
                super::super::schema::schema(t.name)
                    .is_some_and(|s| s.args.iter().any(|a| a.name == "action"))
            })
            .map(|t| t.name)
            .collect();

        let mut listed = ACTION_SHAPED.to_vec();
        let mut found = from_schema.clone();
        listed.sort_unstable();
        found.sort_unstable();
        assert_eq!(
            listed, found,
            "ACTION_SHAPED is out of step with the schema. A tool that takes an \
             `action` enum requires different arguments per action, and JSON Schema \
             cannot say so — it needs preflight rules."
        );
    }

    #[test]
    fn every_implemented_action_tool_has_preflight_rules() {
        let missing: Vec<&str> = ACTION_SHAPED
            .iter()
            .copied()
            .filter(|t| is_implemented(t) && !has_preflight_rules(t))
            .collect();
        assert!(
            missing.is_empty(),
            "these tools were implemented without per-action preflight rules: {missing:?}\n\
             Add their rules to preflight() and list them in HAS_PREFLIGHT_RULES, or \
             the operator will be asked to approve calls that cannot succeed."
        );
    }

    #[test]
    fn no_tool_claims_rules_it_does_not_have() {
        for tool in HAS_PREFLIGHT_RULES {
            assert!(
                ACTION_SHAPED.contains(tool),
                "{tool} claims preflight rules but is not action-shaped"
            );
            assert!(
                preflight(tool, &json!({"action": "write"})).is_err()
                    || preflight(tool, &json!({"action": "read"})).is_err(),
                "{tool} is listed as having rules but rejects nothing"
            );
        }
    }
}

#[cfg(test)]
mod reporting_switch {
    #[test]
    fn reporting_off_refuses_the_report_tool_by_naming_the_key() {
        assert!(!crate::reporting::active(true, false));
        assert!(crate::reporting::active(true, true));
        assert!(
            !crate::reporting::active(false, true),
            "a project with no definition reports anyway"
        );
        let source = include_str!("exec.rs");
        let arm = source
            .split_once("\"Report\" => {")
            .and_then(|(_, rest)| rest.split_once("match super::report::run("))
            .map(|(before, _)| before)
            .expect("the Report arm");
        assert!(
            arm.contains("reporting::active("),
            "the Report tool runs without asking whether reporting is switched on, so \
             `reporting.enabled = false` records metrics anyway"
        );
        assert!(
            arm.contains("reporting.enabled"),
            "the refusal does not name the key that switches it back on"
        );
    }

    #[test]
    fn a_session_built_without_reading_the_key_reports() {
        let grants = crate::session::turn::Grants::default();
        assert!(
            grants.reporting_enabled.is_none(),
            "a default session carries a decision about reporting that nobody made"
        );
        assert!(
            crate::reporting::active(
                true,
                grants
                    .reporting_enabled
                    .unwrap_or(crate::reporting::DEFAULT_ENABLED)
            ),
            "a session built on a path that does not read the config reports nothing, \
             so the key switches itself off wherever it was never consulted"
        );
    }

    #[test]
    fn a_project_that_is_absent_is_still_answered_by_the_manifest_fault() {
        let source = include_str!("exec.rs");
        let arm = source
            .split_once("\"Report\" => {")
            .and_then(|(_, rest)| rest.split_once("match super::report::run("))
            .map(|(before, _)| before)
            .expect("the Report arm");
        assert!(
            arm.contains("session.project.is_some()"),
            "the switch refuses a session with no project definition by naming the \
             key, which is already set the way it asks for, and the fault that would \
             have named the missing manifest is never reached"
        );
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_file_line_is_refused_before_it_exceeds_the_byte_limit() {
        let started=std::time::Instant::now();
        let bytes=vec![b'x';64*1024*1024+1];
        let answer=lines_in(std::io::Cursor::new(bytes),&(0..1));
        eprintln!("peer file line: retained={} elapsed={:?}",answer.as_ref().map_or(0,|read|read.kept.iter().map(String::len).sum::<usize>()),started.elapsed());
        assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"Read accepted an unlimited line");
        assert_eq!(lines_in(std::io::Cursor::new(b"control\n"),&(0..1)).unwrap().kept,["control"]);
    }
    #[test]
    fn a_large_file_of_short_lines_still_answers_a_read() {
        let mut bytes=b"first\n".to_vec();
        bytes.extend(std::iter::repeat_n(b"0123456789abcde\n".as_slice(),4*1024*1024+1).flatten());
        assert!(bytes.len() as u64>MAX_TOOL_FILE_BYTES);
        let read=lines_in(std::io::Cursor::new(bytes),&(0..1)).expect("a file past 64 MiB of ordinary lines was refused, so Read cannot show the first lines of a large log");
        assert_eq!(read.kept,["first"]);
        assert_eq!(read.total,4*1024*1024+2);
    }
    #[test]
    fn a_peer_file_edit_is_refused_before_it_exceeds_the_byte_limit() {
        let root=crate::storage::scratch::root().join(format!("peer-edit-{}-{:?}",std::process::id(),std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();let path=root.join("large.txt");
        let file=std::fs::File::create(&path).unwrap();file.set_len(64*1024*1024+1).unwrap();drop(file);
        let started=std::time::Instant::now();let answer=checked_text(&path);
        eprintln!("peer Edit source: returned={} elapsed={:?}",answer.as_ref().map_or(0,String::len),started.elapsed());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"Edit accepted an unlimited source file");
    }
    #[test]
    fn a_peer_fifo_is_refused_without_waiting_for_a_writer() {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let root=crate::storage::scratch::root().join(format!("peer-fifo-{}-{:?}",std::process::id(),std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();let path=root.join("waiting");
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let (tx,rx)=std::sync::mpsc::channel();let copy=path.clone();
        let worker=std::thread::spawn(move || {tx.send(checked_text(&copy)).unwrap();});
        let started=std::time::Instant::now();let early=rx.recv_timeout(std::time::Duration::from_millis(300));
        let completed_early=early.is_ok();
        if !completed_early {
            if let Ok(mut writer)=std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&path) {writer.write_all(b"rescue\n").unwrap();}
            let _=rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        }
        worker.join().unwrap();std::fs::remove_dir_all(&root).unwrap();
        eprintln!("peer FIFO: answered_without_writer={completed_early} elapsed={:?}",started.elapsed());
        assert!(completed_early,"peer FIFO held the file reader until a writer arrived");
        assert!(matches!(early,Ok(Err(_))),"a non-regular source must be refused");
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::check;

    #[test]
    fn write_refuses_a_fifo_before_hashing_for_undo() {
        check(b"original", |path| {
            let args = json!({"path": path, "content": "replacement"});
            let outcome = write(args.as_object().unwrap(), path.parent().unwrap(), std::time::Instant::now());
            if outcome.success {
                assert_eq!(std::fs::read(path).unwrap(), b"replacement");
                Ok(())
            } else {
                Err(outcome.error.expect("a refused write explains why"))
            }
        });
    }

}

#[cfg(test)]
mod stopped_watch_tests {
    use super::*;

    #[test]
    fn the_stop_tool_boundary_settles_its_job_canary_before_returning() {
        let session = format!("s_stop_watch_{}_{:?}", std::process::id(), std::thread::current().id());
        let root = crate::storage::scratch::root().join(&session);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _cleanup = crate::sandbox::kill::session_processes_scoped(&session);
        let egress = crate::security::egress::Allowlist::default();
        let job = super::super::process::spawn("exec sleep 30", &root, crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() }, &egress).unwrap();
        let value = json!({"canary_id":"c_stop","name":"work","session":session,"target_type":"job","target":job,"project":root,"interval_sec":5,"status":"active","created_at":"","created_unix":1});
        let canary = super::super::canary::state::Canary::from_value(&value).unwrap();
        super::super::canary::state::save(&layout, crate::storage::perms::Policy::default(), &canary).unwrap();
        let context = SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false,
            canary_control: None, layout: &layout, project_path: root.to_str().unwrap(), session_id: &session,
            call_id: "stop", policy: crate::storage::perms::Policy::default(), agent: None, seq: 0, project: None,
            reporting_enabled: false, queue_limits: Default::default(), egress: &egress, sandbox: false,
            granted_paths: Vec::new(), message_approval: None,
        };
        let ran = run_with("Process", &json!({"action":"kill","session_id":job}), &root, Some(&context));
        assert!(ran.success, "{:?}", ran.error);
        let after = super::super::canary::state::load(&layout, "c_stop").unwrap();
        assert_eq!(after.status, super::super::canary::state::COMPLETE);
        assert_eq!(after.final_metrics["alive"], false);
        assert_eq!(after.pending[0]["type"], "canary_complete");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod model_reason_notice_tests {
    #[test]
    fn an_ordinary_stop_reason_is_kept_without_an_internal_operator_notice() {
        let session = format!("s_reason_{}_{:?}", std::process::id(), std::thread::current().id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _cleanup = crate::sandbox::kill::session_processes_scoped(&session);
        let cwd = std::path::Path::new(".");
        let job = crate::tools::process::spawn("exec sleep 30", cwd, crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() }, &crate::security::egress::Allowlist::default()).unwrap();
        let ran = super::run("Process", &serde_json::json!({"action":"kill","session_id":job,"reason":"work ended"}), cwd);
        assert!(ran.success, "{:?}", ran.error);
        assert_eq!(ran.result["model_reason"], "work ended");
        assert!(ran.operator_notes.is_empty(), "{:?}", ran.operator_notes);
    }
}

#[cfg(test)]
mod disk_statement_guards {
    #[test]
    fn a_native_write_keeps_the_free_disk_reserve() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let measured = std::time::Instant::now();
        let root = crate::storage::scratch::root().join(format!("native-write-reserve-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let scratch = Scratch(root.clone());
        let mib: u64 = 1024 * 1024;
        let reserve_mb = 4096;
        let free = reserve_mb * mib + 3 * mib / 2;
        let (held_root, written_before) = (root.clone(), crate::sandbox::disk::bytes_under(&root));
        let injected = crate::sandbox::disk::free_space_for_this_thread(move |path| path.starts_with(&held_root).then(|| free.saturating_sub(crate::sandbox::disk::bytes_under(&held_root).saturating_sub(written_before))));
        let config = crate::config::from_str_for_test(&format!("sandbox=false\n[limits]\nfree_disk_reserve_mb={reserve_mb}\nfree_disk_reserve_inodes=0\n"));
        let held = crate::config::held::hold_for_this_session(&root, config);
        let refused = super::run("Write", &serde_json::json!({"path":"too-large","content":"x".repeat(2 * mib as usize)}), &root);
        assert!(!refused.success, "a native Write spent the configured disk reserve: {refused:?}");
        let why = refused.error.as_deref().unwrap_or_default();
        assert!(why.contains("Disk reserve") && why.contains("limits.free_disk_reserve_mb") && why.contains("operator"), "{why}");
        assert!(!root.join("too-large").exists(), "a refused native write published its target");
        let control = super::run("Write", &serde_json::json!({"path":"control","content":"x".repeat(512 * 1024)}), &root);
        assert!(control.success, "the 512 KiB native control failed: {control:?}");
        assert_eq!(std::fs::metadata(root.join("control")).unwrap().len(), 512 * 1024);
        eprintln!("measured native two-MiB refusal and 512-KiB success; initial free={free}, reserve={}, headroom={}, elapsed={:?}", reserve_mb * mib, free - reserve_mb * mib, measured.elapsed());
        drop(held);
        drop(injected);
        drop(scratch);
    }

    #[test]
    fn does_printed_disk_error_text_remain_unverified() {
        let root = crate::storage::scratch::root().join(format!("printed-disk-error-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let held = crate::config::held::hold_for_this_session(&root, crate::config::from_str_for_test("sandbox=false\n[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=1\n"));
        let result = super::run("Bash", &serde_json::json!({"command":"printf 'No space left on device\\n' >&2"}), &root);
        drop(held);
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.success && result.result["exit_code"] == 0);
        let text = result.result["stderr"].as_str().unwrap();
        assert!(text.contains("No space left on device"));
        assert!(!text.contains("must free space on the project"), "{text}");
    }
}

#[cfg(test)]
mod statement_guards {
    #[test]
    fn does_the_background_timeout_guard_refuse_an_ignored_bound() {
        let args = serde_json::json!({"command":"sleep 5","background":true,"timeout":1,"canary":{"expected_sec":10}});
        assert!(super::preflight("Bash", &args).unwrap_err().contains("foreground"));
        let control = serde_json::json!({"command":"sleep 5","timeout":1});
        assert!(super::preflight("Bash", &control).is_ok());
    }
}

#[cfg(test)]
mod reviewed_process_dispatch_tests {
    use super::*;

    #[test]
    fn a_session_submit_without_a_reviewed_expectation_never_reaches_the_job() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("reviewed process submit fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let started = std::time::Instant::now();
        let session = format!("reviewed-process-{}-{:?}", std::process::id(), std::thread::current().id());
        let root = crate::storage::scratch::root().join(&session);
        std::fs::create_dir_all(&root).unwrap();
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _scratch = Scratch(root.clone());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _children = crate::sandbox::kill::session_processes_scoped(&session);
        let layout = crate::storage::Layout::at(&root);
        let egress = crate::security::egress::Allowlist::default();
        let job = crate::tools::process::spawn("exec cat", &root, crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() }, &egress).unwrap();
        struct Job(String);
        impl Drop for Job {
            fn drop(&mut self) { crate::tools::process::stop(&self.0); }
        }
        let _job = Job(job.clone());
        let control = crate::tools::process::run(json!({"action":"submit", "session_id":job, "data":"ordinary control"}).as_object().unwrap(), &root).unwrap();
        assert_eq!(control["accepted"], true, "the direct submit control did not reach the real job");
        eprintln!("measured one accepted direct submit to a real job before the missing-expectation check in {:?}", started.elapsed());
        let context = SessionContext {
            operator_answered: true, unconfined_rebel_lift: false, evidence: false,
            canary_control: None, layout: &layout, project_path: root.to_str().unwrap(), session_id: &session,
            call_id: "reviewed-input", policy: crate::storage::perms::Policy::default(), agent: None, seq: 0, project: None,
            reporting_enabled: false, queue_limits: Default::default(), egress: &egress, sandbox: false,
            granted_paths: Vec::new(), message_approval: None,
        };
        let args = json!({"action":"submit", "session_id":job, "data":"unreviewed bytes"});
        let outcome = run_on_ticket(tickets_for(1).pop().unwrap(), "Process", &args, &root, Some(&context), crate::sandbox::run::Waiver::None);
        assert!(!outcome.success && outcome.refused && outcome.not_dispatched, "a session call with no reviewed expectation entered native submit");
        assert!(outcome.error.as_deref().is_some_and(|reason| reason.contains("Resolute must prepare")), "the refusal does not name its repair");
    }
}

#[cfg(test)]
mod checked_process_dispatch_controls {
    use super::*;

    static CHECKED_DISPATCH_ROWS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct DispatchRoom {
        root: std::path::PathBuf,
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for DispatchRoom {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
    }

    impl DispatchRoom {
        fn new() -> Option<Self> {
            if let Some(reason) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
                crate::enforcement::stood_down("checked Process dispatch", Some(&reason), "these filtered library gates after the operator frees scratch space");
                return None;
            }
            let serial = CHECKED_DISPATCH_ROWS.lock().unwrap_or_else(|error| error.into_inner());
            let root = crate::storage::scratch::root().join(format!("checked-process-dispatch-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            Some(Self { root, _serial: serial })
        }
    }

    struct DispatchJob(String);

    impl Drop for DispatchJob {
        fn drop(&mut self) { crate::tools::process::stop(&self.0); }
    }

    fn start_job(root: &std::path::Path, command: &str) -> DispatchJob {
        DispatchJob(crate::tools::process::spawn(command, root, crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() }, &crate::security::egress::Allowlist::default()).unwrap())
    }

    fn context<'a>(layout: &'a crate::storage::Layout, root: &'a std::path::Path, egress: &'a crate::security::egress::Allowlist, session: &'a str, call: &'a str) -> SessionContext<'a> {
        SessionContext {
            operator_answered: true, unconfined_rebel_lift: false, evidence: false,
            canary_control: None, layout, project_path: root.to_str().unwrap(), session_id: session,
            call_id: call, policy: crate::storage::perms::Policy::default(), agent: None, seq: 0, project: None,
            reporting_enabled: false, queue_limits: Default::default(), egress, sandbox: false,
            granted_paths: Vec::new(), message_approval: None,
        }
    }

    fn submit(job: &DispatchJob, data: &str) -> Value {
        json!({"action":"submit", "session_id":job.0.as_str(), "data":data})
    }

    fn dispatch(root: &std::path::Path, context: &SessionContext<'_>, args: &Value, expected: &crate::tools::process::ExpectedSubmit) -> Outcome {
        run_on_ticket_checked(tickets_for(1).pop().unwrap(), "Process", args, root, Some(context), crate::sandbox::run::Waiver::None, Some(expected))
    }

    fn given(job: &DispatchJob) -> crate::tools::process::WhatTheJobWasGiven {
        crate::tools::process::what_the_job_was_given(&job.0).unwrap()
    }

    fn refused(outcome: &Outcome) {
        assert!(!outcome.success && outcome.refused && outcome.not_dispatched, "changed or stale review reached dispatch");
        assert!(outcome.error.is_some(), "refused dispatch omitted its reason");
    }

    fn unchanged(job: &DispatchJob, before: &crate::tools::process::WhatTheJobWasGiven) {
        assert!(&given(job) == before, "refused dispatch changed the accepted-input record");
    }

    fn file_matches(path: &std::path::Path, expected: &[u8]) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let found = std::fs::read(path).unwrap_or_default();
            if found == expected { return; }
            assert!(found.len() <= expected.len(), "the real reader received additional bytes");
            assert!(std::time::Instant::now() < deadline, "the real reader did not receive the reviewed byte count");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn running(job: &DispatchJob, root: &std::path::Path) {
        let status = crate::tools::process::run(json!({"action":"poll", "session_id":job.0.as_str()}).as_object().unwrap(), root).unwrap();
        assert!(status.get("exit_code") == Some(&Value::Null) && status.get("status").and_then(Value::as_str) == Some("running"), "the live input control ended before review reuse was checked");
    }

    #[test]
    fn checked_exec_sends_only_the_reviewed_bytes_and_rejects_review_reuse() {
        let Some(room) = DispatchRoom::new() else { return };
        let session = crate::session::live::new_id();
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _children = crate::sandbox::kill::session_processes_scoped(&session);
        let layout = crate::storage::Layout::at(&room.root);
        let egress = crate::security::egress::Allowlist::default();
        let job = start_job(&room.root, "while IFS= read -r line; do printf '%s\\n' \"$line\" >> accepted; done");
        let reviewed = context(&layout, &room.root, &egress, &session, "reviewed-call");
        let changed_call = context(&layout, &room.root, &egress, &session, "different-call");
        let expected = crate::tools::process::expected_submit(&job.0, "reviewed control", reviewed.call_id).unwrap();
        let before = given(&job);
        for data in ["changed control", "reviewed control\n"] {
            let outcome = dispatch(&room.root, &reviewed, &submit(&job, data), &expected);
            refused(&outcome);
            unchanged(&job, &before);
            assert!(std::fs::read(room.root.join("accepted")).unwrap_or_default().is_empty(), "changed input reached the real reader");
        }
        let outcome = dispatch(&room.root, &changed_call, &submit(&job, "reviewed control"), &expected);
        refused(&outcome);
        unchanged(&job, &before);
        let outcome = dispatch(&room.root, &reviewed, &submit(&job, "reviewed control"), &expected);
        assert!(outcome.success && !outcome.refused && !outcome.not_dispatched, "the unchanged reviewed control did not dispatch");
        assert!(outcome.result.get("accepted") == Some(&json!(true)), "the real input control was not accepted");
        file_matches(&room.root.join("accepted"), b"reviewed control\n");
        let accepted = given(&job);
        assert!(accepted.writes == before.writes + 1 && accepted.accepted == "reviewed control\n" && accepted.complete, "successful checked dispatch did not record exactly one accepted write");
        running(&job, &room.root);
        let repeated = dispatch(&room.root, &reviewed, &submit(&job, "reviewed control"), &expected);
        refused(&repeated);
        unchanged(&job, &accepted);
        assert!(std::fs::read(room.root.join("accepted")).unwrap() == b"reviewed control\n", "a consumed review sent more bytes");
        eprintln!("measured exact checked Exec input, changed bytes, changed call and live-job review reuse");
    }

    #[test]
    fn checked_exec_refuses_a_review_after_an_intervening_submit() {
        let Some(room) = DispatchRoom::new() else { return };
        let session = crate::session::live::new_id();
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _children = crate::sandbox::kill::session_processes_scoped(&session);
        let layout = crate::storage::Layout::at(&room.root);
        let egress = crate::security::egress::Allowlist::default();
        let job = start_job(&room.root, "while IFS= read -r line; do printf '%s\\n' \"$line\" >> accepted; done");
        let reviewed = context(&layout, &room.root, &egress, &session, "reviewed-call");
        let expected = crate::tools::process::expected_submit(&job.0, "reviewed control", reviewed.call_id).unwrap();
        let sent = crate::tools::process::run(submit(&job, "intervening control").as_object().unwrap(), &room.root).unwrap();
        assert!(sent.get("accepted") == Some(&json!(true)), "the intervening real send did not reach the job");
        file_matches(&room.root.join("accepted"), b"intervening control\n");
        let before = given(&job);
        assert!(before.writes == expected.given().writes + 1, "the intervening send did not advance the reviewed generation");
        let outcome = dispatch(&room.root, &reviewed, &submit(&job, "reviewed control"), &expected);
        refused(&outcome);
        unchanged(&job, &before);
        assert!(std::fs::read(room.root.join("accepted")).unwrap() == b"intervening control\n", "a stale review added input to the real reader");
        running(&job, &room.root);
        let fresh = crate::tools::process::expected_submit(&job.0, "reviewed control", reviewed.call_id).unwrap();
        let outcome = dispatch(&room.root, &reviewed, &submit(&job, "reviewed control"), &fresh);
        assert!(outcome.success && !outcome.refused && !outcome.not_dispatched, "a fresh review could not dispatch after the stale review was refused");
        file_matches(&room.root.join("accepted"), b"intervening control\nreviewed control\n");
        let after = given(&job);
        assert!(after.writes == before.writes + 1 && after.complete, "the fresh checked send did not advance one complete write");
        eprintln!("measured an intervening real send, unchanged stale-review refusal and fresh-review recovery");
    }

    #[test]
    fn checked_exec_distinguishes_a_failed_write_from_a_refused_review() {
        let Some(room) = DispatchRoom::new() else { return };
        let session = crate::session::live::new_id();
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _children = crate::sandbox::kill::session_processes_scoped(&session);
        let layout = crate::storage::Layout::at(&room.root);
        let egress = crate::security::egress::Allowlist::default();
        let job = start_job(&room.root, "exec 0<&-; printf ready > ready; exec sleep 30");
        file_matches(&room.root.join("ready"), b"ready");
        running(&job, &room.root);
        let reviewed = context(&layout, &room.root, &egress, &session, "reviewed-call");
        let expected = crate::tools::process::expected_submit(&job.0, "reviewed control", reviewed.call_id).unwrap();
        let before = given(&job);
        let changed = dispatch(&room.root, &reviewed, &submit(&job, "changed control"), &expected);
        refused(&changed);
        unchanged(&job, &before);
        let failed = dispatch(&room.root, &reviewed, &submit(&job, "reviewed control"), &expected);
        assert!(!failed.success && !failed.refused && !failed.not_dispatched && failed.error.is_some(), "a dispatched write failure was reported as a refusal or success");
        let after = given(&job);
        assert!(after.writes == before.writes + 1 && after.accepted == before.accepted && !after.complete, "the failed write did not advance the incomplete-input record");
        let repeated = dispatch(&room.root, &reviewed, &submit(&job, "reviewed control"), &expected);
        refused(&repeated);
        unchanged(&job, &after);
        let fresh = crate::tools::process::expected_submit(&job.0, "fresh control", "fresh-call").unwrap();
        assert!(!fresh.given().complete, "a fresh review lost the failed write's incomplete state");
        eprintln!("measured Refused versus Failed Exec mapping, generation advance and failed-review reuse refusal");
    }
}

#[cfg(test)]
mod project_install_dispatch_gates {
    #[test]
    fn bash_dispatch_keeps_the_project_shell_mode_and_pip_warning() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "RESOLUTE_PROJECT_DISPATCH_CHILD";
        const TEST: &str = "tools::exec::project_install_dispatch_gates::bash_dispatch_keeps_the_project_shell_mode_and_pip_warning";
        if std::env::var_os(CHILD).is_none() {
            if crate::sandbox::landlock::abi() < 3 && !crate::sandbox::spawn::Sandbox::available() {
                crate::enforcement::stood_down("project install dispatch boundary", Some("neither Landlock ABI 3 nor namespaces are available"), "crates/resolute/ops/verify-sandbox-in-container.sh configured for exact library selector tools::exec::project_install_dispatch_gates::bash_dispatch_keeps_the_project_shell_mode_and_pip_warning");
                return;
            }
            if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
                crate::enforcement::stood_down("project install dispatch fixtures", Some(&reason), "this library gate after the operator frees scratch space");
                return;
            }
            let root = crate::storage::scratch::root().join(format!("project-dispatch-{}-{:?}", std::process::id(), std::thread::current().id()));
            let project = root.join("project");
            std::fs::create_dir_all(project.join("bin")).unwrap();
            std::fs::create_dir_all(project.join("xdg/pip")).unwrap();
            std::fs::write(project.join("xdg/pip/pip.conf"), "[global]\ntimeout = 7\n").unwrap();
            std::fs::write(project.join("requirements.txt"), "fixture==1\n").unwrap();
            let shell = project.join("bin/bash");
            std::fs::write(&shell, "#!/bin/sh\nprintf 'DISPATCH_SHELL=%s\\n' \"$1\"\nprintf 'DISPATCH_COMMAND=%s\\n' \"$2\"\n").unwrap();
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
            let measured = std::panic::catch_unwind(|| {
                for sandboxed in [false, true] {
                    let home = root.join(format!("operator-home-{sandboxed}"));
                    std::fs::create_dir_all(&home).unwrap();
                    std::fs::write(home.join("config.toml"), format!("sandbox={sandboxed}\n[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=1\n")).unwrap();
                    let output = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", TEST, "--nocapture"]).env(CHILD, &root)
                        .env("RESOLUTE_PROJECT_DISPATCH_SANDBOX", sandboxed.to_string())
                        .env("PATH", std::env::join_paths([project.join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap())
                        .env("XDG_CONFIG_DIRS", project.join("xdg")).output().expect("the dispatch child starts");
                    eprintln!("sandboxed={sandboxed}\n{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                    assert!(output.status.success(), "the measured dispatch child failed for sandboxed={sandboxed}");
                    assert!(String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed; 0 failed; 0 ignored;"), "the dispatch child filter did not select exactly one gate");
                }
            });
            std::fs::remove_dir_all(&root).unwrap();
            if let Err(failed) = measured { std::panic::resume_unwind(failed); }
            return;
        }
        let root = std::path::PathBuf::from(std::env::var_os(CHILD).unwrap());
        let project = root.join("project");
        let sandboxed = std::env::var("RESOLUTE_PROJECT_DISPATCH_SANDBOX").unwrap() == "true";
        let home = root.join(format!("operator-home-{sandboxed}"));
        let _layout = crate::storage::Layout::hold_for_this_thread(&home);
        let configuration = format!("sandbox={sandboxed}\n[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=1\n");
        let _configuration = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test(&configuration));
        assert_eq!(crate::sandbox::run::enabled_at(&project), sandboxed, "the dispatch fixture did not select its requested sandbox posture");
        assert!(crate::install::tools::current().is_none(), "managed tools would hide the project shell override");
        let scripts = ["pip install --target vendor -r requirements.txt", "pip3 install -t vendor -r requirements.txt", "python3 -m pip install --target vendor -r requirements.txt"];
        for command in scripts {
            let ran = super::run("Bash", &serde_json::json!({"command":command}), &project);
            let stdout = ran.result["stdout"].as_str().unwrap_or_default();
            assert!(ran.success && ran.result["exit_code"] == 0, "dispatch failed before its fixture shell: {:?}", ran.result);
            assert!(stdout.contains("DISPATCH_SHELL=-c\n") && stdout.contains(&format!("DISPATCH_COMMAND={command}\n")), "project install did not reach the real Bash dispatch in non-login mode: {stdout}");
            let warning = ran.result["pip_configuration_warning"].as_str().unwrap_or_default();
            assert!(warning.contains("ignored") && warning.contains("daemon environment") && warning.contains("[tools] environment"), "Bash dispatch lost its operator pip warning: {:?}", ran.result);
            assert!(ran.operator_notes.iter().any(|note| note == warning), "the warning is absent from operator notes");
        }
        let ran = super::run("Bash", &serde_json::json!({"command":"printf control"}), &project);
        let stdout = ran.result["stdout"].as_str().unwrap_or_default();
        assert!(ran.success && stdout.contains("DISPATCH_SHELL=-lc\n") && stdout.contains("DISPATCH_COMMAND=printf control\n"), "ordinary command control did not retain its login mode: {:?}", ran.result);
        assert!(!ran.result.contains_key("pip_configuration_warning") && ran.operator_notes.is_empty(), "ordinary command acquired an install warning");
        eprintln!("measured three project pip forms through Bash dispatch and an ordinary-command control for sandboxed={sandboxed}; fixture shell executes no installer");
    }
}
