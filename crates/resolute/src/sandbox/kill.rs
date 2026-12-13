use std::time::Duration;

use crate::session::State;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    OperatorKill,
    OperatorEnd,
    TaskComplete,
}

impl Trigger {
    pub fn final_state(&self) -> State {
        match self {
            Trigger::OperatorEnd | Trigger::TaskComplete => State::Completed,
            Trigger::OperatorKill => State::Killed,
        }
    }

    pub fn transition_reason(&self) -> crate::session::state::Reason {
        match self {
            Trigger::OperatorEnd => crate::session::state::Reason::OperatorEnd,
            Trigger::TaskComplete => crate::session::state::Reason::TaskComplete,
            Trigger::OperatorKill => crate::session::state::Reason::OperatorKill,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndTiming {
    Immediate,
    AtNextTurnBoundary,
    Withdrawn,
}

impl EndTiming {
    pub fn as_str(self) -> &'static str {
        match self {
            EndTiming::Immediate => "immediately",
            EndTiming::AtNextTurnBoundary => "at_next_turn_boundary",
            EndTiming::Withdrawn => "withdrawn",
        }
    }
}

pub fn end_timing(state: State) -> EndTiming {
    match state {
        State::WaitingUserInput => EndTiming::Immediate,
        _ => EndTiming::AtNextTurnBoundary,
    }
}

pub fn disconnect_notice(session_id: &str) -> String {
    format!(
        "Client disconnected. Session `{session_id}` continues running. Reconnect \
         with `resolute attach {session_id}`."
    )
}

pub const TOOL_WALL_TIME: Duration = Duration::from_secs(30);

pub const TOOL_TIMEOUT_ERROR: &str = "timeout";

pub fn past_the_operators_ceiling(cap: Duration) -> String {
    format!("The call ran past `limits.tool_wall_time_max_secs` ({} s), the operator's ceiling, and was canceled; split the work into shorter calls.", cap.as_secs())
}

pub const DAEMON_MAX_TOOL_WALL_TIME: Duration = Duration::from_secs(600);

pub fn configured_daemon_max(cwd: &std::path::Path) -> Duration {
    crate::config::held::for_the_session(cwd)
        .ok()
        .and_then(|cfg| {
            cfg.written_in_a_layer("limits.tool_wall_time_max_secs")
                .and_then(|entry| entry.node.as_integer())
        })
        .filter(|secs| *secs > 0)
        .and_then(|secs| u64::try_from(secs).ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::ZERO)
}

pub const MIN_TOOL_WALL_TIME: Duration = Duration::from_secs(1);

pub const EXEC_TOOL_WALL_TIME: Duration = Duration::from_secs(600);

pub fn effective_tool_timeout(
    _manifest: Duration,
    argument: Option<Duration>,
    daemon_max: Duration,
) -> Duration {
    let asked = argument.map(|duration| duration.max(MIN_TOOL_WALL_TIME));
    match (asked, daemon_max.is_zero()) {
        (Some(asked), false) => asked.min(daemon_max),
        (Some(asked), true) => asked,
        (None, _) => daemon_max,
    }
}

pub fn tool_timeout_in(cwd: &std::path::Path, tool: &str, argument_secs: Option<u64>) -> Duration {
    let configured = configured_daemon_max(cwd);
    let ceiling = if tool == "Bash" && argument_secs.is_some() && configured.is_zero() {
        EXEC_TOOL_WALL_TIME
    } else {
        configured
    };
    effective_tool_timeout(Duration::ZERO, argument_secs.map(Duration::from_secs), ceiling)
}

pub static CLEANUP_STEPS: &[&str] = &[
    "SIGTERM to the session's entire process tree",
    "wait 5 seconds for processes to exit",
    "SIGKILL any remaining processes",
    "terminate plugin processes spawned by the session",
    "tear down the sandbox namespaces",
    "flush and close the event log, writing session_end",
    "update meta.json with the final state and timestamp",
];

pub const SIGKILL_GRACE: Duration = Duration::from_secs(5);

pub fn canary_notice(count: usize) -> Option<String> {
    (count > 0).then(|| {
        format!(
            "Session killed. {count} canaries created by this session are still \
             active. Use `resolute canary list` to manage them."
        )
    })
}

mod owner {
    use std::cell::RefCell;
    thread_local! {
        pub static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        pub static CALL: RefCell<Option<String>> = const { RefCell::new(None) };
        pub static SESSION: RefCell<Option<String>> = const { RefCell::new(None) };
        pub static PROCESS_STOP: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { RefCell::new(None) };
        pub static CANCELLATION: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { RefCell::new(None) };
        pub static ADDITIONAL_STOP: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { RefCell::new(None) };
        pub static STOPPING: RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { RefCell::new(None) };
        pub static TURN_DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    }
}

pub fn own_processes_as(session_id: &str) {
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    let old = {
        let session = held.owners.entry(session_id.to_string()).or_default();
        if session.stopped {
            session.stopped = false;
            session.closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            session.marker.take()
        } else { None }
    };
    if let Some(marker) = old {
        held.finished.insert(marker.clone());
        held.retired.insert(marker, session_id.to_string());
    }
    let closed = held.owners.get(session_id).unwrap().closed.clone();
    drop(held);
    owner::PROCESS_STOP.with(|held| { held.replace(Some(closed)); });
    owner::SESSION.with(|s| *s.borrow_mut() = Some(session_id.to_string()));
}

pub(crate) struct AdditionalStopScope(Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);

pub(crate) fn stop_also_with_scoped(flag: std::sync::Arc<std::sync::atomic::AtomicBool>) -> AdditionalStopScope {
    AdditionalStopScope(owner::ADDITIONAL_STOP.with(|held| held.replace(Some(flag))))
}

impl Drop for AdditionalStopScope {
    fn drop(&mut self) {
        owner::ADDITIONAL_STOP.with(|held| { held.replace(self.0.take()); });
    }
}

pub(crate) struct StopScope(Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);

pub(crate) fn stop_with_scoped(flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) -> StopScope {
    StopScope(owner::STOPPING.with(|held| held.replace(flag)))
}

impl Drop for StopScope {
    fn drop(&mut self) {
        owner::STOPPING.with(|held| { held.replace(self.0.take()); });
    }
}

pub(crate) struct TurnDeadlineScope(Option<std::time::Instant>);

pub(crate) fn hold_to_the_turn_scoped(deadline: Option<std::time::Instant>) -> TurnDeadlineScope {
    TurnDeadlineScope(owner::TURN_DEADLINE.with(|held| held.replace(deadline)))
}

impl Drop for TurnDeadlineScope {
    fn drop(&mut self) {
        owner::TURN_DEADLINE.with(|held| held.set(self.0));
    }
}

pub(crate) fn turn_deadline_of_this_thread() -> Option<std::time::Instant> {
    owner::TURN_DEADLINE.with(std::cell::Cell::get)
}

pub(crate) fn this_turn_has_run_out() -> bool {
    turn_deadline_of_this_thread().is_some_and(|deadline| std::time::Instant::now() >= deadline)
}

pub(crate) fn stopping_of_this_thread() -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
    owner::STOPPING.with(|held| held.borrow().clone())
}

pub(crate) fn this_thread_is_told_to_stop() -> bool {
    let raised = |flag: &std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>| {
        flag.borrow().as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
    };
    owner::CANCELLATION.with(raised) || owner::STOPPING.with(raised) || owner::ADDITIONAL_STOP.with(raised)
}

pub(crate) fn owner_of_this_thread() -> (Option<String>, Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) {
    (
        owner::SESSION.with(|held| held.borrow().clone()),
        owner::CANCELLATION.with(|held| held.borrow().clone()),
    )
}

pub(crate) struct ProcessOwner(Option<String>, Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);

pub(crate) fn own_processes_scoped(session_id: &str) -> ProcessOwner {
    let closed = orphans().lock().unwrap_or_else(|err| err.into_inner()).owners.get(session_id).map(|session| session.closed.clone());
    ProcessOwner(owner::SESSION.with(|held| held.replace(Some(session_id.to_string()))), owner::PROCESS_STOP.with(|held| held.replace(closed)))
}

impl Drop for ProcessOwner {
    fn drop(&mut self) {
        owner::SESSION.with(|held| { held.replace(self.0.take()); });
        owner::PROCESS_STOP.with(|held| { held.replace(self.1.take()); });
    }
}

pub(crate) struct SessionProcesses {
    id: Option<String>,
    _owner: ProcessOwner,
}

pub(crate) fn session_processes_scoped(session_id: &str) -> SessionProcesses {
    let owner = own_processes_scoped(session_id);
    own_processes_as(session_id);
    SessionProcesses { id: Some(session_id.to_string()), _owner: owner }
}

impl SessionProcesses {
    pub(crate) fn release_owned_processes(&mut self) {
        if let Some(id) = self.id.take() { release_session_processes(&id); }
    }
}

impl Drop for SessionProcesses {
    fn drop(&mut self) {
        self.release_owned_processes();
    }
}

pub(crate) fn release_session_processes(session_id: &str) {
    crate::tools::pending::cancel_owner(session_id);
    close_launches_for(session_id);
    let jobs = background_roots(Some(session_id));
    let kept: std::collections::HashSet<(u32, Option<u64>)> = jobs.iter().map(|job| (job.pid, job.started))
        .chain(descendants_of(&jobs).into_iter().map(|(pid, started)| (pid, Some(started)))).collect();
    let mut found = take_tree(session_id);
    found.extend(collect_orphans(Some(session_id)));
    let (with_the_jobs, strays): (Vec<Tool>, Vec<Tool>) = found.into_iter().partition(|tool| {
        kept.contains(&(tool.pid, tool.started)) || tool.started.is_some_and(|started| {
            let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
            held.processes.get(&(tool.pid, started)).is_some_and(|marker| held.background.contains(marker))
        })
    });
    let roots: Vec<(u32, u64)> = strays.iter().filter_map(|tool| tool.started.map(|started| (tool.pid, started))).collect();
    reap(strays, Duration::ZERO);
    reap_observed_children(&roots);
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    let mut markers: std::collections::HashSet<_> = held.retired.iter()
        .filter(|(_, owner)| owner.as_str() == session_id).map(|(marker, _)| marker.clone()).collect();
    if let Some(session) = held.owners.remove(session_id)
        && let Some(marker) = session.marker { markers.insert(marker); }
    if with_the_jobs.is_empty() {
        held.retired.retain(|_, owner| owner != session_id);
        held.processes.retain(|_, marker| !markers.contains(marker));
        held.held.retain(|_, owner| owner.as_deref() != Some(session_id));
        held.disk_owners.retain(|_, (owner, _)| owner != session_id);
        held.finished.retain(|marker| !markers.contains(marker));
        held.background.retain(|marker| !markers.contains(marker));
    } else {
        for marker in markers { held.retired.insert(marker, session_id.to_string()); }
    }
    drop(held);
    live().lock().unwrap_or_else(|err| err.into_inner()).remove(session_id);
    stopped_here().lock().unwrap_or_else(|err| err.into_inner()).remove(session_id);
}

pub(crate) struct RegisteredChild(u32);

pub(crate) fn registered_child_scoped(pid: u32) -> RegisteredChild {
    register_child(pid);
    RegisteredChild(pid)
}

impl Drop for RegisteredChild {
    fn drop(&mut self) {
        forget_child(self.0);
    }
}

pub(crate) struct ProcessCancellation(Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);

pub(crate) fn cancel_processes_scoped(flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) -> ProcessCancellation {
    ProcessCancellation(owner::CANCELLATION.with(|held| held.replace(flag)))
}

impl Drop for ProcessCancellation {
    fn drop(&mut self) {
        owner::CANCELLATION.with(|held| { held.replace(self.0.take()); });
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub pid: u32,
    pub started: Option<u64>,
    pub cgroup: Option<String>,
}

fn live() -> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<Tool>>> {
    static LIVE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Vec<Tool>>>,
    > = std::sync::OnceLock::new();
    LIVE.get_or_init(Default::default)
}

fn ancestry_unreadable(why: std::io::Error) -> String {
    match why.kind() {
        std::io::ErrorKind::NotFound => format!("Cannot establish tool ancestry: {why}. A tool-lifetimes record or a /proc entry was removed while it was being read, most often because a tool ended at that moment. The operator should retry from their own terminal; if it repeats, repair the configured tool-lifetimes directory."),
        _ => format!("Cannot establish tool ancestry: {why}. The operator must repair the configured tool-lifetimes directory and retry from their own terminal."),
    }
}

pub fn inside_a_tool_tree() -> Result<bool, String> {
    let refused = || "Cannot establish the process ancestry from /proc. The operator must restore /proc access and run setup in their own terminal.".to_string();
    let groups = std::fs::read_to_string("/proc/self/cgroup").map_err(|_| refused())?;
    if groups.lines().any(|line| line.split('/').any(|part| owner_of_a_tool_cgroup(part).is_some())) {
        return Ok(true);
    }
    if crate::storage::Layout::held_by_this_process().is_none() {
        return Err("Cannot establish tool ancestry: this process was handed no data root, so the tool-lifetimes directory it would read is not known. The operator must run this command from their own terminal, where Resolute is started with its data root.".to_string());
    }
    let registered = super::recovery::registered_process_roots().map_err(ancestry_unreadable)?;
    let mut at = std::process::id();
    for _ in 0..ANCESTRY_LIMIT {
        let stat = stat_of(at).ok_or_else(&refused)?;
        if registered.contains(&(at, stat.started)) { return Ok(true); }
        if at != std::process::id() {
            if let Ok(environment) = std::fs::read(format!("/proc/{at}/environ"))
                && environment.split(|byte| *byte == 0).any(|entry| entry.starts_with(b"RESOLUTE_TOOL_OWNER=") && entry.len() > b"RESOLUTE_TOOL_OWNER=".len()) {
                return Ok(true);
            }
            let argv = std::fs::read(format!("/proc/{at}/cmdline")).map_err(|_| refused())?;
            let argv: Vec<_> = argv.split(|byte| *byte == 0).collect();
            let name = name_of(at).ok_or_else(&refused)?;
            if is_another_resolute(at, &name)
                && argv.iter().skip(1).any(|arg| matches!(*arg, b"daemon" | b"run" | b"resume" | b"attach")) {
                return Ok(true);
            }
        }
        if stat.ppid <= 1 { return Ok(false); }
        at = stat.ppid;
    }
    Err(refused())
}

pub const PROCESS_OWNER: &str = "RESOLUTE_TOOL_OWNER";

#[derive(Default)]
struct ProcessSession {
    marker: Option<String>,
    stopped: bool,
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
struct Orphans {
    owners: std::collections::HashMap<String, ProcessSession>,
    retired: std::collections::HashMap<String, String>,
    processes: std::collections::HashMap<(u32, u64), String>,
    held: std::collections::HashMap<(u32, u64), Option<String>>,
    disk_owners: std::collections::HashMap<(u32, u64), (String, String)>,
    finished: std::collections::HashSet<String>,
    background: std::collections::HashSet<String>,
}

fn orphans() -> &'static std::sync::Mutex<Orphans> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<Orphans>> = std::sync::OnceLock::new();
    HELD.get_or_init(Default::default)
}

pub(crate) fn become_subreaper() -> std::io::Result<()> {
    static STARTED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    let result = STARTED.get_or_init(|| {
        // SAFETY: setting this process's subreaper flag takes no pointers.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
            return Err(format!("Tool launch refused: child adoption could not be enabled: {}. The operator should run `resolute doctor` and repair host process support. The manual explains the repair under \"When a tool launch is refused by the host\".", std::io::Error::last_os_error()));
        }
        std::thread::Builder::new().name("tool-reaper".into()).spawn(|| loop {
            collect_orphans(None);
            super::recovery::retire_finished_processes();
            std::thread::sleep(Duration::from_millis(200));
        }).map_err(|error| format!("Tool launch refused: the child reaper could not start: {error}. The operator should free host resources and retry. The manual explains the repair under \"When a tool launch is refused by the host\"."))?;
        Ok(())
    });
    result.clone().map_err(std::io::Error::other)
}

pub(crate) struct BackgroundLaunch(bool);

pub(crate) fn background_launch_scoped() -> BackgroundLaunch {
    BackgroundLaunch(owner::BACKGROUND.with(|held| held.replace(true)))
}

impl Drop for BackgroundLaunch {
    fn drop(&mut self) { owner::BACKGROUND.with(|held| held.set(self.0)); }
}

pub(crate) fn new_process_marker() -> std::io::Result<String> {
    use std::io::Read;
    let mut random = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(crate) fn command_marker(command: &std::process::Command) -> Option<String> {
    command.get_envs().find(|(key, _)| *key == std::ffi::OsStr::new(PROCESS_OWNER))
        .and_then(|(_, value)| value).map(|value| value.to_string_lossy().into_owned())
}

pub(crate) const PROCESS_IDENTITY_NOTICE: &str = "Process identity handles are unavailable. Cleanup checks each PID's start time immediately before signaling; PID reuse between that check and the signal can still affect another process.";

pub(crate) fn process_identity_notice() -> Option<&'static str> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: this opens a descriptor for this process without pointers.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, std::process::id() as libc::pid_t, 0) };
    if raw < 0 { return Some(PROCESS_IDENTITY_NOTICE); }
    // SAFETY: pidfd_open returned a new descriptor owned here.
    let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw as i32) };
    // SAFETY: signal zero probes our own descriptor without delivering a signal.
    let available = unsafe { libc::syscall(libc::SYS_pidfd_send_signal, handle.as_raw_fd(), 0, std::ptr::null::<libc::siginfo_t>(), 0) } == 0;
    (!available).then_some(PROCESS_IDENTITY_NOTICE)
}

pub(crate) struct SourceProcesses(String);

pub(crate) fn spawn_source(command: &mut std::process::Command) -> std::io::Result<(std::process::Child, SourceProcesses)> {
    spawn_source_under(command, false)
}

pub(crate) fn spawn_teardown_source(command: &mut std::process::Command) -> std::io::Result<(std::process::Child, SourceProcesses)> {
    spawn_source_under(command, true)
}

fn spawn_source_under(command: &mut std::process::Command, teardown: bool) -> std::io::Result<(std::process::Child, SourceProcesses)> {
    let source = SourceProcesses(format!("source-{}", new_process_marker()?));
    let _owner = own_processes_scoped(&source.0);
    let _background = background_launch_scoped();
    let child = spawn_owned_under(command, teardown)?;
    Ok((child, source))
}

impl Drop for SourceProcesses {
    fn drop(&mut self) {
        kill_tree(&self.0);
        release_session_processes(&self.0);
        super::recovery::retire_finished_processes();
    }
}

pub(crate) fn spawn_owned(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    super::disk::before_spawn()?;
    let child = spawn_owned_under(command, false)?;
    super::disk::observe(child.id());
    Ok(child)
}

fn a_child_starts_with_at_most(command: &mut std::process::Command, started_with: Option<libc::rlim_t>) {
    let Some(started_with) = started_with else { return };
    // SAFETY: the closure runs between fork and exec and calls only getrlimit and setrlimit, which are async-signal-safe, on a value on its own stack.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, move || {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur > started_with {
                limit.rlim_cur = started_with;
                if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 { return Err(std::io::Error::last_os_error()); }
            }
            Ok(())
        });
    }
}

fn spawn_owned_under(command: &mut std::process::Command, teardown: bool) -> std::io::Result<std::process::Child> {
    a_child_starts_with_at_most(command, crate::security::bridge::the_soft_open_file_limit_this_process_started_with());
    let session = owner::SESSION.with(|held| held.borrow().clone());
    if session.is_some() { become_subreaper()?; }
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    if !teardown && (this_thread_is_told_to_stop() || owner::PROCESS_STOP.with(|held| held.borrow().as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)))) {
        return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Tool launch refused: this session has stopped. The operator must start a new session to run another tool. The manual explains the repair under \"When a tool launch is refused by the host\"."));
    }
    let mut background_marker = None;
    if let Some(session) = session.as_ref() {
        let state = held.owners.entry(session.clone()).or_default();
        if state.stopped {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "Tool launch refused: this session has stopped. The operator must start a new session to run another tool. The manual explains the repair under \"When a tool launch is refused by the host\"."));
        }
        owner::PROCESS_STOP.with(|held| { held.replace(Some(state.closed.clone())); });
        let call = owner::CALL.with(|held| held.borrow().clone());
        let marker = if owner::BACKGROUND.with(std::cell::Cell::get) {
            let marker = new_process_marker()?;
            background_marker = Some(marker.clone());
            marker
        } else if let Some(call) = call {
            held.retired.insert(call.clone(), session.clone());
            call
        } else {
            match state.marker.as_ref() {
                Some(marker) => marker.clone(),
                None => {
                    let marker = new_process_marker()?;
                    state.marker = Some(marker.clone());
                    marker
                }
            }
        };
        command.env(PROCESS_OWNER, marker);
    } else { command.env_remove(PROCESS_OWNER); }
    let mut launch = super::recovery::begin(command)?;
    super::exec_format::prepare(command)?;
    let mut child = command.spawn().map_err(|error| super::exec_format::refusal(command, error))?;
    if let Some(launch) = launch.as_mut()
        && let Err(why) = launch.started(child.id()) {
            kill_what_a_tool_started(&process_identity(child.id()));
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other(format!("Tool launch refused: its recovery identity could not be recorded: {why}. The operator should restore access to /proc and repair the tool-lifetimes folder ownership and permissions before retrying. The manual explains the repair under \"When a tool launch is refused by the host\".")));
        }
    let Some(started) = start_time_of(child.id()) else { let _ = child.kill();let _ = child.wait();return Err(std::io::Error::other("Tool launch refused: its process identity could not be read. The operator must restore access to /proc and retry. The manual explains the repair under \"When a tool launch is refused by the host\".")); };
    if let (Some(marker), Some(session)) = (background_marker, session.as_ref()) {
        held.background.insert(marker.clone());
        held.retired.insert(marker, session.clone());
    }
    if let Some(owner) = session.as_ref()
        && let Some(marker) = command.get_envs().find_map(|(key, value)| (key == PROCESS_OWNER).then_some(value).flatten())
    {
        held.disk_owners.insert((child.id(), started), (owner.clone(), marker.to_string_lossy().into_owned()));
    }
    held.held.insert((child.id(), started), session.clone());
    if let Some(session) = session {
        let tool = Tool {
            pid: child.id(),
            started: Some(started),
            cgroup: cgroup_of(child.id()).filter(|path| Some(path.as_str()) != own_cgroup().as_deref()),
        };
        live().lock().unwrap_or_else(|err| err.into_inner()).entry(session.clone()).or_default().push(tool);
        stopped_here().lock().unwrap_or_else(|err| err.into_inner()).remove(&session);
    }
    Ok(child)
}

fn our_process_ids() -> Vec<u32> {
    let daemon = std::process::id();
    let mut pending = vec![daemon];
    let mut found = std::collections::HashSet::new();
    while let Some(pid) = pending.pop() {
        for task in std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().filter_map(Result::ok) {
            if let Ok(children) = std::fs::read_to_string(task.path().join("children")) {
                for child in children.split_whitespace().filter_map(|word| word.parse::<u32>().ok()) {
                    if child != daemon && found.insert(child) { pending.push(child); }
                }
            }
        }
    }
    found.into_iter().collect()
}

fn collect_orphans(session: Option<&str>) -> Vec<Tool> {
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    if held.owners.is_empty() && held.retired.is_empty() && held.processes.is_empty() { return Vec::new(); }
    held.held.retain(|(pid, started), _| checked_stat_at(std::path::Path::new("/proc"), *pid).map(|stat|stat.is_some_and(|stat|stat.started == *started)).unwrap_or(true));
    let prefix = format!("{PROCESS_OWNER}=");
    let daemon = std::process::id();
    for pid in our_process_ids() {
        let Some(stat) = stat_of(pid) else { continue; };
        let Ok(environment) = std::fs::read(format!("/proc/{pid}/environ")) else { continue; };
        let Some(marker) = environment.split(|byte| *byte == 0).find_map(|line| line.strip_prefix(prefix.as_bytes())) else { continue; };
        let Some(marker) = held.owners.values().filter_map(|session| session.marker.as_ref()).chain(held.retired.keys()).find(|token| marker == token.as_bytes()).cloned() else { continue; };
        if start_time_of(pid) != Some(stat.started) { continue; }
        let mut at = stat.ppid;
        for _ in 0..ANCESTRY_LIMIT {
            if at == daemon { held.processes.insert((pid, stat.started), marker); break; }
            let Some(parent) = stat_of(at).filter(|_| at > 1) else { break; };
            at = parent.ppid;
        }
    }
    let identities = held.processes.clone();
    let mut found = Vec::new();
    for ((pid, started), marker) in identities {
        let stat = match checked_stat_at(std::path::Path::new("/proc"), pid) {
            Ok(Some(stat)) if stat.started == started => stat,
            Err(_) => continue,
            _ => { held.processes.remove(&(pid,started)); continue; }
        };
        if !held.held.contains_key(&(pid, started)) && stat.ppid == daemon {
            if held.finished.contains(&marker) { signal_observed(pid, started, libc::SIGKILL); }
            let mut status = 0;
            // SAFETY: only an attributed adopted child with a matching start time is waited on; tool roots stay held by their Child owner.
            let reaped = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) };
            if reaped == pid as libc::pid_t { held.processes.remove(&(pid, started)); continue; }
        }
        let Some(owner) = marker_owner(&held, &marker) else { continue; };
        if session.is_none_or(|wanted| wanted == owner) { found.push(Tool { pid, started: Some(started), cgroup: None }); }
    }
    let used: std::collections::HashSet<_> = held.processes.values().cloned().collect();
    let owners: std::collections::HashSet<_> = held.owners.keys().cloned()
        .chain(held.held.values().filter_map(Clone::clone)).collect();
    let expired: std::collections::HashSet<_> = held.retired.iter()
        .filter(|(marker, owner)| !used.contains(*marker) && !owners.contains(*owner))
        .map(|(marker, _)| marker.clone()).collect();
    held.retired.retain(|marker, _| !expired.contains(marker));
    held.background.retain(|marker| !expired.contains(marker));
    held.finished.retain(|marker| !expired.contains(marker));
    found
}

fn marker_owner(held: &Orphans, marker: &str) -> Option<String> {
    held.owners.iter().find_map(|(id, session)| (session.marker.as_deref() == Some(marker)).then(|| id.clone()))
        .or_else(|| held.retired.get(marker).cloned())
}

fn close_launches_for(session_id: &str) -> Option<String> {
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    let session = held.owners.get_mut(session_id)?;
    session.stopped = true;
    session.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    session.marker.clone()
}

fn finish_markers_for(session_id: &str, marker: Option<String>) {
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    let markers: Vec<_> = held.retired.iter().filter(|(_, owner)| owner.as_str() == session_id)
        .map(|(marker, _)| marker.clone()).chain(marker).collect();
    held.finished.extend(markers);
}

fn reap_adopted_children(session: Option<&str>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while collect_orphans(session).iter().any(|tool| {
        let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
        tool.started.is_some_and(|started| !held.held.contains_key(&(tool.pid, started)) && held.processes.get(&(tool.pid, started)).is_some_and(|owner| held.finished.contains(owner)))
    }) && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
}

pub fn register_child(pid: u32) {
    use std::cell::RefCell;
    let tool = Tool {
        pid,
        started: start_time_of(pid),
        cgroup: cgroup_of(pid).filter(|path| Some(path.as_str()) != own_cgroup().as_deref()),
    };
    owner::SESSION.with(|s| {
        let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
        let closed = s.borrow().as_ref().is_some_and(|id| held.owners.get(id).is_some_and(|session| session.stopped));
        let mut map = live().lock().unwrap_or_else(|e| e.into_inner());
        let raised = |flag: &RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>| {
            flag.borrow().as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
        };
        let canceled = owner::CANCELLATION.with(raised) || owner::STOPPING.with(raised) || owner::ADDITIONAL_STOP.with(raised) || owner::PROCESS_STOP.with(raised);
        if canceled || closed {
            drop(map);
            drop(held);
            kill_hard(&tool);
        } else if let Some(id) = s.borrow().as_ref() {
            let closed = held.owners.entry(id.clone()).or_default().closed.clone();
            owner::PROCESS_STOP.with(|held| { held.replace(Some(closed)); });
            let tools = map.entry(id.clone()).or_default();
            if let Some(registered) = tools.iter_mut().find(|held| held.pid == tool.pid && held.started == tool.started) {
                *registered = tool;
            } else {
                tools.push(tool);
            }
        }
    });
}

pub fn forget_child(pid: u32) {
    super::recovery::retire_finished_processes();
    orphans().lock().unwrap_or_else(|err| err.into_inner()).held.retain(|(root, _), _| *root != pid);
    owner::SESSION.with(|s| {
        if let Some(id) = s.borrow().as_ref() {
            let mut map = live().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tools) = map.get_mut(id) {
                tools.retain(|tool| tool.pid != pid);
                if tools.is_empty() { map.remove(id); }
            }
        }
    });
}

pub fn registered_tools() -> Vec<(String, Tool)> {
    live()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .flat_map(|(session, tools)| {
            tools
                .iter()
                .map(move |tool| (session.clone(), tool.clone()))
        })
        .collect()
}

fn take_tree(session_id: &str) -> Vec<Tool> {
    live()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(session_id)
        .unwrap_or_default()
}

fn take_all() -> Vec<Tool> {
    let mut map = live().lock().unwrap_or_else(|e| e.into_inner());
    let taken = map.values().flatten().cloned().collect();
    map.clear();
    taken
}

fn kill_cgroup(relative: &str) -> bool {
    let Some(mount) = super::cgroup::cgroup2_mount() else {
        return false;
    };
    let at = mount.join(relative.trim_start_matches('/'));
    std::fs::write(at.join("cgroup.kill"), b"1").is_ok()
}

pub(crate) fn pause_process_group(tool: &Tool, paused: bool) -> Result<(), String> {
    let refused = || "The job's original process group cannot be confirmed, so it was not signaled. List the session's running jobs and retry its ordinary controls. See the manual section \"Host measurements and actions\".".to_string();
    if tool.started.is_none() || start_time_of(tool.pid) != tool.started { return Err(refused()); }
    let pid = i32::try_from(tool.pid).map_err(|_| refused())?;
    // SAFETY: getpgid takes a numeric process identifier and no pointers.
    if unsafe { libc::getpgid(pid) } != pid { return Err(refused()); }
    if start_time_of(tool.pid) != tool.started { return Err(refused()); }
    // SAFETY: the negative identifier names the verified job process group.
    if unsafe { libc::kill(-pid, if paused { libc::SIGSTOP } else { libc::SIGCONT }) } != 0 {
        return Err(format!("The host refused the job process-group signal: {}. The operator must check the current job identity and host signaling permissions before retrying its normal control. See the manual section \"Host measurements and actions\".", std::io::Error::last_os_error()));
    }
    Ok(())
}

fn signal_tree(tool: &Tool, signal: libc::c_int) {
    let Some(started) = tool.started else { return; };
    signal_observed(tool.pid, started, signal);
}

fn kill_hard(tool: &Tool) {
    let descendants = descendants_of(std::slice::from_ref(tool));
    signal_tree(tool, libc::SIGKILL);
    for (pid, started) in descendants { signal_observed(pid, started, libc::SIGKILL); }
    if let Some(cgroup) = &tool.cgroup {
        kill_cgroup(cgroup);
    }
}

fn reap(mut tools: Vec<Tool>, grace: Duration) -> usize {
    tools.sort_by_key(|tool| (tool.pid, tool.started));
    tools.dedup_by_key(|tool| (tool.pid, tool.started));
    if tools.is_empty() {
        return 0;
    }
    let mut descendants = descendants_of(&tools);
    for &(pid, started) in descendants.iter().rev() { signal_observed(pid, started, libc::SIGTERM); }
    for tool in &tools {
        signal_tree(tool, libc::SIGTERM);
    }
    let has_cgroup = tools.iter().any(|tool| tool.cgroup.is_some());
    let deadline = std::time::Instant::now() + grace;
    while std::time::Instant::now() < deadline {
        observe_during_reap(&tools, &mut descendants);
        if !has_cgroup && tools.iter().all(|tool| {
            stat_of(tool.pid).is_none_or(|stat| stat.exited || tool.started.is_some_and(|started| stat.started != started))
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    observe_during_reap(&tools, &mut descendants);
    let forced = tools.iter().filter(|tool| stat_of(tool.pid).is_some_and(|stat| !stat.exited && tool.started.is_none_or(|started| stat.started == started))).count();
    for &(pid, started) in &descendants { signal_observed(pid, started, libc::SIGKILL); }
    for tool in &tools {
        if alive(tool.pid) {
            signal_tree(tool, libc::SIGKILL);
        }
        if let Some(cgroup) = &tool.cgroup {
            kill_cgroup(cgroup);
        }
    }
    descendants.retain(|(pid, started)| !tools.iter().any(|tool| tool.pid == *pid && tool.started == Some(*started)));
    reap_observed_children(&descendants);
    forced
}

fn reap_observed_children(observed: &[(u32, u64)]) {
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        let mut pending = false;
        for &(pid, started) in observed {
            let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
            if held.held.contains_key(&(pid, started)) { continue; }
            if !stat_of(pid).is_some_and(|stat| stat.started == started && stat.ppid == std::process::id()) { continue; }
            let mut status = 0;
            // SAFETY: this is an observed descendant with the same start time, adopted by this process, and not held by a Child owner.
            pending |= unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) } == 0;
        }
        if !pending || std::time::Instant::now() >= deadline { break; }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn job_processes(marker: Option<&str>) -> Vec<Tool> {
    let Some(marker) = marker else { return Vec::new(); };
    let processes = collect_orphans(None);
    let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    processes.into_iter().filter(|tool| tool.started.is_some_and(|started| {
        held.processes.get(&(tool.pid, started)).is_some_and(|found| found == marker)
            && stat_of(tool.pid).is_some_and(|stat| stat.started == started && !stat.exited)
    })).collect()
}

pub(crate) struct OneCall {
    marker: Option<String>,
    outer: Option<String>,
}

pub(crate) fn one_call_scoped() -> OneCall {
    let marker = owner::SESSION.with(|held| held.borrow().is_some()).then(|| new_process_marker().ok()).flatten();
    let outer = owner::CALL.with(|held| held.replace(marker.clone()));
    OneCall { marker, outer }
}

impl OneCall {
    pub(crate) fn stop_what_it_left_running(&self) -> usize {
        let left = job_processes(self.marker.as_deref());
        let count = left.len();
        if count > 0 {
            reap(left, Duration::from_secs(2));
        }
        count
    }
}

impl Drop for OneCall {
    fn drop(&mut self) {
        owner::CALL.with(|held| held.replace(self.outer.take()));
        if let Some(marker) = self.marker.take() {
            let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
            if !held.processes.values().any(|owner| *owner == marker) {
                held.retired.remove(&marker);
            }
        }
    }
}

pub(crate) fn a_process_of(session_id: &str, pid: u32) -> bool {
    collect_orphans(Some(session_id)).iter().any(|tool| tool.pid == pid)
}

pub(crate) fn job_has_processes(marker: Option<&str>) -> bool {
    !job_processes(marker).is_empty()
}

pub(crate) fn terminate_job_tree(tool: &Tool, marker: Option<&str>) {
    let mut tools = vec![tool.clone()];
    tools.extend(job_processes(marker));
    let roots: Vec<_> = tools.iter().filter_map(|tool| tool.started.map(|started| (tool.pid, started))).collect();
    reap(tools, Duration::from_secs(2));
    if let Some(marker) = marker {
        orphans().lock().unwrap_or_else(|err| err.into_inner()).finished.insert(marker.to_string());
    }
    reap_observed_children(&roots);
}

fn observe_during_reap(tools: &[Tool], observed: &mut Vec<(u32, u64)>) {
    let mut roots = tools.to_vec();
    roots.extend(observed.iter().map(|&(pid, started)| Tool { pid, started: Some(started), cgroup: None }));
    for identity in descendants_of(&roots) {
        if !observed.contains(&identity) {
            signal_observed(identity.0, identity.1, libc::SIGTERM);
            observed.push(identity);
        }
    }
}

fn descendants_of(tools: &[Tool]) -> Vec<(u32, u64)> {
    let named = tools.iter().cloned().map(|tool| (String::new(), tool)).collect::<Vec<_>>();
    std::fs::read_dir("/proc").into_iter().flatten().filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
        .filter_map(|pid| {
            let started = start_time_of(pid)?;
            (matches!(lineage_against(pid, &named), Lineage::Tool { .. }) && start_time_of(pid) == Some(started))
                .then_some((pid, started))
        }).collect()
}

pub(crate) fn disk_process_is_live(tool: &Tool) -> bool {
    !disk_tools(tool).is_empty()
}

fn disk_tools(tool: &Tool) -> Vec<Tool> {
    disk_tools_checked(tool).unwrap_or_else(|_| vec![tool.clone()])
}

fn checked_stat_at(proc: &std::path::Path, pid: u32) -> std::io::Result<Option<Stat>> {
    let text = match std::fs::read_to_string(proc.join(pid.to_string()).join("stat")) {
        Ok(text) => text,
        Err(why) if matches!(why.raw_os_error(), Some(libc::ENOENT) | Some(libc::ESRCH)) => {
            return Ok(None);
        }
        Err(why) => return Err(why),
    };
    parse_stat(&text).map(Some).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("/proc/{pid}/stat has an unreadable process identity"),
        )
    })
}

fn has_no_address_space(proc: &std::path::Path, pid: u32) -> bool {
    match std::fs::read_to_string(proc.join(pid.to_string()).join("status")) {
        Ok(status) => !status.lines().any(|line| line.starts_with("VmSize:")),
        Err(why) => matches!(why.raw_os_error(), Some(libc::ENOENT) | Some(libc::ESRCH)),
    }
}

fn disk_tools_checked(tool: &Tool) -> std::io::Result<Vec<Tool>> {
    use std::io;
    if tool.started.is_none() {
        return Err(io::Error::other(
            "The tool process identity was not recorded, so its writer census is unknown. This is a fault in Resolute that the Resolute maintainer must fix; report it.",
        ));
    }
    let proc_root = disk_proc_root();
    let proc = proc_root.as_path();
    let daemon = std::process::id();
    let mut pending = vec![daemon];
    let mut found = std::collections::HashSet::new();
    let mut stats = std::collections::HashMap::new();
    while let Some(pid) = pending.pop() {
        let tasks = match std::fs::read_dir(proc.join(pid.to_string()).join("task")) {
            Ok(tasks) => tasks,
            Err(why) if matches!(why.raw_os_error(), Some(libc::ENOENT) | Some(libc::ESRCH)) => {
                continue;
            }
            Err(why) => return Err(why),
        };
        for task in tasks {
            let text = match std::fs::read_to_string(task?.path().join("children")) {
                Ok(text) => text,
                Err(why)
                    if matches!(why.raw_os_error(), Some(libc::ENOENT) | Some(libc::ESRCH)) =>
                {
                    continue;
                }
                Err(why) => return Err(why),
            };
            for word in text.split_whitespace() {
                let child = word.parse::<u32>().map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "An unreadable process id in /proc children",
                    )
                })?;
                if child != daemon
                    && found.insert(child)
                    && let Some(stat) = checked_stat_at(proc, child)?
                {
                    stats.insert(child, stat);
                    pending.push(child);
                }
            }
        }
    }
    #[cfg(test)]
    let isolated = std::sync::Mutex::new(Orphans::default());
    let registry = orphans();
    #[cfg(test)]
    let registry = if proc == std::path::Path::new("/proc") {
        registry
    } else {
        &isolated
    };
    let mut held = registry.lock().unwrap_or_else(|why| why.into_inner());
    let wanted = tool
        .started
        .and_then(|started| held.disk_owners.get(&(tool.pid, started)))
        .map(|(_, marker)| marker.clone());
    let prefix = format!("{PROCESS_OWNER}=");
    for (&pid, stat) in &stats {
        let environment = match std::fs::read(proc.join(pid.to_string()).join("environ")) {
            Ok(environment) => environment,
            Err(why) if matches!(why.raw_os_error(), Some(libc::ENOENT) | Some(libc::ESRCH)) => {
                continue;
            }
            Err(_) if has_no_address_space(proc, pid) => continue,
            Err(why) => return Err(why),
        };
        if let Some(marker) = environment
            .split(|byte| *byte == 0)
            .find_map(|line| line.strip_prefix(prefix.as_bytes()))
            && let Some(marker) = held
                .owners
                .values()
                .filter_map(|owner| owner.marker.as_ref())
                .chain(held.retired.keys())
                .find(|known| marker == known.as_bytes())
                .cloned()
        {
            held.processes.insert((pid, stat.started), marker);
        }
    }
    let identities = held.processes.clone();
    let mut tools = Vec::new();
    for ((pid, started), marker) in identities {
        match checked_stat_at(proc, pid)? {
            Some(stat) if stat.started == started && !stat.exited => {
                if wanted.as_ref() == Some(&marker) {
                    tools.push(Tool {
                        pid,
                        started: Some(started),
                        cgroup: None,
                    });
                }
            }
            _ => {
                held.processes.remove(&(pid, started));
            }
        }
    }
    drop(held);
    for (&pid, stat) in &stats {
        let mut at = pid;
        let mut seen = std::collections::HashSet::new();
        while seen.insert(at) {
            if at == tool.pid
                && stats
                    .get(&at)
                    .is_some_and(|root| Some(root.started) == tool.started)
            {
                if checked_stat_at(proc, pid)?
                    .is_some_and(|now| now.started == stat.started && !now.exited)
                {
                    tools.push(Tool {
                        pid,
                        started: Some(stat.started),
                        cgroup: None,
                    });
                }
                break;
            }
            let Some(parent) = stats.get(&at) else {
                break;
            };
            at = parent.ppid;
        }
    }
    if checked_stat_at(proc, tool.pid)?
        .is_some_and(|stat| Some(stat.started) == tool.started && !stat.exited)
    {
        tools.push(tool.clone());
    }
    tools.sort_by_key(|tool| (tool.pid, tool.started));
    tools.dedup_by_key(|tool| (tool.pid, tool.started));
    Ok(tools)
}

pub(crate) fn disk_processes_checked(tool: &Tool) -> std::io::Result<Vec<u32>> {
    disk_tools_checked(tool).map(|tools| tools.into_iter().map(|tool| tool.pid).collect())
}

pub(crate) fn kill_disk_processes(tool: &Tool) {
    for process in disk_tools(tool) {
        kill_what_a_tool_started(&process);
    }
}

pub(crate) fn kill_what_a_tool_started(tool: &Tool) {
    let descendants = descendants_of(std::slice::from_ref(tool));
    signal_tree(tool, libc::SIGKILL);
    for (descendant, started) in descendants {
        if descendant != tool.pid { signal_observed(descendant, started, libc::SIGKILL); }
    }
}

pub(crate) fn kill_tool(tool: &Tool) {
    if stat_of(tool.pid).is_some_and(|root| root.pgrp == tool.pid && tool.started == Some(root.started)) {
        let members: Vec<_> = std::fs::read_dir("/proc").into_iter().flatten().filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
            .filter_map(|pid| stat_of(pid).filter(|stat| stat.pgrp == tool.pid).map(|stat| (pid, stat.started)))
            .collect();
        for (pid, started) in members { signal_observed(pid, started, libc::SIGKILL); }
    }
    signal_tree(tool, libc::SIGKILL);
}

fn observed_process(pid: u32, started: u64) -> Option<std::os::fd::OwnedFd> {
    open_observed_process(pid, started).ok().flatten()
}

fn open_observed_process(pid: u32, started: u64) -> std::io::Result<Option<std::os::fd::OwnedFd>> {
    use std::os::fd::FromRawFd;
    // SAFETY: pidfd_open takes a numeric PID and flags, with no pointers.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    if raw < 0 { return Err(std::io::Error::last_os_error()); }
    // SAFETY: a successful pidfd_open returned a new descriptor owned here.
    let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw as i32) };
    Ok((start_time_of(pid) == Some(started)).then_some(handle))
}

fn signal_handle(handle: &std::os::fd::OwnedFd, signal: libc::c_int) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor binds the observed process; null siginfo uses the supplied signal.
    if unsafe { libc::syscall(libc::SYS_pidfd_send_signal, handle.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) } == 0 { Ok(()) }
    else { Err(std::io::Error::last_os_error()) }
}

pub(crate) fn stop_observed_for_recovery(pid: u32, started: u64) -> std::io::Result<bool> {
    let Some(stat) = stat_of(pid) else {
        return match std::fs::metadata(format!("/proc/{pid}")) {
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(false),
            _ => Err(std::io::Error::other("The recorded process lifetime cannot be checked; it was not signaled. The operator should restore access to /proc and restart the daemon to retry tool recovery. The manual explains the repair under \"Tool recovery\".")),
        };
    };
    if stat.started != started || stat.exited { return Ok(false); }
    let handle = match open_observed_process(pid, started) {
        Ok(Some(handle)) => handle,
        Ok(None) => return Ok(false),
        Err(why) if why.raw_os_error() == Some(libc::ENOSYS) => return stop_without_process_handle(pid, started),
        Err(why) => return Err(std::io::Error::other(format!("A process handle could not be opened: {why}; no numeric-PID signal was sent. The operator should inspect this recorded PID with `ps -o lstart= -p {pid}`, stop the matching tool in their own shell, then restart the daemon. See the operator's manual, Keeping it healthy, Tool recovery."))),
    };
    signal_handle(&handle, libc::SIGKILL)?;
    use std::os::fd::AsRawFd;
    let until = std::time::Instant::now() + Duration::from_secs(2);
    let mut waiting = libc::pollfd { fd: handle.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    loop {
        let remaining = until.saturating_duration_since(std::time::Instant::now()).as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: poll receives one live pollfd that refers to the identity-bound process handle.
        let result = unsafe { libc::poll(&mut waiting, 1, remaining) };
        if result > 0 && waiting.revents & libc::POLLIN != 0 { return Ok(true); }
        if result < 0 {
            let why = std::io::Error::last_os_error();
            if why.kind() == std::io::ErrorKind::Interrupted && std::time::Instant::now() < until { continue; }
            return Err(why);
        }
        return Err(std::io::Error::other("SIGKILL was sent but the recorded process has not exited. The operator should inspect the recorded tool and resolve any blocked device or filesystem operation before retrying tool recovery. The manual explains the repair under \"Tool recovery\"."));
    }
}

fn stop_without_process_handle(pid: u32, started: u64) -> std::io::Result<bool> {
    if start_time_of(pid) != Some(started) { return Ok(false); }
    // SAFETY: the numeric PID was checked against the recorded lifetime immediately above.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } != 0 {
        let why = std::io::Error::last_os_error();
        return if why.raw_os_error() == Some(libc::ESRCH) { Ok(false) } else { Err(why) };
    }
    let until = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if stat_of(pid).is_some_and(|stat| stat.started != started || stat.exited) { return Ok(true); }
        if std::fs::metadata(format!("/proc/{pid}")).is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound) { return Ok(true); }
        if std::time::Instant::now() >= until {
            return Err(std::io::Error::other("SIGKILL was sent but the recorded process has not exited. The operator should inspect the recorded tool and resolve any blocked device or filesystem operation before retrying tool recovery. The manual explains the repair under \"Tool recovery\"."));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn signal_observed(pid: u32, started: u64, signal: libc::c_int) {
    if let Some(handle) = observed_process(pid, started) {
        match signal_handle(&handle, signal) {
            Ok(()) => return,
            Err(error) if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EPERM | libc::EACCES | libc::EINVAL)) => {},
            Err(_) => return,
        }
    }
    if start_time_of(pid) == Some(started) {
        // SAFETY: the numeric PID was checked against the observed lifetime immediately above.
        unsafe { libc::kill(pid as libc::pid_t, signal); }
    }
}

fn stopped_here() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static STOPPED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    STOPPED.get_or_init(Default::default)
}

fn mark_stopped_here(session_id: &str) {
    let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    if !held.owners.contains_key(session_id) { return; }
    stopped_here()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(session_id.to_string());
}

pub fn stopped_by_resolute() -> bool {
    if owner::PROCESS_STOP.with(|held| held.borrow().as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))) { return true; }
    owner::SESSION.with(|held| {
        held.borrow().as_ref().is_some_and(|id| {
            stopped_here().lock().unwrap_or_else(|e| e.into_inner()).contains(id)
        })
    })
}

pub(crate) fn process_identity(pid: u32) -> Tool {
    Tool { pid, started: start_time_of(pid), cgroup: cgroup_of(pid).filter(|path| Some(path.as_str()) != own_cgroup().as_deref()) }
}

fn background_roots(owner: Option<&str>) -> Vec<Tool> {
    crate::tools::process::live_roots(owner)
}

pub fn terminate_tree(session_id: &str, grace: Duration) -> usize {
    mark_stopped_here(session_id);
    let marker = close_launches_for(session_id);
    let mut tools = take_tree(session_id);
    tools.extend(background_roots(Some(session_id)));
    tools.extend(collect_orphans(Some(session_id)));
    let forced = reap(tools, grace);
    finish_markers_for(session_id, marker);
    reap_adopted_children(Some(session_id));
    forced
}

pub fn terminate_all_live(grace: Duration) -> usize {
    let sessions: Vec<String> = live().lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    for session in &sessions {
        mark_stopped_here(session);
    }
    {
        let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
        for session in held.owners.values_mut() { session.stopped = true;session.closed.store(true, std::sync::atomic::Ordering::SeqCst); }
    }
    let mut tools = take_all();
    tools.extend(background_roots(None));
    tools.extend(collect_orphans(None));
    let forced = reap(tools, grace);
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    held.finished = held.owners.values().filter_map(|session| session.marker.clone()).chain(held.retired.keys().cloned()).collect();
    drop(held);
    reap_adopted_children(None);
    let mut held = orphans().lock().unwrap_or_else(|err| err.into_inner());
    held.owners.clear();
    held.retired.clear();
    held.processes.clear();
    held.held.clear();
    held.disk_owners.clear();
    held.finished.clear();
    held.background.clear();
    live().lock().unwrap_or_else(|err| err.into_inner()).clear();
    stopped_here().lock().unwrap_or_else(|err| err.into_inner()).clear();
    forced
}

fn still_running(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn owner_of_a_tool_cgroup(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("resolute-")?;
    let (owner, _) = rest.split_once('-')?;
    owner.parse().ok()
}

fn ours_to_sweep(name: &str, us: u32) -> Option<bool> {
    let owner = owner_of_a_tool_cgroup(name)?;
    Some(owner != us && !still_running(owner))
}

pub fn reap_what_a_departed_daemon_left(us: u32) -> String {
    let Some(delegation) = crate::sandbox::cgroup::delegation() else {
        return "start: no cgroup delegation; recorded tool process lifetimes are checked separately".into();
    };
    let listing = match std::fs::read_dir(&delegation.root) {
        Ok(listing) => listing,
        Err(why) => return format!("start: the delegated cgroup root could not be read: {why}; unrecorded groups were left alone"),
    };
    let names: Vec<_> = listing.filter_map(Result::ok).filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        (ours_to_sweep(&name, us) == Some(true)).then_some(name)
    }).collect();
    if names.is_empty() { return "start: no tool cgroup name refers to a PID not visible here".into(); }
    format!("start: cgroup names that refer to PIDs not visible here: {}. Names do not authorize cleanup; only recorded lifetimes do.", names.join(", "))
}

#[cfg(test)]
fn what_the_sweep_did(swept: usize, refused: usize, left: usize) -> String {
    let mut said = format!(
        "start: killed {swept} tool cgroup(s) whose daemon is no longer running, and left {left} \
         belonging to a daemon that is"
    );
    if refused > 0 {
        said.push_str(&format!(
            "; {refused} would not take the kill, so the tools in them are still running and \
             this account may not be permitted to end them"
        ));
    }
    said
}

pub fn reap_on_stop(grace: Duration) -> String {
    let mut sessions: std::collections::HashSet<_> = live().lock().unwrap_or_else(|err| err.into_inner()).keys().cloned().collect();
    collect_orphans(None);
    {
        let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
        sessions.extend(held.processes.values().filter_map(|marker| marker_owner(&held, marker)));
    }
    let trees = sessions.len();
    let forced = terminate_all_live(grace);
    let limitation = " Without a private cgroup, attribution requires an inherited tool marker or an observed descendant identity; an unobserved process that discarded that marker cannot be assigned to its session.";
    format!(
        "stop: swept {trees} session tool tree(s); {forced} did not exit on SIGTERM within {}s and were force-killed. Attributed adopted children, observed descendants and private cgroups were also signaled.{limitation}",
        grace.as_secs()
    )
}

pub fn kill_tree(session_id: &str) -> usize {
    mark_stopped_here(session_id);
    let marker = close_launches_for(session_id);
    let mut tools = take_tree(session_id);
    tools.extend(background_roots(Some(session_id)));
    tools.extend(collect_orphans(Some(session_id)));
    tools.sort_by_key(|tool| (tool.pid, tool.started));
    tools.dedup_by_key(|tool| (tool.pid, tool.started));
    let mut killed = 0;
    for tool in &tools {
        if alive(tool.pid) {
            kill_hard(tool);
            killed += 1;
        } else if let Some(cgroup) = &tool.cgroup {
            kill_cgroup(cgroup);
        }
    }
    finish_markers_for(session_id, marker);
    reap_adopted_children(Some(session_id));
    killed
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lineage {
    Operator,
    Tool {
        session: String,
        tool: u32,
        route: String,
    },
    SpawnedByThisDaemon {
        via: u32,
    },
    UnderAnotherResolute {
        via: u32,
    },
    Unknown {
        reason: String,
    },
}

impl Lineage {
    pub fn admits(&self) -> bool {
        matches!(self, Lineage::Operator)
    }

    pub fn describe(&self, peer: u32) -> String {
        match self {
            Lineage::Operator => format!("pid {peer} is the operator's own process"),
            Lineage::Tool { session, tool, .. } if session.starts_with("source-") => {
                format!("pid {peer} is an MCP source server this daemon started (`{session}`, pid {tool}), not a session's tool")
            }
            Lineage::Tool {
                session,
                tool,
                route,
            } => format!("pid {peer} is {route} of session `{session}` (tool pid {tool})"),
            Lineage::SpawnedByThisDaemon { via } => format!(
                "pid {peer} descends from pid {via}, which this daemon spawned and has not \
                 registered as a tool"
            ),
            Lineage::UnderAnotherResolute { via } => format!(
                "pid {peer} descends from pid {via}, another running `resolute` daemon, so it \
                 sits in a session's tool tree"
            ),
            Lineage::Unknown { reason } => {
                format!("pid {peer} could not be placed: {reason}; unknown is refused")
            }
        }
    }
}

const ANCESTRY_LIMIT: usize = 256;

struct Stat {
    exited: bool,
    ppid: u32,
    pgrp: u32,
    started: u64,
}

fn stat_of(pid: u32) -> Option<Stat> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&text)
}

fn parse_stat(text: &str) -> Option<Stat> {
    let after = &text[text.rfind(')')? + 1..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    Some(Stat {
        exited: matches!(*fields.first()?, "Z" | "X"),
        ppid: fields.get(1)?.parse().ok()?,
        pgrp: fields.get(2)?.parse().ok()?,
        started: fields.get(19)?.parse().ok()?,
    })
}

pub(crate) fn start_time_of(pid: u32) -> Option<u64> {
    stat_of(pid).map(|stat| stat.started)
}

fn name_of(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("Name:"))
        .map(|name| name.trim().to_string())
}

fn cgroup_of(pid: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(|path| path.trim().to_string())
}

fn own_cgroup() -> Option<String> {
    static OWN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    OWN.get_or_init(|| cgroup_of(std::process::id())).clone()
}

fn own_exe() -> Option<std::path::PathBuf> {
    static OWN: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    OWN.get_or_init(|| std::fs::read_link("/proc/self/exe").ok())
        .clone()
}

fn own_name() -> Option<String> {
    static OWN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    OWN.get_or_init(|| name_of(std::process::id())).clone()
}

fn is_another_resolute(pid: u32, name: &str) -> bool {
    if let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe"))
        && own_exe().is_some_and(|own| own == exe)
    {
        return true;
    }
    own_name().is_some_and(|own| own == name)
}

fn runs_a_daemon(pid: u32) -> bool {
    let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return true;
    };
    let argv: Vec<&[u8]> = cmdline.split(|byte| *byte == 0).collect();
    argv.get(1) == Some(&b"daemon".as_slice()) && argv.get(2) == Some(&b"start".as_slice())
}

fn same_process(tool: &Tool, pid: u32, started: u64) -> bool {
    tool.pid == pid && tool.started == Some(started)
}

pub fn lineage_of(peer: u32) -> Lineage {
    let tools = {
        let _launches = orphans().lock().unwrap_or_else(|err| err.into_inner());
        registered_tools()
    };
    lineage_against(peer, &tools)
}

fn lineage_against(peer: u32, tools: &[(String, Tool)]) -> Lineage {
    let Some(stat) = stat_of(peer) else {
        return Lineage::Unknown {
            reason: format!(
                "/proc/{peer}/stat could not be read, so the peer has exited or /proc is not readable"
            ),
        };
    };
    for (session, tool) in tools {
        if same_process(tool, peer, stat.started) {
            return Lineage::Tool {
                session: session.clone(),
                tool: tool.pid,
                route: "the tool process itself".to_string(),
            };
        }
    }
    if let Some(cgroup) = cgroup_of(peer) {
        for (session, tool) in tools {
            if tool.cgroup.as_deref() == Some(cgroup.as_str()) {
                return Lineage::Tool {
                    session: session.clone(),
                    tool: tool.pid,
                    route: "a member of the cgroup of a tool".to_string(),
                };
            }
        }
    }
    for (session, tool) in tools {
        if tool.pid == stat.pgrp
            && stat_of(tool.pid).is_some_and(|leader| leader.pgrp == tool.pid && same_process(tool, tool.pid, leader.started))
        {
            return Lineage::Tool {
                session: session.clone(),
                tool: tool.pid,
                route: "a member of the process group of a tool".to_string(),
            };
        }
    }
    let daemon = std::process::id();
    let mut below = peer;
    let mut at = stat.ppid;
    let mut depth = 1;
    while at > 1 {
        if depth > ANCESTRY_LIMIT {
            return Lineage::Unknown {
                reason: format!(
                    "the parent chain above pid {peer} is longer than {ANCESTRY_LIMIT}"
                ),
            };
        }
        if at == daemon {
            return Lineage::SpawnedByThisDaemon { via: below };
        }
        let Some(ancestor) = stat_of(at) else {
            return Lineage::Unknown {
                reason: format!("ancestor pid {at} of pid {peer} could not be read"),
            };
        };
        for (session, tool) in tools {
            if same_process(tool, at, ancestor.started) {
                return Lineage::Tool {
                    session: session.clone(),
                    tool: tool.pid,
                    route: format!("a descendant {depth} level(s) below a tool"),
                };
            }
        }
        let Some(name) = name_of(at) else {
            return Lineage::Unknown {
                reason: format!("ancestor pid {at} of pid {peer} could not be read"),
            };
        };
        if is_another_resolute(at, &name) && runs_a_daemon(at) {
            return Lineage::UnderAnotherResolute { via: at };
        }
        below = at;
        at = ancestor.ppid;
        depth += 1;
    }
    Lineage::Operator
}


fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 delivers no signal; it only tests for the process.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

pub fn uid_permitted(connecting_uid: u32, daemon_uid: u32) -> bool {
    connecting_uid == daemon_uid
}

#[cfg(test)]
#[path = "../../tests/common/processes.rs"]
mod gate_processes;

#[cfg(test)]
mod tests {

    #[test]
    fn a_detached_marker_cleared_child_is_not_an_operator() {
        let control = super::gate_processes::Owned::adopt(std::process::Command::new("sleep").arg("60").spawn().unwrap());
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sandbox::kill::tests::detached_admission_child", "--ignored", "--nocapture"])
            .env("RESOLUTE_GATE_OPERATOR_PID", control.pid().to_string())
            .env("RESOLUTE_GATE_OPERATOR_START", start_time_of(control.pid()).unwrap().to_string())
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let done = super::gate_processes::Owned::adopt(child).output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&done.stderr));
        assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
        assert!(String::from_utf8_lossy(&done.stdout).contains("detached admission measured"), "the isolated child measured nothing");
    }

    #[test]
    #[ignore = "invoked with isolated subreaper state and an independent operator control"]
    fn detached_admission_child() {
        use std::io::{BufRead, Write};
        use std::os::unix::process::CommandExt;
        struct Descendants;
        impl Drop for Descendants {
            fn drop(&mut self) {
                let identities: Vec<_> = our_process_ids().into_iter().filter_map(|pid| start_time_of(pid).map(|started| (pid, started))).collect();
                for &(pid, started) in &identities { signal_observed(pid, started, libc::SIGKILL); }
                reap_observed_children(&identities);
            }
        }
        struct Detached(u32, u64);
        impl Drop for Detached {
            fn drop(&mut self) {
                signal_observed(self.0, self.1, libc::SIGKILL);
                reap_observed_children(&[(self.0, self.1)]);
            }
        }
        let operator: u32 = std::env::var("RESOLUTE_GATE_OPERATOR_PID").unwrap().parse().unwrap();
        let operator_start: u64 = std::env::var("RESOLUTE_GATE_OPERATOR_START").unwrap().parse().unwrap();
        assert_eq!(start_time_of(operator), Some(operator_start));
        assert_ne!(stat_of(operator).unwrap().ppid, std::process::id());
        assert_eq!(stat_of(operator).unwrap().ppid, stat_of(std::process::id()).unwrap().ppid, "the operator control is not an independent sibling");
        assert_eq!(lineage_of(operator), Lineage::Operator, "the independent operator control was refused");
        let id = format!("detached-admission-{}", std::process::id());
        let _session = session_processes_scoped(&id);
        let _descendants = Descendants;
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "setsid env -u RESOLUTE_TOOL_OWNER sh -c 'echo $$; exec sleep 60' & read release"])
            .process_group(0).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        let mut root = super::gate_processes::Owned::adopt(spawn_owned(&mut command).unwrap());
        let root_pid = root.pid();
        assert!(registered_tools().iter().any(|(owner, tool)| owner == &id && tool.pid == root_pid && tool.cgroup.is_none()), "the fixture has a private tool cgroup");
        let output = root.take_stdout().unwrap();
        let (ready, identity) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let result = std::io::BufReader::new(output).read_line(&mut text).map(|_| text);
            let _ = ready.send(result);
        });
        let text = identity.recv_timeout(Duration::from_secs(5)).expect("the detached child never recorded its identity").unwrap();
        reader.join().unwrap();
        let pid = text.trim().parse::<u32>().unwrap();
        let detached = Detached(pid, start_time_of(pid).unwrap());
        let mut release = root.take_stdin().unwrap();
        release.write_all(b"ready\n").unwrap();
        drop(release);
        assert!(root.wait().unwrap().success());
        forget_child(root_pid);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let stat = stat_of(detached.0).unwrap();
            assert_eq!(stat.started, detached.1);
            if stat.ppid == std::process::id() {
                assert_eq!(stat.pgrp, detached.0, "the child did not detach its process group");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the detached child was not adopted");
            std::thread::sleep(Duration::from_millis(10));
        }
        let environment = std::fs::read(format!("/proc/{}/environ", detached.0)).unwrap();
        assert!(!environment.split(|byte| *byte == 0).any(|entry| entry.starts_with(b"RESOLUTE_TOOL_OWNER=")), "the detached child retained its marker");
        let lineage = lineage_of(detached.0);
        eprintln!("adopted peer {} start {} parent {} lineage {lineage:?}; independent operator {operator} start {operator_start} admitted", detached.0, detached.1, std::process::id());
        assert!(matches!(lineage, Lineage::SpawnedByThisDaemon { .. }), "the adopted marker-cleared child was not refused through daemon ancestry: {lineage:?}");
        assert!(!lineage.admits());
        assert_eq!(start_time_of(operator), Some(operator_start));
        assert_eq!(lineage_of(operator), Lineage::Operator);
        drop(detached);
        println!("detached admission measured: marker absent, private cgroup absent, adopted child refused, independent operator admitted");
    }

    #[test]
    fn an_ancestry_refusal_names_its_own_cause() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sandbox::kill::tests::ancestry_refusal_child", "--ignored", "--nocapture"])
            .env_remove("RESOLUTE_HOME")
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert!(child.status.success(), "{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
        assert!(String::from_utf8_lossy(&child.stdout).contains("both causes checked"), "the child run checked nothing: {}", String::from_utf8_lossy(&child.stdout));
    }

    #[test]
    #[ignore = "invoked in a process that holds no data root until it asks for one"]
    fn ancestry_refusal_child() {
        let no_root = "where Resolute is started with its data root";
        assert!(crate::storage::Layout::held_by_this_process().is_none(), "control: the child run already holds a data root");
        let unheld = super::inside_a_tool_tree().expect_err("a process holding no data root established tool ancestry");
        assert!(unheld.contains(no_root), "a process holding no data root was not told to run from its own terminal: {unheld}");
        let root = crate::storage::scratch::root().join(format!("ancestry-refusal-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        crate::storage::Layout::this_process_runs_on(&root);
        let vanished = super::ancestry_unreadable(std::io::Error::new(std::io::ErrorKind::NotFound, "the record was removed"));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!vanished.contains(no_root), "a record removed during the listing was reported as a missing data root: {vanished}");
        assert!(vanished.contains("retry"), "a record removed during the listing does not say to retry: {vanished}");
        println!("both causes checked");
    }

    #[test]
    fn an_mcp_source_server_is_named_as_one_and_not_as_a_sessions_tool() {
        let source = Lineage::Tool { session: "source-abc".to_string(), tool: 41, route: "the tool process itself".to_string() };
        let said = source.describe(42);
        assert!(said.contains("MCP source server") && !said.contains("of session"), "{said}");
        let tool = Lineage::Tool { session: "s_1".to_string(), tool: 41, route: "the tool process itself".to_string() };
        assert!(tool.describe(42).contains("of session `s_1`"), "control: a session's tool is not named as one");
    }

    #[test]
    fn a_later_registration_refreshes_the_same_process_metadata() {
        let id = format!("tool-registration-refresh-{}", crate::session::live::new_id());
        let _session = session_processes_scoped(&id);
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("30");
        let mut child = spawn_owned(&mut command).unwrap();
        let pid = child.id();
        register_child(pid);
        let expected = cgroup_of(pid).filter(|path| Some(path.as_str()) != own_cgroup().as_deref());
        {
            let mut registry = live().lock().unwrap_or_else(|error| error.into_inner());
            let tool = registry.get_mut(&id).unwrap().iter_mut().find(|tool| tool.pid == pid).unwrap();
            tool.cgroup = Some("unregistered-group".into());
        }
        register_child(pid);
        let actual = registered_tools().into_iter().filter(|(owner, tool)| owner == &id && tool.pid == pid).map(|(_, tool)| tool.cgroup).collect::<Vec<_>>();
        child.kill().unwrap();
        child.wait().unwrap();
        forget_child(pid);
        assert_eq!(actual, vec![expected], "late registration must refresh cgroup attribution without duplicating the process");
    }

    #[test]
    fn a_reused_numeric_pid_gets_its_current_registration() {
        let id = format!("tool-registration-{}", crate::session::live::new_id());
        let _session = session_processes_scoped(&id);
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        live().lock().unwrap_or_else(|error| error.into_inner()).entry(id.clone()).or_default().push(Tool { pid, started: Some(0), cgroup: None });
        register_child(pid);
        let lineage = lineage_of(pid);
        child.kill().unwrap();
        child.wait().unwrap();
        forget_child(pid);
        assert!(matches!(lineage, Lineage::Tool { session, tool, .. } if session == id && tool == pid), "a stale start identity suppressed the current registration");
    }

    #[test]
    fn an_owned_child_is_attributed_before_its_caller_registers_it() {
        let id = format!("tool-attribution-{}", crate::session::live::new_id());
        let _session = session_processes_scoped(&id);
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("30");
        let mut child = spawn_owned(&mut command).unwrap();
        let pid = child.id();
        let lineage = lineage_of(pid);
        register_child(pid);
        let registered = registered_tools().iter().filter(|(owner, tool)| owner == &id && tool.pid == pid).count();
        child.kill().unwrap();
        child.wait().unwrap();
        forget_child(pid);
        assert!(matches!(lineage, Lineage::Tool { session, tool, .. } if session == id && tool == pid));
        assert_eq!(registered, 1, "a caller registration duplicated the launch registration");
    }

    #[test]
    fn guarded_legacy_recovery_checks_the_identity_at_the_numeric_signal() {
        let launched = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let mut child = super::gate_processes::Owned::adopt(launched);
        let pid = child.pid();
        let started = super::start_time_of(pid).unwrap();
        let stopped = super::stop_without_process_handle(pid, started.wrapping_add(1));
        std::thread::sleep(std::time::Duration::from_millis(10));
        let survived = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        child.wait().unwrap();
        eprintln!("numeric recovery stale identity: survived={survived}, result={stopped:?}");
        assert!(matches!(stopped, Ok(false)) && survived, "the last lifetime check did not spare a stale identity");
    }

    #[test]
    fn a_kernel_without_process_handles_runs_tools_and_discloses_the_race() {
        const CHILD: &str = "RESOLUTE_GATE_NO_PIDFD";
        if std::env::var_os(CHILD).is_none() {
            for blocked in ["open", "send"] {
                for _ in 0..16 {
                    let child = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "sandbox::kill::tests::a_kernel_without_process_handles_runs_tools_and_discloses_the_race", "--nocapture"])
                        .env(CHILD, blocked).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
                    let done = super::gate_processes::Owned::adopt(child).output().unwrap();
                    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
                }
            }
            eprintln!("unsupported pidfd: syscall_variants=2 successful_launches=32");
            return;
        }
        let blocked = if std::env::var(CHILD).as_deref() == Ok("send") { libc::SYS_pidfd_send_signal } else { libc::SYS_pidfd_open };
        let code = [
            libc::sock_filter { code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16, jt: 0, jf: 0, k: 0 },
            libc::sock_filter { code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16, jt: 0, jf: 1, k: blocked as u32 },
            libc::sock_filter { code: (libc::BPF_RET | libc::BPF_K) as u16, jt: 0, jf: 0, k: libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32 },
            libc::sock_filter { code: (libc::BPF_RET | libc::BPF_K) as u16, jt: 0, jf: 0, k: libc::SECCOMP_RET_ALLOW },
        ];
        let program = libc::sock_fprog { len: code.len() as u16, filter: code.as_ptr() as *mut libc::sock_filter };
        // SAFETY: the isolated fixture installs a four-instruction filter held alive for this call.
        unsafe {
            assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
            assert_eq!(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program), 0);
        }
        let mut command = std::process::Command::new("sleep");
        command.arg("300");
        let mut child = spawn_owned(&mut command).expect("Linux without pidfd must still launch tools");
        let tool = process_identity(child.id());
        let notice = crate::sandbox::Degradation::Full.as_the_model_reads_it();
        struct Down;
        impl crate::setup::doctor::DaemonStatus for Down { fn running(&self) -> bool { false } }
        let survey = crate::install::requirements::Survey {
            arch: crate::install::requirements::Arch::X86_64, ram_bytes: Some(16 * 1024 * 1024 * 1024), free_disk_bytes: Some(100 * 1024 * 1024 * 1024),
            cores: 8, sse42: Some(true), kernel: crate::install::requirements::Kernel::probe(),
        };
        let report = crate::setup::doctor::check_with(&crate::storage::Layout::at("/tmp/pidfd-doctor"), &survey, &Down, None, None, true, &[]);

        signal_observed(child.id(), tool.started.unwrap().wrapping_add(1), libc::SIGKILL);
        std::thread::sleep(Duration::from_millis(10));
        let stale_identity_spared = child.try_wait().unwrap().is_none();
        kill_hard(&tool);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
        let stopped = child.try_wait().unwrap().is_some();
        if !stopped { let _ = child.kill(); let _ = child.wait(); }
        assert!(stale_identity_spared, "legacy signaling must reject a stale start identity");
        assert!(stopped, "legacy identity-checked signaling must stop the launched tool");
        assert!(report.render().contains("PID reuse"), "doctor must disclose the weaker cleanup guarantee");
        assert!(notice.contains("PID reuse"), "the session sandbox line must disclose the weaker cleanup guarantee: {notice}");

    }

    #[test]
    fn retired_background_markers_disappear_after_the_last_job_exits() {
        const CHILD: &str = "RESOLUTE_GATE_RETIRED_JOB";
        if std::env::var_os(CHILD).is_none() {
            let done = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::kill::tests::retired_background_markers_disappear_after_the_last_job_exits", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
            return;
        }
        for number in 0..32 {
            let id = format!("retired-job-{number}");
            let mut session = session_processes_scoped(&id);
            let mut command = std::process::Command::new("sleep");
            command.arg("300");
            let mut child = { let _background = background_launch_scoped(); spawn_owned(&mut command).unwrap() };
            register_child(child.id());
            session.release_owned_processes();
            assert!(child.try_wait().unwrap().is_none(), "normal end killed the background control");
            assert!(orphans().lock().unwrap().retired.values().any(|owner| owner == &id));
            child.kill().unwrap(); child.wait().unwrap(); forget_child(child.id());
            collect_orphans(None);
            let held = orphans().lock().unwrap();
            assert!(!held.retired.values().any(|owner| owner == &id), "finished job retained its session markers");
            assert!(held.background.is_empty() && held.finished.is_empty() && held.processes.is_empty());
        }
        eprintln!("retired background sessions: measured=32 retained=0");
    }

    #[test]
    fn a_group_record_is_not_attribution_after_its_root_left_the_group() {
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        become_subreaper().unwrap();
        let script = "import os,time
child=os.fork()
if child == 0:
 grandchild=os.fork()
 if grandchild == 0:
  print('orphan:'+str(os.getpid()),flush=True)
  time.sleep(300)
 os._exit(0)
os.waitpid(child,0)
os.setpgid(0,os.getpgid(os.getppid()))
print('moved',flush=True)
time.sleep(300)
";
        let mut command = std::process::Command::new("python3");
        command.args(["-c", script]).process_group(0).stdout(std::process::Stdio::piped());
        let mut root = command.spawn().unwrap();
        let tool = process_identity(root.id());
        let mut orphan = None;
        let mut moved = false;
        for line in std::io::BufReader::new(root.stdout.take().unwrap()).lines().take(2) {
            let line = line.unwrap();
            if let Some(pid) = line.strip_prefix("orphan:") { orphan = pid.parse::<u32>().ok(); }
            if line == "moved" { moved = true; }
        }
        let orphan = orphan.unwrap();
        let stat = stat_of(orphan).unwrap();
        let control = moved && stat.ppid == std::process::id() && stat.pgrp == root.id()
            && stat_of(root.id()).is_some_and(|root| root.pgrp != tool.pid);
        let attributed = matches!(lineage_against(orphan, &[("departed-group".to_string(), tool)]), Lineage::Tool { .. });
        signal_observed(orphan, stat.started, libc::SIGKILL);
        let _ = root.kill(); let _ = root.wait();
        reap_observed_children(&[(orphan, stat.started)]);
        eprintln!("departed group: adopted_orphan={orphan} original_group={} root_left={control} attributed={attributed}", stat.pgrp);
        assert!(control, "the root did not leave an adopted child in its original group");
        assert!(!attributed, "a process was attributed through a group its recorded root has left");
    }

    #[test]
    fn an_observed_process_handle_signals_only_its_observed_lifetime() {
        if process_identity_notice().is_some() {
            crate::enforcement::stood_down("pidfd lifetime signaling", Some("this host cannot open and signal process identity handles"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let mut child = std::process::Command::new("sleep").arg("300").spawn().unwrap();
        let started = start_time_of(child.id()).unwrap();
        let handle = observed_process(child.id(), started).expect("pidfd support must measure process identity here");
        signal_handle(&handle, libc::SIGTERM).unwrap();
        let status = child.wait().unwrap();
        let mut other = super::gate_processes::Owned::adopt(std::process::Command::new("sleep").arg("300").spawn().unwrap());
        let _ = signal_handle(&handle, libc::SIGKILL);
        signal_observed(other.pid(), start_time_of(other.pid()).unwrap().wrapping_add(1), libc::SIGKILL);
        std::thread::sleep(Duration::from_millis(100));
        let other_live = other.try_wait().unwrap().is_none();
        other.kill_hard();
        assert!(!status.success() && other_live, "the observed lifetime must receive a signal and a stale identity must spare another process");
    }

    #[test]
    fn a_record_without_identity_cannot_attribute_a_process_or_its_children() {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("sleep");
        command.arg("300").process_group(0);
        let child = super::gate_processes::Owned::adopt(command.spawn().unwrap());
        let pid = child.pid();
        let tool = Tool { pid, started: None, cgroup: None };
        let attributed = matches!(lineage_against(pid, &[("unknown-root".to_string(), tool.clone())]), Lineage::Tool { .. });
        let descendants = descendants_of(&[tool]);
        child.kill_hard();
        assert!(!attributed && descendants.is_empty(), "an unidentified table row attributed a live process by its numeric PID: attributed={attributed} descendants={descendants:?}");
    }

    #[test]
    fn a_tool_without_an_observed_identity_cannot_signal_a_process() {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("sleep");
        command.arg("300").process_group(0);
        let mut child = super::gate_processes::Owned::adopt(command.spawn().unwrap());
        let tool = Tool { pid: child.pid(), started: None, cgroup: None };
        signal_tree(&tool, libc::SIGKILL);
        std::thread::sleep(Duration::from_millis(100));
        let survived = child.try_wait().unwrap().is_none();
        child.kill_hard();
        assert!(survived, "a record with no observed start time killed a process selected only by its PID");
    }

    #[test]
    fn session_tables_return_to_their_baseline_after_each_ending() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sandbox::kill::tests::session_tables_child", "--ignored", "--nocapture"])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let done = super::gate_processes::Owned::adopt(child).output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&done.stderr));
        assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    }

    #[test]
    #[ignore = "invoked with isolated process tables"]
    fn session_tables_child() {
        use std::os::unix::process::CommandExt;
        let sizes = || {
            let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
            (live().lock().unwrap_or_else(|err| err.into_inner()).len(), held.owners.len(), held.retired.len(), held.processes.len(), held.held.len(), held.finished.len(), held.background.len(), stopped_here().lock().unwrap_or_else(|err| err.into_inner()).len())
        };
        let before = sizes();
        let mut failures = Vec::new();
        for ending in ["finished", "background-finished", "killed", "refused", "daemon-stop", "resumed"] {
            let mut retained = 0;
            let mut incomplete = 0;
            let mut held_at_shutdown = 0;
            for number in 0..64 {
                let id = format!("session-table-{}-{ending}-{number}", std::process::id());
                {
                    let mut session = session_processes_scoped(&id);
                    let _background = (ending == "background-finished").then(background_launch_scoped);
                    let mut command = std::process::Command::new(if ending == "refused" { "/no-such-tool" } else { "/bin/sh" });
                    command.args(["-c", match ending { "finished" => "sleep 30 & exit 0", "resumed" | "background-finished" => "exit 0", _ => "exec sleep 30" }]).process_group(0);
                    match spawn_owned(&mut command) {
                        Ok(mut child) => {
                            register_child(child.id());
                            match ending {
                                "finished" | "background-finished" | "resumed" => {},
                                "killed" => { kill_tree(&id); },
                                "daemon-stop" => { terminate_all_live(Duration::ZERO); },
                                _ => panic!("a refused launch started"),
                            }
                            child.wait().unwrap();
                            if ending == "resumed" {
                                forget_child(child.id());
                                terminate_tree(&id, Duration::ZERO);
                                own_processes_as(&id);
                                assert!(orphans().lock().unwrap_or_else(|err| err.into_inner()).retired.values().any(|owner| owner == &id), "the resume control did not retire its old marker");
                                let mut again = std::process::Command::new("/bin/sh");
                                again.args(["-c", "exit 0"]).process_group(0);
                                let mut again = spawn_owned(&mut again).unwrap();
                                register_child(again.id());
                                again.wait().unwrap();
                                forget_child(again.id());
                            }
                            if ending == "daemon-stop" {
                                let mut late = std::process::Command::new("/bin/sh");
                                late.args(["-c", "exit 0"]);
                                assert_eq!(spawn_owned(&mut late).unwrap_err().kind(), std::io::ErrorKind::Interrupted, "shutdown reopened a held worker's launches");
                                if sizes() != before { held_at_shutdown += 1; }
                            }
                            if ending != "killed" { forget_child(child.id()); }
                        }
                        Err(why) => assert_eq!(ending, "refused", "{why}"),
                    }
                    session.release_owned_processes();
                    if sizes() != before { incomplete += 1; }
                }
                if sizes() != before { retained += 1; }
            }
            eprintln!("session_tables: ending={ending} sessions=64 retained_sessions={retained} incomplete_sessions={incomplete} retained_at_shutdown={held_at_shutdown} tables={:?}", sizes());
            if retained != 0 || incomplete != 0 || held_at_shutdown != 0 { failures.push(format!("{ending}: retained={retained} incomplete={incomplete} held_at_shutdown={held_at_shutdown}")); }
        }
        assert!(failures.is_empty(), "session table cleanup failed: {failures:?}");
    }

    #[test]
    fn an_exited_tool_root_is_not_counted_as_a_forced_kill() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let mut failures = Vec::new();
        for exited in [true, false] {
            let id = format!("exited-tool-{}-{:?}-{exited}", std::process::id(), std::thread::current().id());
            let _session = session_processes_scoped(&id);
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", if exited { "exit 0" } else { "trap '' TERM; exec sleep 30" }]).process_group(0);
            let mut child = spawn_owned(&mut command).unwrap();
            let registered = registered_child_scoped(child.id());
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let ready = if exited { stat_of(child.id()).is_some_and(|stat| stat.exited) } else {
                    std::fs::read_to_string(format!("/proc/{}/status", child.id())).ok()
                        .and_then(|text| text.lines().find_map(|line| line.strip_prefix("SigIgn:")).and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok()))
                        .is_some_and(|mask| mask & (1u64 << (libc::SIGTERM - 1)) != 0)
                };
                if ready { break; }
                assert!(std::time::Instant::now() < deadline, "the tool root did not reach its control state");
                std::thread::sleep(Duration::from_millis(10));
            }
            let forced = terminate_tree(&id, Duration::from_millis(50));
            let status = child.wait().unwrap();
            drop(registered);
            eprintln!("tool_root: already_exited={exited} reported_forced={forced} waited_successfully={} signal={:?}", status.success(), status.signal());
            if exited { assert!(status.success(), "the exited control root was not waited successfully"); }
            else { assert_eq!(status.signal(), Some(libc::SIGKILL), "the ignored-SIGTERM control was not forcibly killed"); }
            if forced != (if exited { 0 } else { 1 }) { failures.push((exited, forced)); }
        }
        assert!(failures.is_empty(), "exited roots and roots requiring SIGKILL were counted incorrectly: {failures:?}");
    }

    #[test]
    fn a_finished_owner_cannot_remove_the_tables_of_a_resumed_worker() {
        use std::os::unix::process::CommandExt;
        let id = format!("resumed-owner-{}-{:?}", std::process::id(), std::thread::current().id());
        let mut finished = session_processes_scoped(&id);
        let mut first = std::process::Command::new("/bin/sh");
        first.args(["-c", "exit 0"]);
        let mut first = spawn_owned(&mut first).unwrap();
        register_child(first.id());
        first.wait().unwrap();
        forget_child(first.id());
        finished.release_owned_processes();
        let (ready, waiting) = std::sync::mpsc::channel();
        let (go, resumed) = std::sync::mpsc::channel();
        let key = id.clone();
        let worker = std::thread::spawn(move || {
            let _session = session_processes_scoped(&key);
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "exec sleep 30"]).process_group(0);
            let mut child = spawn_owned(&mut command).unwrap();
            register_child(child.id());
            ready.send(()).unwrap();
            resumed.recv().unwrap();
            let registered = registered_tools().iter().any(|(owner, tool)| owner == &key && tool.pid == child.id());
            let closed = this_thread_is_told_to_stop();
            terminate_tree(&key, Duration::ZERO);
            child.wait().unwrap();
            forget_child(child.id());
            assert!(registered && !closed, "the completed owner's drop closed or erased the resumed worker");
        });
        waiting.recv().unwrap();
        drop(finished);
        go.send(()).unwrap();
        worker.join().unwrap();
        eprintln!("resumed owner: completed lifetime dropped while another worker owned the same session; new registration kept");
    }

    #[test]
    fn a_canceled_worker_arriving_after_session_cleanup_leaves_no_owner_entry() {
        for attempt in 0..64 {
            let id = format!("late-worker-{}-{:?}-{attempt}", std::process::id(), std::thread::current().id());
            { let _session = session_processes_scoped(&id); }
            let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let key = id.clone();
            std::thread::spawn(move || {
                let _owner = own_processes_scoped(&key);
                let _cancel = cancel_processes_scoped(Some(flag));
                let mut command = std::process::Command::new("/bin/sh");
                command.args(["-c", "exit 0"]);
                assert_eq!(spawn_owned(&mut command).unwrap_err().kind(), std::io::ErrorKind::Interrupted);
            }).join().unwrap();
            let held = orphans().lock().unwrap_or_else(|err| err.into_inner());
            let remains = held.owners.contains_key(&id) || held.retired.values().any(|owner| owner == &id)
                || live().lock().unwrap_or_else(|err| err.into_inner()).contains_key(&id)
                || stopped_here().lock().unwrap_or_else(|err| err.into_inner()).contains(&id);
            assert!(!remains, "a canceled late worker recreated the completed session's tables");
        }
        eprintln!("late_worker: canceled_launches_refused=64 session_entries_remain=false");
    }

    #[test]
    fn a_job_stop_does_not_wait_out_the_grace_for_an_exited_shell() {
        use std::os::unix::process::CommandExt;
        let session = format!("s_job_grace_{}", std::process::id());
        let _owner = own_processes_scoped(&session);
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("30").process_group(0);
        let mut child = spawn_owned(&mut command).unwrap();
        let started = std::time::Instant::now();
        terminate_job_tree(&process_identity(child.id()), None);
        let took = started.elapsed();
        let status = child.wait().unwrap();
        forget_child(child.id());
        assert!(!status.success(), "the stopped job finished normally");
        assert!(took < Duration::from_millis(1500), "an exited shell held its job stop for {took:?}");
    }

    #[test]
    fn a_resumed_session_keeps_its_new_children_and_reaps_children_from_its_stopped_run() {
        use std::io::BufRead;
        let id = "reaper-resumed-session";
        let _scope = own_processes_scoped(id);
        own_processes_as(id);
        let mut seed_command = std::process::Command::new("/bin/sleep");
        seed_command.arg("0.01");
        let mut seed = spawn_owned(&mut seed_command).unwrap();
        let marker = seed_command.get_envs().find(|(key, _)| *key == std::ffi::OsStr::new(PROCESS_OWNER)).unwrap().1.unwrap().to_os_string();
        seed.wait().unwrap();
        forget_child(seed.id());
        terminate_tree(id, Duration::ZERO);
        own_processes_as(id);
        let dir = crate::storage::scratch::root().join(format!("reaper-resume-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let release = dir.join("release");
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", &format!(
            "setsid sleep 30 >/dev/null 2>&1 & echo $!; {PROCESS_OWNER}=\"$FINISHED_TOOL_OWNER\" setsid sleep 30 >/dev/null 2>&1 & echo $!; for attempt in $(seq 1 3000); do [ -f '{}' ] && break; sleep 0.01; done", release.display()
        )]).env("FINISHED_TOOL_OWNER", marker).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        let mut root = spawn_owned(&mut command).unwrap();
        register_child(root.id());
        let mut lines = std::io::BufReader::new(root.stdout.take().unwrap()).lines();
        let fresh: u32 = lines.next().unwrap().unwrap().parse().unwrap();
        let old: u32 = lines.next().unwrap().unwrap().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let fresh_start = start_time_of(fresh);
        let old_start = start_time_of(old);
        let controlled = stat_of(fresh).is_some_and(|stat| stat.ppid == root.id()) && stat_of(old).is_some_and(|stat| stat.ppid == root.id());
        std::fs::write(&release, "ready").unwrap();
        root.wait().unwrap();
        forget_child(root.id());
        std::thread::sleep(Duration::from_millis(300));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while still_running(old) && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        let old_gone = !still_running(old);
        let new_live = std::fs::read_to_string(format!("/proc/{fresh}/stat")).is_ok_and(|stat| stat.rsplit_once(')').is_some_and(|(_, fields)| fields.split_whitespace().next() != Some("Z")));
        terminate_tree(id, Duration::from_millis(100));
        for (pid, started) in [(fresh, fresh_start), (old, old_start)] {
            let Some(started) = started else { continue; };
            signal_observed(pid, started, libc::SIGKILL);
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while stat_of(pid).is_some_and(|stat| stat.started == started && stat.ppid == std::process::id()) && std::time::Instant::now() < deadline {
                let mut status = 0;
                // SAFETY: the fixture root exited; only its recorded child, adopted by this process and still matching its start identity, is waited on.
                unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG); }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let cleaned = !still_running(fresh) && !still_running(old);
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("resumed_session: live_controls={controlled} new_run_live={new_live} stopped_run_reaped={old_gone} cleanup_reaped={cleaned}");
        assert!(controlled, "both pre-completion child controls were not established");
        assert!(new_live, "a resumed session's child was ended by its earlier stop");
        assert!(old_gone, "a resumed session reopened the stopped run's child reach");
        assert!(cleaned, "the resumed session cleanup left a child process entry");
    }

    #[test]
    fn a_late_registration_without_a_cancellation_flag_does_not_reopen_a_stopped_session() {
        let id = "reaper-closed-registration";
        let _scope = own_processes_scoped(id);
        own_processes_as(id);
        terminate_tree(id, Duration::ZERO);
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        register_child(child.id());
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
        let ended = child.try_wait().unwrap().is_some();
        let _ = child.kill();let _ = child.wait();
        forget_child(child.id());
        eprintln!("closed_registration: no_cancellation_flag=true late_child_ended={ended}");
        assert!(ended, "a stopped session's late registration kept its process alive");
    }


    #[test]
    fn a_session_reap_leaves_other_sessions_and_unattributed_children_alone() {
        let first = "kill-tree-reap-isolation-first";
        let second = "kill-tree-reap-isolation-second";
        let mut one = {
            let _owner = own_processes_scoped(first);
            let mut command = std::process::Command::new("/bin/sleep");
            command.arg("30");
            let child = spawn_owned(&mut command).unwrap();
            register_child(child.id());
            child
        };
        let mut two = {
            let _owner = own_processes_scoped(second);
            let mut command = std::process::Command::new("/bin/sleep");
            command.arg("30");
            let child = spawn_owned(&mut command).unwrap();
            register_child(child.id());
            child
        };
        let mut unrelated = std::process::Command::new("/bin/sleep").arg("0.03").env(PROCESS_OWNER, "not-a-held-owner").spawn().unwrap();
        terminate_tree(first, Duration::from_millis(100));
        let one_status = one.try_wait().unwrap();
        let two_lived = two.try_wait().unwrap().is_none();
        let unrelated_status = unrelated.wait();
        let _ = one.kill();let _ = one.wait();
        { let _owner = own_processes_scoped(first);forget_child(one.id()); }
        let _ = two.kill();let _ = two.wait();
        { let _owner = own_processes_scoped(second);forget_child(two.id()); }
        eprintln!("session_reap_isolation: selected_exited={} other_session_live={two_lived} unrelated_child_wait_owned={}", one_status.is_some(), unrelated_status.is_ok());
        assert!(one_status.is_some(), "the selected session's process remained");
        assert!(two_lived, "a different session's process was stopped");
        assert!(unrelated_status.is_ok_and(|status| status.success()), "the reaper stole an unrelated command's exit status");
    }

    #[test]
    fn a_tool_cgroup_names_the_daemon_that_made_it() {
        assert_eq!(owner_of_a_tool_cgroup("resolute-4321-7"), Some(4321));
        assert_eq!(owner_of_a_tool_cgroup("resolute-4321-7-8"), Some(4321));
        assert_eq!(
            owner_of_a_tool_cgroup("something-else-4321-7"),
            None,
            "a directory nothing of ours made must not be read as one of our tool cgroups"
        );
        assert_eq!(
            owner_of_a_tool_cgroup("resolute-not-a-number-7"),
            None,
            "a name whose owner is not a number must not be swept on a guess"
        );
        assert_eq!(
            owner_of_a_tool_cgroup("resolute-4321"),
            None,
            "a name with no counter is not the shape create makes, so it is not ours to kill"
        );
    }

    #[test]
    fn a_cgroup_of_a_daemon_that_is_still_running_is_left_alone() {
        let us = std::process::id();
        assert_eq!(
            ours_to_sweep(&format!("resolute-{us}-1"), us),
            Some(false),
            "a starting daemon would sweep its own tool cgroups, killing the work it just began"
        );
        assert_eq!(
            ours_to_sweep(&format!("resolute-{us}-1"), us + 1),
            Some(false),
            "a daemon would sweep the tool cgroups of another daemon that is still running, \
             killing a live session's work on the same machine"
        );
        assert_eq!(
            ours_to_sweep("resolute-0-1", us),
            Some(true),
            "a cgroup whose owner is gone is not swept, so a tool orphaned by a daemon that \
             died outright runs on forever"
        );
        assert_eq!(
            ours_to_sweep("not-one-of-ours-0-1", us),
            None,
            "a directory nothing of ours made is judged rather than ignored"
        );
    }

    #[test]
    fn this_process_is_running_and_a_pid_that_cannot_exist_is_not() {
        assert!(
            still_running(std::process::id()),
            "this process reads as gone, so every cgroup would be swept as abandoned"
        );
        assert!(
            !still_running(0),
            "a pid that cannot name a process reads as running, so nothing would ever be swept"
        );
    }

    #[test]
    fn the_sweep_reports_what_it_killed_and_what_it_could_not() {
        let plain = super::what_the_sweep_did(3, 0, 2);
        assert!(
            plain.contains('3') && plain.contains('2'),
            "the line does not carry the counts, so an operator cannot tell a sweep that did \
             something from one that did nothing: {plain}"
        );
        assert!(
            !plain.contains("would not take the kill"),
            "a sweep that met no refusal reports one anyway: {plain}"
        );

        let refused = super::what_the_sweep_did(1, 4, 0);
        assert!(
            refused.contains('4') && refused.contains("still running"),
            "cgroups that would not take the kill are not reported, so the operator is told \
             the tools stopped when they did not: {refused}"
        );
        assert_ne!(
            plain, refused,
            "the same line is written whether or not a kill was refused"
        );
    }

    #[test]
    fn the_sweep_says_what_it_did_even_where_no_cgroup_is_delegated() {
        let said = reap_what_a_departed_daemon_left(std::process::id());
        assert!(
            said.starts_with("start: "),
            "the sweep's line does not name the moment it belongs to: {said}"
        );
        assert!(
            said.contains("cgroup"),
            "the sweep's line does not say what it swept or why it could not: {said}"
        );
    }

    #[test]
    fn the_operators_daemon_max_caps_a_tool_argument() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-wallcap-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join(".resolute")).unwrap();
        std::fs::write(
            dir.join(".resolute/config.toml"),
            "[limits]\ntool_wall_time_max_secs = 45\n",
        )
        .unwrap();

        assert_eq!(configured_daemon_max(&dir), Duration::from_secs(45));
        assert_eq!(
            tool_timeout_in(&dir, "Bash", Some(3600)),
            Duration::from_secs(45),
            "a tool argument climbed past the operator's own ceiling"
        );
        let plain = dir.with_extension("elsewhere");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(
            tool_timeout_in(&plain, "Bash", Some(3600)),
            EXEC_TOOL_WALL_TIME,
            "a requested Bash timeout passed the default ceiling"
        );

        let _ = std::fs::remove_dir_all(&plain);
        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;

    #[test]
    fn kill_lands_in_killed_and_end_lands_in_completed() {
        assert_eq!(Trigger::OperatorKill.final_state(), State::Killed);
        assert_eq!(Trigger::OperatorEnd.final_state(), State::Completed);
    }

    #[test]
    fn every_trigger_carries_its_own_transition_reason() {
        for trigger in [
            Trigger::OperatorEnd,
            Trigger::OperatorKill,
            Trigger::TaskComplete,
        ] {
            let word = trigger.transition_reason().as_str();
            assert!(
                crate::session::state::Reason::parse(word).is_some(),
                "{word} is not one of the declared reasons"
            );
            assert!(
                crate::session::state::transition(State::Running, trigger.final_state()).is_ok(),
                "there is no running -> {} transition",
                trigger.final_state()
            );
        }
    }

    #[test]
    fn end_closes_immediately_only_when_nothing_is_in_flight() {
        assert_eq!(end_timing(State::WaitingUserInput), EndTiming::Immediate);
        for state in [State::Running, State::WaitingPermission] {
            assert_eq!(end_timing(state), EndTiming::AtNextTurnBoundary, "{state}");
        }
    }

    #[test]
    fn the_disconnect_notice_says_how_to_get_back() {
        let notice = disconnect_notice("s_9f2c");
        assert!(notice.contains("continues running"));
        assert!(notice.contains("resolute attach s_9f2c"));
        assert!(!notice.contains("kill"), "a disconnect is not a kill");
    }

    #[test]
    fn the_tool_wall_time_is_the_declared_one() {
        assert_eq!(TOOL_WALL_TIME, Duration::from_secs(30));
    }

    #[test]
    fn the_model_turn_bound_belongs_to_the_config_key_and_not_to_this_module() {
        let field = crate::config::schema::lookup(crate::config::schema::ROOT, "model_timeout_sec")
            .expect("the config table declares it");
        assert!(field.default.is_none(), "an unwritten model limit must stay unset");
    }

    #[test]
    fn a_tool_timeout_is_a_failed_result_and_not_a_dead_session() {
        assert_eq!(TOOL_TIMEOUT_ERROR, "timeout");
    }

    #[test]
    fn a_tool_cannot_extend_its_own_timeout_past_the_daemon_cap() {
        let manifest = Duration::from_secs(30);
        let cap = Duration::from_secs(120);

        let longer = effective_tool_timeout(manifest, Some(Duration::from_secs(600)), cap);
        assert_eq!(longer, cap, "an argument cannot exceed the cap");

        let shorter = effective_tool_timeout(manifest, Some(Duration::from_secs(5)), cap);
        assert_eq!(
            shorter,
            Duration::from_secs(5),
            "a shorter argument is honored"
        );

        let none = effective_tool_timeout(manifest, None, cap);
        assert_eq!(none, cap, "only the configured cap supplies a hard default");
    }

    #[test]
    fn a_manifest_over_the_cap_is_also_capped() {
        let capped =
            effective_tool_timeout(Duration::from_secs(900), None, Duration::from_secs(60));
        assert_eq!(capped, Duration::from_secs(60));
    }

    #[test]
    fn the_tool_timeout_error_string_is_the_declared_one() {
        assert_eq!(TOOL_TIMEOUT_ERROR, "timeout");
    }

    #[test]
    fn the_cleanup_sequence_is_the_declared_order() {
        assert_eq!(CLEANUP_STEPS.len(), 7);
        assert!(CLEANUP_STEPS[0].contains("SIGTERM"));
        assert!(CLEANUP_STEPS[2].contains("SIGKILL"));
        assert_eq!(SIGKILL_GRACE, Duration::from_secs(5));
    }

    #[test]
    fn the_log_is_flushed_after_the_process_tree_is_down() {
        let sigkill = CLEANUP_STEPS
            .iter()
            .position(|s| s.contains("SIGKILL"))
            .unwrap();
        let flush = CLEANUP_STEPS
            .iter()
            .position(|s| s.contains("flush and close the event log"))
            .unwrap();
        assert!(sigkill < flush);
    }

    #[test]
    fn meta_json_is_updated_last() {
        let flush = CLEANUP_STEPS
            .iter()
            .position(|s| s.contains("flush and close the event log"))
            .unwrap();
        let meta = CLEANUP_STEPS
            .iter()
            .position(|s| s.contains("meta.json"))
            .unwrap();
        assert!(flush < meta);
        assert_eq!(meta, CLEANUP_STEPS.len() - 1);
    }

    #[test]
    fn canaries_survive_the_session_and_the_operator_is_told() {
        let notice = canary_notice(2).unwrap();
        assert!(notice.contains("2 canaries"));
        assert!(notice.contains("resolute canary list"));
    }

    #[test]
    fn no_canary_notice_when_there_were_none() {
        assert_eq!(canary_notice(0), None);
    }

    #[test]
    fn a_halt_leaves_a_state_that_has_a_name() {
        assert!(Trigger::OperatorKill.final_state().is_terminal());
        assert!(Trigger::OperatorEnd.final_state().is_terminal());
        assert!(!State::Detached.is_terminal());
    }

    #[test]
    fn only_the_daemons_own_uid_may_issue_commands() {
        assert!(uid_permitted(1000, 1000));
        assert!(!uid_permitted(1001, 1000));
        assert!(!uid_permitted(0, 1000), "not even root");
    }

    fn unconfigured() -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-nolimits-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_unconfigured_bash_request_stays_under_the_default_ceiling() {
        assert_eq!(
            tool_timeout_in(&unconfigured(), "Bash", Some(3600)),
            EXEC_TOOL_WALL_TIME,
            "a requested Bash timeout passed the default ceiling"
        );
    }

    #[test]
    fn the_bash_default_has_no_hard_limit() {
        assert_eq!(
            tool_timeout_in(&unconfigured(), "Bash", None),
            Duration::ZERO
        );
        assert_eq!(
            tool_timeout_in(&unconfigured(), "Bash", Some(5)),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn a_zero_argument_is_a_mistake_and_not_an_instant_kill() {
        assert_eq!(
            tool_timeout_in(&unconfigured(), "Bash", Some(0)),
            MIN_TOOL_WALL_TIME
        );
    }

    #[test]
    fn an_unknown_tool_has_no_unrequested_deadline() {
        assert_eq!(
            tool_timeout_in(&unconfigured(), "NotATool", None),
            Duration::ZERO
        );
    }

    #[test]
    fn the_default_resource_table_and_the_kill_switch_agree_by_construction() {
        assert_eq!(
            crate::sandbox::policy::DEFAULT_LIMITS.wall_time_secs,
            TOOL_WALL_TIME.as_secs()
        );
    }

    fn registered(session: &str) -> usize {
        live()
            .lock()
            .unwrap()
            .get(session)
            .map(Vec::len)
            .unwrap_or(0)
    }

    #[test]
    fn a_process_registered_after_the_kill_sweep_is_reaped() {
        use std::os::unix::process::CommandExt;
        for stopped in [false, true] {
            let id = if stopped { "late-process-stopped" } else { "late-process-control" };
            let _owner = own_processes_scoped(id);
            let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let _cancellation = cancel_processes_scoped(Some(flag.clone()));
            let mut child = std::process::Command::new("/bin/sleep")
                .arg("30").process_group(0).spawn().unwrap();
            assert!(child.try_wait().unwrap().is_none(), "the process control never started");
            if stopped {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                assert_eq!(kill_tree(id), 0, "the fixture registered the process too soon");
            }
            register_child(child.id());
            let count = registered(id);
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while stopped && child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            let survived = child.try_wait().unwrap().is_none();
            if !stopped { kill_tree(id); }
            let _ = child.kill();
            child.wait().unwrap();
            forget_child(child.id());
            eprintln!("stopped={stopped} registered={count} survived={survived}");
            if stopped {
                assert!(!survived, "a late registered process survived the completed kill sweep");
                assert_eq!(count, 0, "a canceled process was admitted to the live map");
            } else {
                assert!(survived, "registration killed the uncanceled control");
                assert_eq!(count, 1, "the uncanceled control was not registered");
            }
        }
    }

    #[test]
    fn killing_a_session_terminates_a_tool_that_is_still_running() {
        const SESSION: &str = "kill-tree-running";
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&finished);

        let worker = std::thread::spawn(move || {
            own_processes_as(SESSION);
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "sleep 60"]);
            let _ = crate::sandbox::run::bounded(
                command,
                Duration::from_secs(60),
                &crate::security::egress::Allowlist::default(),
            );
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while registered(SESSION) == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the tool subprocess was never registered against its session"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let started = std::time::Instant::now();
        let forced = terminate_tree(SESSION, SIGKILL_GRACE);
        assert_eq!(
            forced, 0,
            "sleep exits on SIGTERM; nothing should need SIGKILL"
        );

        worker.join().expect("the tool thread");
        let took = started.elapsed();
        assert!(
            took < Duration::from_secs(10),
            "the kill returned but the tool call took {took:?} — the process \
             group is not being signaled, so a grandchild is still holding the \
             pipes open"
        );
        assert!(
            finished.load(std::sync::atomic::Ordering::SeqCst),
            "the tool call must return once its process is gone, not hang for its \
             full wall time"
        );
        assert_eq!(registered(SESSION), 0, "the tree is not left behind");
    }

    #[test]
    fn a_stop_reaps_a_double_forked_setsid_grandchild_of_a_tool() {
        const SESSION: &str = "kill-tree-reap-orphan";
        let base = std::env::var_os("RESOLUTE_GATE_SCRATCH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(crate::storage::scratch::root);
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = base.join(format!(
            "reap-orphan-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let orphan_file = dir.join("orphan.pid");
        let script = format!(
            "setsid sh -c 'echo $$ > {0}; exec sleep 120' & echo up; exec sleep 120",
            orphan_file.display()
        );
        let project = dir.clone();
        let worker = std::thread::spawn(move || {
            own_processes_as(SESSION);
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", &script]).current_dir(&project);
            let _ = crate::sandbox::run::bounded(
                command,
                Duration::from_secs(120),
                &crate::security::egress::Allowlist::default(),
            );
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let orphan = loop {
            if let Ok(text) = std::fs::read_to_string(&orphan_file)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                break pid;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the double-forked grandchild never recorded its pid"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(
            alive(orphan),
            "the grandchild was not running before the reap"
        );
        let in_a_group_of_its_own = stat_of(orphan).map(|s| s.pgrp) == Some(orphan);
        let in_no_registered_tools_group = registered_tools()
            .iter()
            .all(|(_, tool)| Some(tool.pid) != stat_of(orphan).map(|s| s.pgrp));
        assert!(
            in_a_group_of_its_own || in_no_registered_tools_group,
            "the grandchild is still in a process group the reap signals directly, so whether \
             the cgroup sweep reaches it is not what this measures"
        );
        terminate_tree(SESSION, SIGKILL_GRACE);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline && alive(orphan) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let survived = alive(orphan);
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &orphan.to_string()])
            .status();
        let _ = worker.join();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !survived,
            "a double-forked setsid grandchild {orphan} survived the reap of its session's tools, so a tool escaped the stop by leaving its process group; the reap has to reach past the group, through the tool's observed descendants or its cgroup"
        );
    }

    #[test]
    fn a_reaped_child_is_forgotten_so_its_pid_is_never_signaled_again() {
        const SESSION: &str = "kill-tree-reaped";
        std::thread::spawn(|| {
            own_processes_as(SESSION);
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "exit 0"]);
            let _ = crate::sandbox::run::bounded(
                command,
                Duration::from_secs(30),
                &crate::security::egress::Allowlist::default(),
            );
        })
        .join()
        .expect("the tool thread");

        assert_eq!(
            registered(SESSION),
            0,
            "a child that exited on its own must not still be in the tree — the \
             kernel reuses pids and the next kill would signal a stranger"
        );
        assert_eq!(terminate_tree(SESSION, SIGKILL_GRACE), 0);
    }

    #[test]
    fn a_thread_that_owns_no_session_registers_nothing() {
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        register_child(pid);
        let admitted = registered_tools().iter().any(|(_, tool)| tool.pid == pid);
        let _ = child.kill();let _ = child.wait();
        forget_child(pid);
        assert!(!admitted, "a thread with no session admitted its child to a session's tool map");
    }

    #[test]
    fn every_exec_class_tool_declares_a_wall_time_of_its_own() {
        let exec_tools: Vec<&str> = crate::tools::NATIVE
            .iter()
            .map(|t| t.name)
            .filter(|name| super::super::manifest::native(name).is_some_and(|p| p.exec.can_exec))
            .collect();
        assert!(
            exec_tools.contains(&"Bash") && exec_tools.contains(&"Orchestrate"),
            "the derivation found no exec tools it should have, so it is asking \
             the wrong question: {exec_tools:?}"
        );
        for tool in exec_tools {
            let declared = super::super::manifest::native(tool)
                .unwrap_or_else(|| panic!("{tool} has no manifest"))
                .resources
                .wall_time_secs;
            assert!(
                declared > TOOL_WALL_TIME.as_secs(),
                "{tool} inherits the 30s default, which is shorter than the work it does"
            );
            const ABOVE_THE_DAEMON_MAX: &[&str] = &["Orchestrate"];
            if !ABOVE_THE_DAEMON_MAX.contains(&tool) {
                assert!(
                    declared <= DAEMON_MAX_TOOL_WALL_TIME.as_secs(),
                    "{tool} declares more than the daemon will ever allow, and is \
                     not one of the tools that argues for it"
                );
            }
        }
        let exempt = "Orchestrate";
        let declared = super::super::manifest::native(exempt)
            .expect("the manifest exists")
            .resources
            .wall_time_secs;
        assert!(
            declared > DAEMON_MAX_TOOL_WALL_TIME.as_secs(),
            "{exempt} is exempted from the daemon maximum and no longer exceeds \
             it, so the exemption is stale"
        );
    }
}

#[cfg(test)]
mod disk_census_tests {
    #[test]
    fn an_unreadable_process_population_never_becomes_an_empty_census() {
        let root = crate::storage::scratch::root().join(format!("disk-population-{}", crate::session::live::new_id()));
        let daemon = std::process::id();
        for path in [root.join(format!("{daemon}/task/{daemon}")),root.join("7/task/7"),root.join("7/environ")] { std::fs::create_dir_all(path).unwrap(); }
        std::fs::write(root.join(format!("{daemon}/task/{daemon}/children")),"7").unwrap();
        std::fs::write(root.join("7/task/7/children"),"").unwrap();
        let fields = std::iter::once("S".to_string()).chain((1..20).map(|n| match n { 1=>daemon.to_string(),19=>"42".into(),_=>"1".into() })).collect::<Vec<_>>().join(" ");
        std::fs::write(root.join("7/stat"),format!("7 (tool) {fields}")).unwrap();
        let tool = super::Tool {pid:7,started:Some(42),cgroup:None};
        std::fs::write(root.join("7/status"),"Name: tool\nVmSize: 100 kB\n").unwrap();
        super::DISK_PROC_ROOT.with(|held|held.replace(Some(root.clone())));
        let unread = super::disk_processes_checked(&tool);
        std::fs::write(root.join("7/status"),"Name: tool\n").unwrap();
        let exiting = super::disk_processes_checked(&tool);
        std::fs::remove_dir(root.join("7/environ")).unwrap();
        std::fs::write(root.join("7/environ"),"").unwrap();
        let live = super::disk_processes_checked(&tool);
        let unidentified = super::disk_processes_checked(&super::Tool { started:None, ..tool.clone() });
        std::fs::remove_file(root.join("7/stat")).unwrap();
        let exited = super::disk_processes_checked(&tool);
        super::DISK_PROC_ROOT.with(|held|held.replace(None));
        std::fs::remove_dir_all(root).unwrap();
        assert!(unread.is_err());
        assert_eq!(exiting.unwrap(),vec![7]);
        assert_eq!(live.unwrap(),vec![7]);
        assert!(unidentified.is_err());
        assert!(exited.unwrap().is_empty());
    }

    #[test]
    fn an_unreadable_process_identity_is_not_an_exit() {
        let root = crate::storage::scratch::root().join(format!("disk-census-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("7")).unwrap();
        std::fs::write(root.join("7/stat"), "incomplete").unwrap();
        assert!(super::checked_stat_at(&root,7).is_err());
        std::fs::remove_file(root.join("7/stat")).unwrap();
        assert!(super::checked_stat_at(&root,7).unwrap().is_none());
        let fields = std::iter::once("S".to_string()).chain((1..20).map(|n| if n == 19 { "42".into() } else { "1".into() })).collect::<Vec<_>>().join(" ");
        std::fs::write(root.join("7/stat"), format!("7 (tool) {fields}")).unwrap();
        assert_eq!(super::checked_stat_at(&root,7).unwrap().unwrap().started,42);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
std::thread_local! { static DISK_PROC_ROOT: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) }; }

fn disk_proc_root() -> std::path::PathBuf {
    #[cfg(test)]
    if let Some(root) = DISK_PROC_ROOT.with(|root|root.borrow().clone()) { return root; }
    std::path::PathBuf::from("/proc")
}

#[cfg(test)]
mod a_child_starts_with_the_open_file_limit_of_the_start {
    fn the_open_file_limit_a_child_reports(started_with: Option<libc::rlim_t>) -> u64 {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "ulimit -n"]);
        super::a_child_starts_with_at_most(&mut command, started_with);
        let output = command.output().expect("the control failed: sh did not run");
        String::from_utf8_lossy(&output.stdout).trim().parse().expect("the control failed: sh did not print its open-file limit")
    }

    #[test]
    fn a_child_of_a_process_that_raised_its_open_file_limit_starts_with_the_limit_it_had() {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: getrlimit writes only the live rlimit this test owns.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) }, 0, "the control failed: the open-file limit could not be read");
        let soft = limit.rlim_cur;
        assert!(soft >= 64, "the control failed: this process's open-file limit {soft} is too low to measure a lower one");
        assert_eq!(the_open_file_limit_a_child_reports(None), soft, "the control failed: a child without a recorded start limit did not inherit this process's limit");
        let started_with = soft / 2;
        assert_eq!(the_open_file_limit_a_child_reports(Some(started_with)), started_with, "a child kept the raised open-file limit instead of the limit the process started with");
        assert_eq!(the_open_file_limit_a_child_reports(Some(soft.saturating_add(1024))), soft, "a child's open-file limit was raised above what it would inherit");
    }

    #[test]
    fn a_child_started_through_spawn_owned_starts_with_the_limit_the_process_recorded() {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: getrlimit writes only the live rlimit this test owns.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) }, 0, "the control failed: the open-file limit could not be read");
        let soft = limit.rlim_cur;
        assert!(soft >= 64, "the control failed: this process's open-file limit {soft} is too low to measure a lower one");
        let reported = |recorded: Option<libc::rlim_t>| -> u64 {
            let _recorded = crate::security::bridge::a_start_limit_recorded_here(recorded);
            let mut command = std::process::Command::new("sh");
            command.args(["-c", "ulimit -n"]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
            let output = super::spawn_owned(&mut command).expect("the control failed: spawn_owned did not start sh").wait_with_output().expect("the control failed: sh did not finish");
            String::from_utf8_lossy(&output.stdout).trim().parse().expect("the control failed: sh did not print its open-file limit")
        };
        assert_eq!(reported(None), soft, "the control failed: a child started with no recorded start limit did not inherit this process's limit");
        assert_eq!(reported(Some(soft / 2)), soft / 2, "a child started through spawn_owned kept the raised open-file limit instead of the limit the process recorded at its start");
    }
}
