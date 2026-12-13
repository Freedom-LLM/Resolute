use serde_json::{Map, Value, json};

use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

const OUTPUT_CAP: usize = 200_000;

const DRAIN_AFTER_EXIT: std::time::Duration = std::time::Duration::from_secs(2);

const A_FINISHED_JOB_IS_KEPT_FOR: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

const CAPPED: &str = "\n... output capped; the rest was discarded ...\n";

struct Job {
    filesystem_held: bool,
    owner: Option<String>,
    command: String,
    told: Vec<String>,
    told_lost: bool,
    still_reading: String,
    waits_for_its_value: String,
    carry_unknown: bool,
    a_heredoc_was_sent: bool,
    given: WhatTheJobWasGiven,
    child: Option<Child>,
    pid: u32,
    process: crate::sandbox::kill::Tool,
    marker: Option<String>,
    stdin: Option<ChildStdin>,
    output: Arc<Mutex<Buffer>>,
    pumps: Vec<std::thread::JoinHandle<()>>,
    started: std::time::Instant,
    read_cursor: usize,
    exit_code: Option<i32>,
    exited_at: Option<std::time::Instant>,
    killed: bool,
    paused: bool,
    breach: Option<crate::sandbox::cgroup::Breach>,
    disk: Option<crate::sandbox::disk::Watch>,
    cgroup: Option<crate::sandbox::cgroup::ToolCgroup>,
    door: Option<crate::sandbox::run::LongLivedDoor>,
    background_place: Option<Arc<super::pending::PendingPlace>>,
    cwd: std::path::PathBuf,
    operation_state: Vec<std::path::PathBuf>,
    operation_state_notice: Option<String>,
    git_lease: Option<super::paths::git_registry::Lease>,
    #[cfg(test)]
    told_when_dropped: Option<ToldWhenDropped>,
}

#[cfg(test)]
struct ToldWhenDropped(Option<Box<dyn FnOnce() + Send>>);

#[cfg(test)]
impl Drop for ToldWhenDropped {
    fn drop(&mut self) { if let Some(tell) = self.0.take() { tell(); } }
}

#[derive(Default)]
struct Buffer {
    text: String,
    truncated: bool,
}

impl Buffer {
    fn push(&mut self, chunk: &str) {
        if self.truncated {
            return;
        }
        let room = OUTPUT_CAP.saturating_sub(self.text.len());
        if chunk.len() <= room {
            self.text.push_str(chunk);
            return;
        }
        let cut = crate::cli::ui::sanitize::cluster_start_at_or_before(chunk, room);
        self.text.push_str(&chunk[..cut]);
        self.text.push_str(CAPPED);
        self.truncated = true;
    }
}

const A_LEASED_JOB_IS_CHECKED_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

fn inspect_leased_jobs_when_they_end() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("git-lease-reaper".into()).spawn(|| loop {
            std::thread::sleep(A_LEASED_JOB_IS_CHECKED_EVERY);
            let mut retired = Vec::new();
            let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
            for job in jobs.values_mut().filter(|job| job.git_lease.is_some()) {
                refresh(job, &mut retired);
                if let Some(notice) = job.git_lease.as_mut().and_then(super::paths::git_registry::Lease::look_for_new_repositories) { job.output.lock().unwrap_or_else(|why| why.into_inner()).push(&format!("\n{notice}\n")); }
            }
            stop_bound_jobs_an_approved_call_lifted(&mut jobs);
        });
    });
}

fn stop_bound_jobs_an_approved_call_lifted(jobs: &mut HashMap<String, Job>) {
    let mut checked: Vec<std::path::PathBuf> = Vec::new();
    let mut lifted: Vec<std::path::PathBuf> = Vec::new();
    for lease in jobs.values().filter_map(|job| job.git_lease.as_ref()) {
        let Some(work_tree) = lease.work_tree_it_binds() else { continue };
        if checked.iter().any(|tree| tree == work_tree) { continue; }
        checked.push(work_tree.to_path_buf());
        if lease.an_approved_call_lifted_its_view() { lifted.push(work_tree.to_path_buf()); }
    }
    for job in jobs.values_mut() {
        let Some(work_tree) = job.git_lease.as_ref().and_then(|lease| lease.work_tree_it_binds()).map(std::path::Path::to_path_buf) else { continue };
        if !lifted.contains(&work_tree) { continue; }
        job.stdin = None;
        crate::sandbox::kill::kill_tool(&job.process);
        crate::sandbox::kill::kill_what_a_tool_started(&job.process);
        let mut said = format!("\nstopped: an operator-approved job replaced .git/config in {}, which lifted this job's read-only view of it\n", work_tree.display());
        if let Some(notice) = job.git_lease.take().and_then(|lease| lease.finish().notice()) { said.push_str(&format!("{notice}\n")); }
        job.output.lock().unwrap_or_else(|why| why.into_inner()).push(&said);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WhatTheJobWasGiven {
    pub(crate) command: String,
    pub(crate) accepted: String,
    pub(crate) writes: usize,
    pub(crate) complete: bool,
}

const A_LAUNCH_COMMAND_IS_KEPT_TO: usize = 256 * 1024;

const ACCEPTED_INPUT_IS_KEPT_TO: usize = 256 * 1024;

impl WhatTheJobWasGiven {
    fn launched_by(command: &str) -> WhatTheJobWasGiven {
        WhatTheJobWasGiven {
            command: the_last_bytes_of(command, A_LAUNCH_COMMAND_IS_KEPT_TO).to_string(),
            accepted: String::new(),
            writes: 0,
            complete: command.len() <= A_LAUNCH_COMMAND_IS_KEPT_TO,
        }
    }

    fn took(&mut self, payload: &str) {
        self.writes += 1;
        self.accepted.push_str(payload);
        if self.accepted.len() > ACCEPTED_INPUT_IS_KEPT_TO {
            self.accepted = the_last_bytes_of(&self.accepted, ACCEPTED_INPUT_IS_KEPT_TO).to_string();
            self.complete = false;
        }
    }

    fn may_have_taken_part_of_a_write(&mut self) {
        self.writes += 1;
        self.complete = false;
    }
}

#[cfg(test)]
pub(crate) fn what_the_job_was_given(id: &str) -> Option<WhatTheJobWasGiven> {
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    held_by_the_caller(&mut table, id).ok().map(|job| job.given.clone())
}

#[derive(Clone)]
pub(crate) struct ExpectedSubmit {
    job_id: String,
    owner: Option<String>,
    process: crate::sandbox::kill::Tool,
    call_id: String,
    data: String,
    given: WhatTheJobWasGiven,
}

#[cfg(test)]
impl ExpectedSubmit {
    pub(crate) fn given(&self) -> &WhatTheJobWasGiven {
        &self.given
    }
}

pub(crate) enum CheckedSubmitFailure {
    Refused(String),
    Failed(String),
}

impl CheckedSubmitFailure {
    pub(crate) fn message(self) -> String {
        match self {
            CheckedSubmitFailure::Refused(message) | CheckedSubmitFailure::Failed(message) => message,
        }
    }
}

const THE_REVIEWED_SUBMIT_CHANGED: &str = "Process input was not sent because the job or the call changed after it was reviewed: another submit reached the job first, or the job, its owner or the input is not the one that was reviewed. Nothing was written. Resolute prepares this call again from the job's current launch and accepted input, and the operator answers any question that preparation asks.";

pub(crate) fn expected_submit(id: &str, data: &str, call_id: &str) -> Result<ExpectedSubmit, String> {
    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let job = held_by_the_caller(&mut table, id)?;
    refresh(job, &mut retired);
    if job.exit_code.is_some() {
        return Err(ended(job, format!("Process: `{id}` has already exited; there is nothing reading its stdin.")));
    }
    if job.stdin.is_none() { return Err(format!("Process: `{id}` has no open stdin.")); }
    Ok(ExpectedSubmit { job_id: id.to_string(), owner: job.owner.clone(), process: job.process.clone(), call_id: call_id.to_string(), data: data.to_string(), given: job.given.clone() })
}

pub(crate) fn run_checked_submit(args: &Map<String, Value>, call_id: &str, expected: &ExpectedSubmit) -> Result<Map<String, Value>, CheckedSubmitFailure> {
    if args.get("action").and_then(Value::as_str) != Some("submit") {
        return Err(CheckedSubmitFailure::Refused("Process: a reviewed submit can only send input; Resolute prepares any other Process action as its own call.".to_string()));
    }
    let id = job_id(args, "submit").map_err(CheckedSubmitFailure::Refused)?;
    let data = args.get("data").and_then(Value::as_str).ok_or_else(|| CheckedSubmitFailure::Refused("Process: `submit` requires `data`.".to_string()))?;
    submit_as_reviewed(id, data, Some((call_id, expected)))
}

fn table() -> &'static Mutex<HashMap<String, Job>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn sandboxed_jobs_bound_in(work_tree: &std::path::Path) -> Vec<(String, String)> {
    let mut jobs: Vec<(String, String)> = table().lock().unwrap_or_else(|e| e.into_inner()).iter()
        .filter(|(_, job)| job.git_lease.as_ref().is_some_and(|lease| lease.binds_unasked_work_in(work_tree)))
        .map(|(id, job)| (id.clone(), job.command.clone())).collect();
    jobs.sort();
    jobs
}

pub(crate) fn live_roots(owner: Option<&str>) -> Vec<crate::sandbox::kill::Tool> {
    table().lock().unwrap_or_else(|e| e.into_inner()).values()
        .filter(|job| job.exit_code.is_none() && owner.is_none_or(|owner| job.owner.as_deref() == Some(owner)))
        .map(|job| job.process.clone()).collect()
}

pub(crate) fn refresh_background_places(owner: &str) {
    let mut retired = Vec::new();
    let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
    for job in jobs.values_mut().filter(|job| job.owner.as_deref().unwrap_or("unowned") == owner) { refresh(job, &mut retired); }
}

fn caller() -> Option<String> {
    crate::sandbox::kill::owner_of_this_thread().0
}

fn held_by_the_caller<'a>(table: &'a mut HashMap<String, Job>, id: &str) -> Result<&'a mut Job, String> {
    let owner = caller();
    table
        .get_mut(id)
        .filter(|job| job.owner == owner)
        .ok_or_else(|| unknown(id))
}

fn new_job_id() -> String {
    format!(
        "bg_{}",
        crate::session::live::new_id().trim_start_matches("s_")
    )
}

pub fn left_running() -> Option<String> {
    let owner = caller();
    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let mut running: Vec<String> = table
        .iter_mut()
        .filter(|(_, job)| job.owner == owner)
        .filter_map(|(id, job)| {
            refresh(job, &mut retired);
            (job.exit_code.is_none() && !job.killed).then(|| {
                let command: String = job.command.chars().take(60).collect();
                format!("{id} (pid {}) `{command}`", job.pid)
            })
        })
        .collect();
    if running.is_empty() {
        return None;
    }
    running.sort();
    Some(format!(
        "{} background job(s) this session started are still running, and ending the session \
         does not stop them: {}. `kill <pid>` stops one.",
        running.len(),
        running.join("; ")
    ))
}

pub fn spawn(
    command: &str,
    cwd: &std::path::Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<String, String> {
    spawn_with_boundary(command, cwd, posture, egress, false, false)
}

pub(crate) fn spawn_automatic(
    command: &str,
    cwd: &std::path::Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<String, String> {
    spawn_with_boundary(command, cwd, posture, egress, true, false)
}

pub(crate) fn spawn_approved(command: &str, cwd: &std::path::Path, posture: crate::sandbox::run::Posture, egress: &crate::security::egress::Allowlist) -> Result<String, String> {
    spawn_with_boundary(command, cwd, posture, egress, false, true)
}

#[cfg(test)]
thread_local! { static A_GIT_WRITE_MISREAD_AS_A_READ_IN_THIS_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

fn background_confinement(posture: crate::sandbox::run::Posture, operator_answered: bool) -> crate::sandbox::run::Confinement {
    crate::sandbox::run::Confinement { protect_git_automation: !operator_answered, ..crate::sandbox::run::Confinement::standard().in_its_own_tree().for_posture(posture) }
}

fn spawn_with_boundary(
    command: &str,
    cwd: &std::path::Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
    automatic: bool,
    operator_answered: bool,
) -> Result<String, String> {
    if crate::session::idle::canceled() { return Err("Bash: this turn stopped before the background job started. Send a new message to continue.".into()); }
    let session_cancel = crate::session::idle::session_cancellation(crate::sandbox::kill::owner_of_this_thread().1);
    let _session_cancellation = crate::sandbox::kill::cancel_processes_scoped(session_cancel);
    crate::sandbox::manifest::check_exec("Bash", "bash")?;
    if let Some(missing) = super::exec::the_shell_is_missing(std::env::var_os("PATH").as_deref()) {
        return Err(format!("Bash tool unavailable: {missing}"));
    }
    let owner = caller();
    {
        let mut retired = Vec::new();
        let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
        for job in jobs.values_mut().filter(|job| job.owner == owner) { refresh(job, &mut retired); }
    }
    let background_place = Some(super::pending::reserve_background_place(owner.as_deref().unwrap_or("unowned"))?);


    use std::os::unix::process::CommandExt;

    let read_arguments = crate::sandbox::git_read::bash_read_arguments(command);
    #[cfg(test)]
    let read_arguments = read_arguments.or_else(|| A_GIT_WRITE_MISREAD_AS_A_READ_IN_THIS_TEST.with(std::cell::Cell::get).then(|| crate::sandbox::catastrophic::literal_arguments(command)).flatten());
    let mut command_builder = match read_arguments.as_ref() {
        Some(arguments) => crate::sandbox::git_read::read_command(arguments, cwd),
        None => { let mut builder = Command::new("bash"); builder.args([if crate::install::tools::current().is_some() { "-c" } else { "-lc" }, command]).current_dir(cwd); builder }
    };
    command_builder
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    let confinement = background_confinement(posture, operator_answered);
    let confinement = if read_arguments.is_some() { crate::sandbox::git_read::without_read_helpers(confinement) } else { confinement };
    let operation_state = super::exec::git_operation_state_held_read_only(cwd, &confinement);
    let mut disk = crate::sandbox::disk::Scope::for_command(cwd, command).map_err(|why| format!("Bash: {why}"))?;
    let git_lease = super::paths::git_registry::lease_for_watching(cwd, operator_answered, confinement.protect_git_automation && confinement.own_tree && crate::sandbox::spawn::Sandbox::available(), crate::session::turn::a_line_runs_opaque_code(command)).map_err(|why| format!("Bash: {why}"))?;
    let _background = crate::sandbox::kill::background_launch_scoped();
    let_go_of_what_finished_long_ago(A_FINISHED_JOB_IS_KEPT_FOR);
    let (mut child, cgroup, door) =
        (if read_arguments.is_some() && automatic {
            crate::sandbox::run::spawn_git_read_long_lived_automatic(&mut command_builder, cwd, confinement, egress)
        } else if read_arguments.is_some() {
            crate::sandbox::run::spawn_git_read_long_lived(&mut command_builder, confinement, egress)
        } else if automatic {
            crate::sandbox::run::spawn_long_lived_automatic(&mut command_builder, cwd, confinement, egress)
        } else {
            crate::sandbox::run::spawn_long_lived(&mut command_builder, confinement, egress)
        }).map_err(|e| format!("Bash: cannot start background job: {e}"))?;
    crate::sandbox::kill::register_child(child.id());

    let output = Arc::new(Mutex::new(Buffer::default()));
    let mut pumps = Vec::new();
    for stream in [
        child.stdout.take().map(Reader::Out),
        child.stderr.take().map(Reader::Err),
    ]
    .into_iter()
    .flatten()
    {
        let sink = Arc::clone(&output);
        pumps.push(std::thread::spawn(move || pump(stream, sink)));
    }

    let mut told = Vec::new();
    let told_lost = keeps_what_changes_a_shell(command) && remember_shell_lines(&mut told, command);
    let id = new_job_id();
    if git_lease.is_some() { inspect_leased_jobs_when_they_end(); }
    let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
    jobs.insert(
        id.clone(),
        Job {
            filesystem_held: automatic || crate::sandbox::classifier::filesystem_held(posture.sandboxed),
            owner: caller(),
            marker: crate::sandbox::kill::command_marker(&command_builder),
            command: command.to_string(),
            told,
            told_lost,
            still_reading: String::new(),
            waits_for_its_value: String::new(),
            carry_unknown: false,
            a_heredoc_was_sent: false,
            given: WhatTheJobWasGiven::launched_by(command),
            stdin: child.stdin.take(),
            process: crate::sandbox::kill::process_identity(child.id()),
            pid: child.id(),
            child: Some(child),
            output,
            pumps,
            started: std::time::Instant::now(),
            read_cursor: 0,
            exit_code: None,
            exited_at: None,
            killed: false,
            paused: false,
            breach: None,
            disk: disk.detach(),
            cgroup,
            door,
            background_place,
            cwd: cwd.to_path_buf(),
            operation_state,
            operation_state_notice: None,
            git_lease,
            #[cfg(test)]
            told_when_dropped: None,
        },
    );
    Ok(id)
}

enum Reader {
    Out(std::process::ChildStdout),
    Err(std::process::ChildStderr),
}

fn pump(stream: Reader, sink: Arc<Mutex<Buffer>>) {
    let mut stream: Box<dyn Read + Send> = match stream {
        Reader::Out(s) => Box::new(s),
        Reader::Err(s) => Box::new(s),
    };
    let mut buf = [0u8; 8192];
    let mut held: Vec<u8> = Vec::new();
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => {
                if !held.is_empty() {
                    let rest = String::from_utf8_lossy(&held).into_owned();
                    sink.lock().unwrap_or_else(|e| e.into_inner()).push(&rest);
                }
                return;
            }
            Ok(n) => {
                held.extend_from_slice(&buf[..n]);
                let whole = complete_text_in(&held);
                let chunk = String::from_utf8_lossy(&held[..whole]).into_owned();
                held.drain(..whole);
                sink.lock().unwrap_or_else(|e| e.into_inner()).push(&chunk);
            }
        }
    }
}

fn complete_text_in(bytes: &[u8]) -> usize {
    let end = bytes.len();
    for back in 1..=end.min(3) {
        let byte = bytes[end - back];
        if byte & 0xC0 == 0x80 {
            continue;
        }
        let needs = match byte {
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            _ => 1,
        };
        return if needs > back { end - back } else { end };
    }
    end
}

pub fn run(
    args: &Map<String, Value>,
    _cwd: &std::path::Path,
) -> Result<Map<String, Value>, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Process: `action` is required.")?;

    match action {
        "list" => {
            let mut listed = list();
            if let Some(Value::Array(rows)) = listed.get_mut("processes") {
                rows.extend(super::pending::list());
                if let Some(owner) = caller() { rows.extend(super::jobs::kept_rows(&owner)); }
            }
            Ok(listed)
        },
        "poll" => poll(job_id(args, action)?),
        "wait" => wait(
            job_id(args, action)?,
            args.get("timeout").and_then(Value::as_i64),
        ),
        "kill" => kill(job_id(args, action)?),
        "pause" | "resume" => set_paused(job_id(args, action)?, action == "pause"),
        "submit" => submit(
            job_id(args, action)?,
            args.get("data")
                .and_then(Value::as_str)
                .ok_or("Process: `submit` requires `data`.")?,
        ),
        other => Err(format!(
            "Process: `{other}` is not an action. Use list, poll, wait, kill, pause, resume, submit or canary. See the manual section \"Host measurements and actions\"."
        )),
    }
}

pub fn preflight(args: &Value) -> Result<(), String> {
    let Some(action) = args.get("action").and_then(Value::as_str) else {
        return Err("Process: `action` is required".to_string());
    };
    let required = super::schema::required_action_args("Process", action).unwrap_or(&["session_id"]);
    if required.is_empty() {
        return Ok(());
    }
    if args
        .get("session_id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(format!(
            "Process: action `{action}` requires `session_id`. Call `list` to see the \
             running jobs and their ids."
        ));
    }
    if required.contains(&"data")
        && args
            .get("data")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    {
        return Err(
            "Process: action `submit` requires `data`, the text to write to the \
                    job's stdin."
                .to_string(),
        );
    }
    Ok(())
}

fn job_id<'a>(args: &'a Map<String, Value>, action: &str) -> Result<&'a str, String> {
    args.get("session_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("Process: `{action}` requires `session_id`."))
}

fn forget_what_finished_long_ago(jobs: &mut HashMap<String, Job>, kept_for: std::time::Duration, retired: &mut Vec<crate::sandbox::run::LongLivedDoor>) -> Vec<Job> {
    let finished: Vec<String> = jobs.iter_mut().filter_map(|(id, job)| {
        refresh(job, retired);
        let kept = job.exited_at.is_none_or(|at| at.elapsed() < kept_for) || crate::sandbox::kill::job_has_processes(job.marker.as_deref());
        (!kept).then(|| id.clone())
    }).collect();
    finished.iter().filter_map(|id| jobs.remove(id)).collect()
}

fn let_go_of_what_finished_long_ago(kept_for: std::time::Duration) {
    let_go_of_jobs_taken_out(|jobs, retired| forget_what_finished_long_ago(jobs, kept_for, retired));
}

#[cfg(test)]
thread_local! { static THIS_THREAD_HOLDS_THE_JOB_TABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

fn let_go_of_jobs_taken_out(take_out: impl FnOnce(&mut HashMap<String, Job>, &mut Vec<crate::sandbox::run::LongLivedDoor>) -> Vec<Job>) {
    let mut retired = Vec::new();
    let forgotten = {
        let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(test)]
        THIS_THREAD_HOLDS_THE_JOB_TABLE.with(|held| held.set(true));
        let taken = take_out(&mut jobs, &mut retired);
        #[cfg(test)]
        THIS_THREAD_HOLDS_THE_JOB_TABLE.with(|held| held.set(false));
        taken
    };
    drop(forgotten);
}

fn refresh(job: &mut Job, retired: &mut Vec<crate::sandbox::run::LongLivedDoor>) {
    if let Some(notice) = job.disk.as_ref().and_then(|disk| disk.notice()) { job.output.lock().unwrap_or_else(|why| why.into_inner()).push(&format!("\n{notice}\n")); }
    if job.exit_code.is_none() && let Some(child) = &mut job.child && let Ok(Some(status)) = child.try_wait() {
        crate::sandbox::kill::forget_child(job.pid);
        job.exit_code = Some(status.code().unwrap_or(-1));
        if let Some(disk) = &mut job.disk { disk.finish(); }
        job.breach = job.cgroup.as_ref().and_then(|c| c.breach())
            .filter(|breach| breach.limit == crate::sandbox::cgroup::Limit::Pids || status.code().is_none());
        job.exited_at = Some(std::time::Instant::now());
        job.background_place.take();
    }
    if job.door.is_some() && job.exit_code.is_some() && nothing_of_the_job_runs(job) && let Some(door) = job.door.take() { retired.push(door); }
    if job.git_lease.is_some() && job.exit_code.is_some() && nothing_of_the_job_runs(job)
        && let Some(notice) = job.git_lease.take().and_then(|lease| lease.finish().notice()) {
        job.output.lock().unwrap_or_else(|why| why.into_inner()).push(&format!("\n{notice}\n"));
    }
    tell_held_operation_state(job);
}

fn nothing_of_the_job_runs(job: &Job) -> bool {
    match job.marker.as_deref() {
        Some(marker) => !crate::sandbox::kill::job_has_processes(Some(marker)),
        // SAFETY: signal 0 to the job's own process group only asks whether a member remains.
        None => (unsafe { libc::kill(-(job.pid as libc::pid_t), 0) }) != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
    }
}

fn tell_held_operation_state(job: &mut Job) {
    if job.exit_code.is_some_and(|code| code != 0) && breach_error(job).is_none() && !job.operation_state.is_empty() && all_output_is_in(job) {
        let held = std::mem::take(&mut job.operation_state);
        let mut buffer = job.output.lock().unwrap_or_else(|why| why.into_inner());
        job.operation_state_notice = super::exec::git_operation_state_notice(&held, &job.cwd, &buffer.text);
        if let Some(notice) = &job.operation_state_notice { buffer.push(&format!("\n{notice}\n")); }
    }
}

fn with_operation_state_notice(job: &Job, out: &mut Map<String, Value>) {
    if let Some(notice) = &job.operation_state_notice { out.insert("notice".into(), json!(notice)); }
}

fn ended(job: &Job, refusal: String) -> String {
    match &job.operation_state_notice {
        Some(notice) => format!("{refusal} {notice}"),
        None => refusal,
    }
}

fn all_output_is_in(job: &Job) -> bool {
    job.pumps.iter().all(|pump| pump.is_finished())
        || job.exited_at.is_some_and(|at| at.elapsed() >= DRAIN_AFTER_EXIT)
}

fn status_of(job: &Job) -> &'static str {
    if job.paused && job.exit_code.is_none() { return "paused"; }
    match (job.killed, job.exit_code) {
        (true, _) => "killed",
        (false, Some(_)) if job.breach.as_ref().is_some_and(|breach| breach.limit != crate::sandbox::cgroup::Limit::Pids) || job.disk.as_ref().is_some_and(|disk| disk.refusal().is_some()) => "killed",
        (false, Some(_)) => "exited",
        (false, None) => "running",
    }
}

fn breach_error(job: &Job) -> Option<String> {
    job.disk.as_ref().and_then(|disk| disk.refusal()).or_else(|| job.breach.as_ref().filter(|breach| breach.limit != crate::sandbox::cgroup::Limit::Pids).map(|b| b.tool_error()))
}

fn resource_limit(job: &Job) -> Option<Value> {
    job.breach.as_ref().map(|breach| json!({
        "limit_type":breach.limit.limit_type(), "limit_value":breach.limit_value,
        "current_value":breach.current_value, "action_taken":breach.action_taken(),
        "exit_code":exit_code(job),
    }))
}

fn list() -> Map<String, Value> {
    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let owner = caller();
    let mut processes: Vec<Value> = table
        .iter_mut()
        .filter(|(_, job)| job.owner == owner)
        .map(|(id, job)| {
            refresh(job, &mut retired);
            let mut row = json!({
                "session_id": id,
                "command": job.command,
                "status": status_of(job),
                "age_sec": job.started.elapsed().as_secs(),
                "error": breach_error(job),
                "resource_limit": resource_limit(job),
                "exit_code": exit_code(job),
            });
            if let Some(row) = row.as_object_mut() { with_operation_state_notice(job, row); }
            row
        })
        .collect();
    processes.sort_by_key(|p| std::cmp::Reverse(p["age_sec"].as_u64().unwrap_or(0)));

    let mut out = Map::new();
    out.insert("processes".into(), Value::Array(processes));
    out
}

fn poll(id: &str) -> Result<Map<String, Value>, String> {
    poll_around(id, |_| {})
}

fn poll_around(id: &str, between: impl FnOnce(&Job)) -> Result<Map<String, Value>, String> {
    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let job = held_by_the_caller(&mut table, id)?;
    refresh(job, &mut retired);

    let settled = job.killed || job.exit_code.is_none() || all_output_is_in(job);
    let all_of_it_is_in = job.exit_code.is_some() && all_output_is_in(job);
    if settled { tell_held_operation_state(job); }
    between(job);
    let (text, cursor) = {
        let buffer = job.output.lock().unwrap_or_else(|e| e.into_inner());
        let from = job.read_cursor.min(buffer.text.len());
        let from = (from..=buffer.text.len())
            .find(|i| buffer.text.is_char_boundary(*i))
            .unwrap_or(buffer.text.len());
        let until = if all_of_it_is_in { buffer.text.len() } else { from + what_a_poll_releases(&buffer.text[from..], &job.waits_for_its_value) };
        (buffer.text[from..until].to_string(), until)
    };
    job.read_cursor = cursor;
    let shown = match job.waits_for_its_value.as_str() {
        "" => text.clone(),
        _ if crate::sandbox::redaction::the_daemon_allows(text.split(['\n', '\r']).next().unwrap_or_default().trim()) => text.clone(),
        key => after_what_was_shown(key, &crate::sandbox::redaction::as_the_daemon_keeps_back(&format!("{key}{text}"))),
    };
    let this_line = match text.rsplit_once(['\n', '\r']) {
        Some((_, after)) => after.to_string(),
        None => format!("{}{text}", job.waits_for_its_value),
    };
    job.waits_for_its_value = if crate::sandbox::redaction::waits_for_a_value(&this_line) || a_plain_prompt_can_be_shown(&this_line) { this_line } else { String::new() };

    let mut out = Map::new();
    out.insert("output".into(), json!(shown));
    out.insert("status".into(), json!(if settled { status_of(job) } else { "running" }));
    out.insert("exit_code".into(), if settled { exit_code(job) } else { Value::Null });
    if let Some(receipt) = resource_limit(job) { out.insert("resource_limit".into(), receipt); }
    if let Some(error) = breach_error(job) {
        out.insert("error".into(), json!(error));
    }
    Ok(out)
}

static PRIVATE_KEY_MARKERS: std::sync::LazyLock<Option<(regex::Regex, regex::Regex)>> = std::sync::LazyLock::new(|| {
    let (_, open) = crate::sandbox::redaction::PATTERN_ROWS.iter().find(|(kind, _)| *kind == "private_key")?;
    Some((regex::Regex::new(open).ok()?, regex::Regex::new(&open.replacen("BEGIN", "END", 1)).ok()?))
});

fn after_what_was_shown(shown: &str, redacted: &str) -> String {
    let shared = shown
        .char_indices()
        .map(|(at, letter)| at + letter.len_utf8())
        .take_while(|end| redacted.get(..*end) == shown.get(..*end))
        .last()
        .unwrap_or(0);
    redacted[shared..].to_string()
}

fn a_plain_prompt_can_be_shown(text: &str) -> bool {
    let label = text.strip_suffix("? [y/N]").or_else(|| text.strip_suffix(':'));
    label.is_some_and(|label| !label.is_empty() && label.len() <= 120
        && label.bytes().any(|byte| byte.is_ascii_alphabetic())
        && label.bytes().all(|byte| byte.is_ascii_alphabetic() || byte == b' '))
        && crate::sandbox::redaction::a_prompt_does_not_split_a_daemon_secret(text)
}

fn what_a_poll_releases(text: &str, shown: &str) -> usize {
    let unfinished = text.rfind(['\n', '\r']).map_or(0, |at| at + 1);
    let tail = &text[unfinished..];
    let until = if tail.chars().next_back().is_none_or(char::is_whitespace) || ((shown.is_empty() || unfinished > 0) && a_plain_prompt_can_be_shown(tail)) { text.len() } else { unfinished };
    let Some((open, close)) = &*PRIVATE_KEY_MARKERS else { return 0 };
    match open.find_iter(&text[..until]).last() {
        Some(begun) if !close.is_match(&text[begun.end()..until]) && a_key_may_go_on(&text[begun.end()..until]) => text[..begun.start()].rfind('\n').map_or(0, |at| at + 1),
        _ => until,
    }
}

fn a_key_may_go_on(after_its_opening: &str) -> bool {
    after_its_opening.lines().skip(1).all(|line| {
        let line = line.trim();
        line.is_empty() || line.contains(':') || line.chars().all(|value| value.is_ascii_alphanumeric() || matches!(value, '+' | '/' | '='))
    })
}

fn wait(id: &str, timeout: Option<i64>) -> Result<Map<String, Value>, String> {
    let limit = std::time::Duration::from_secs(timeout.unwrap_or(120).clamp(1, 3600) as u64);
    let own_deadline = std::time::Instant::now() + limit;
    let turn_deadline = crate::sandbox::kill::turn_deadline_of_this_thread().filter(|turn| *turn < own_deadline);
    let idle_deadline = crate::session::idle::wait_deadline();
    let deadline = turn_deadline.into_iter().chain(idle_deadline).chain(Some(own_deadline)).min().unwrap();

    loop {
        if crate::session::idle::canceled() || crate::sandbox::kill::this_thread_is_told_to_stop() {
            return Err(format!("Process: this turn stopped waiting for `{id}`. The user can poll the job in a new message or ask to kill it."));
        }
        {
            let mut retired = Vec::new();
            let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
            let job = held_by_the_caller(&mut table, id)?;
            refresh(job, &mut retired);
            if job.exit_code.is_some() && (all_output_is_in(job) || std::time::Instant::now() >= deadline) {
                tell_held_operation_state(job);
                let buffer = job.output.lock().unwrap_or_else(|e| e.into_inner());
                let text = buffer.text.clone();
                drop(buffer);
                job.read_cursor = text.len();
                let mut out = Map::new();
                out.insert("output".into(), json!(text));
                out.insert("exit_code".into(), exit_code(job));
                if let Some(receipt) = resource_limit(job) { out.insert("resource_limit".into(), receipt); }
                if let Some(error) = breach_error(job) {
                    out.insert("error".into(), json!(error));
                }
                return Ok(out);
            }
        }
        if idle_deadline.is_some_and(|idle| std::time::Instant::now() >= idle && idle <= deadline) {
            let mut result = poll(id)?;
            result.insert("notice".into(), json!("The job is still running. This wait returned before the turn's idle limit; poll it or wait again to receive its result."));
            crate::session::idle::progress();
            return Ok(result);
        }
        if std::time::Instant::now() >= deadline && turn_deadline.is_some() {
            return Err(format!(
                "Process: `{id}` is still running and the turn's --timeout or timeout_sec \
                 has run out, so the wait ended. It was not killed - poll it or wait for it \
                 in a later turn, or kill it."
            ));
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "Process: `{id}` is still running after {}s. It was not killed - poll it, \
                 wait again with a longer `timeout`, or kill it.",
                limit.as_secs()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

pub(crate) fn bg_job_running_now(id: &str) -> Option<super::jobs::Running> {
    let (shell_running, marker, started) = {
        let mut retired = Vec::new();
        let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
        let job = table.get_mut(id)?;
        refresh(job, &mut retired);
        (job.exit_code.is_none(), job.marker.clone(), job.started)
    };
    let alive = shell_running || crate::sandbox::kill::job_has_processes(marker.as_deref());
    Some(super::jobs::Running::since(alive, started))
}

pub(crate) fn bg_job_is_paused(id: &str) -> bool {
    table().lock().unwrap_or_else(|e| e.into_inner()).get(id).is_some_and(|job| job.paused && job.exit_code.is_none())
}

pub(crate) fn bg_job_owned_by(id: &str, session_id: &str) -> bool {
    table().lock().unwrap_or_else(|e| e.into_inner()).get(id).is_some_and(|job| job.owner.as_deref() == Some(session_id))
}

pub(crate) fn bg_jobs_of(session_id: &str) -> Vec<String> {
    table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, job)| job.owner.as_deref() == Some(session_id))
        .map(|(id, _)| id.clone())
        .collect()
}

pub(crate) fn stop(id: &str) -> bool {
    kill(id).is_ok_and(|out| out.get("killed").and_then(Value::as_bool) == Some(true))
}

fn set_paused(id: &str, paused: bool) -> Result<Map<String, Value>, String> {
    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let job = held_by_the_caller(&mut table, id).map_err(|why| format!("{why} See the manual section \"Host measurements and actions\"."))?;
    refresh(job, &mut retired);
    if job.exit_code.is_some() {
        return Err(ended(job, "The job has ended. List this session's running jobs before retrying. See the manual section \"Host measurements and actions\".".into()));
    }
    crate::sandbox::kill::pause_process_group(&job.process, paused)?;
    job.paused = paused;
    Ok([("session_id".into(), json!(id)), ("paused".into(), json!(paused)), ("status".into(), json!(status_of(job)))].into_iter().collect())
}

fn kill(id: &str) -> Result<Map<String, Value>, String> {
    kill_checked(id, || {})
}

pub fn stop_a_sessions_job(session_id: &str, id: &str, project: &std::path::Path) -> Result<Map<String, Value>, String> {
    if let Some(stopped) = super::jobs::stop_a_kept_job(session_id, id, project, None) {
        return stopped;
    }
    if super::jobs::a_call_that_ends_with_its_answer(id) && super::jobs::job_owned_by(id, session_id) {
        return Err(format!("`{id}` is a call to an MCP server. The watch ends when the MCP server answers the call; nothing stops the call before then."));
    }
    if let Some(ended) = super::pending::stop_a_moved_call(id, session_id, super::pending::A_MOVED_CALL_STOPS_WITHIN) {
        let mut out = Map::new();
        out.insert("session_id".into(), json!(id));
        out.insert("killed".into(), json!(ended));
        if !ended {
            out.insert("stop_requested".into(), json!(true));
            out.insert("error".into(), json!(format!("Process: `{id}` was asked to stop and has not ended within {}s; it ends when the tool next checks for a stop. Poll it to see it end.", super::pending::A_MOVED_CALL_STOPS_WITHIN.as_secs())));
        }
        return Ok(out);
    }
    let _on_its_behalf = crate::sandbox::kill::own_processes_scoped(session_id);
    kill(id)
}

fn kill_checked(id: &str, before_wait: impl FnOnce()) -> Result<Map<String, Value>, String> {
    let (process, marker, exited) = {
        let mut retired = Vec::new();
        let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
        let job = held_by_the_caller(&mut table, id)?;
        refresh(job, &mut retired);
        if job.child.is_none() {
            return Err(format!("Process: `{id}` already has a termination attempt in progress. The operator should poll it and retry after that attempt finishes."));
        }
        (job.process.clone(), job.marker.clone(), job.exit_code.is_some())
    };
    let still_running = !exited || crate::sandbox::kill::job_has_processes(marker.as_deref());
    if still_running {
        let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
        let job = held_by_the_caller(&mut table, id)?;
        job.stdin = None;
        if job.exit_code.is_none() { job.operation_state.clear(); }
        drop(table);
        crate::sandbox::kill::terminate_job_tree(&process, marker.as_deref());
    }

    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let job = held_by_the_caller(&mut table, id)?;
    refresh(job, &mut retired);
    let mut out = Map::new();
    if !still_running {
        out.insert("exit_code".into(), exit_code(job));
        if let Some(receipt) = resource_limit(job) { out.insert("resource_limit".into(), receipt); }
        out.insert("killed".into(), json!(false));
        out.insert("status".into(), json!(status_of(job)));
        with_operation_state_notice(job, &mut out);
        if let Some(error) = breach_error(job) {
            out.insert("error".into(), json!(error));
        }
        return Ok(out);
    }
    if let Some(cgroup) = &job.cgroup {
        cgroup.kill();
    }
    let mut child = job.child.take().ok_or_else(|| format!("Process: `{id}` already has a termination attempt in progress. The operator should poll it and retry after that attempt finishes."))?;
    drop(table);
    drop(retired);
    before_wait();
    let reaped = reap_within(std::time::Duration::from_secs(5), || child.try_wait());
    let mut retired = Vec::new();
    let mut table = self::table().lock().unwrap_or_else(|e| e.into_inner());
    let job = held_by_the_caller(&mut table, id)?;
    job.child = Some(child);
    refresh(job, &mut retired);
    let gone = job.exit_code.is_some();
    job.killed = gone;
    if gone { job.background_place.take(); }
    out.insert("exit_code".into(), exit_code(job));
    if let Some(receipt) = resource_limit(job) { out.insert("resource_limit".into(), receipt); }
    out.insert("killed".into(), json!(gone));
    out.insert("status".into(), json!(status_of(job)));
    with_operation_state_notice(job, &mut out);
    if !gone {
        let detail = match reaped {
            Err(why) => format!("Its exit could not be checked: {why}."),
            _ => "It may be stuck in the kernel.".to_string(),
        };
        out.insert("error".into(), json!(format!("Process: `{id}` was sent termination signals but has not exited yet. {detail} The operator should poll it, inspect the host for a stuck process, and retry after repairing that condition.")));
    }
    Ok(out)
}

pub(crate) fn filesystem_is_held(id: &str) -> Option<bool> {
    let table = table().lock().unwrap_or_else(|why| why.into_inner());
    table.get(id).map(|job| job.filesystem_held)
}

pub(crate) fn a_shell_may_read_what_is_sent_to(id: &str) -> bool {
    let table = table().lock().unwrap_or_else(|e| e.into_inner());
    table.get(id).is_some_and(|job| !crate::security::injection::only_programs_that_never_run_what_they_are_sent(&job.command))
}

pub(crate) fn reads_code_from_what_it_is_sent(id: &str) -> bool {
    let table = table().lock().unwrap_or_else(|e| e.into_inner());
    table.get(id).is_some_and(|job| an_interpreter_takes_its_program_from_its_input(&job.command))
}

fn an_interpreter_takes_its_program_from_its_input(command: &str) -> bool {
    let environment: Vec<_> = std::env::vars_os().filter(|(_, value)| !value.is_empty()).map(|(name, _)| name).collect();
    interpreter_input_role_with_environment(command, &environment)
}

fn interpreter_input_role_with_environment(command: &str, environment: &[std::ffi::OsString]) -> bool {
    crate::sandbox::catastrophic::literal_commands(command).is_some_and(|lines| {
        let single = lines.len() == 1;
        lines.iter().any(|words| {
            let at = crate::sandbox::catastrophic::where_the_program_is(words).min(words.len());
            let inline_context = single && words[..at].iter().all(|word| matches!(word.as_str(), "env" | "command" | "exec" | "--"));
            let words: Vec<&str> = words[at..].iter().map(String::as_str).collect();
            a_program_runs_with_inline_context(&words, inline_context, environment)
        })
    })
}

const PROGRAMS_THAT_RUN_WHAT_THEY_ARE_SENT: &[&str] = &[
    "ipython", "ipython3", "bpython", "ptpython", "irb", "pry", "ghci", "jshell", "scala", "ts-node", "sqlite3", "psql", "mysql", "mariadb",
    "mongosh", "mongo", "redis-cli", "gdb", "lldb", "erl", "iex", "clojure", "clj", "racket", "sbcl", "ocaml", "utop", "swipl",
];

const RUNNERS_OF_ANOTHER_PROGRAM: &[(&str, &[&str])] = &[
    ("uv", &["run"]), ("poetry", &["run"]), ("pipenv", &["run"]), ("pdm", &["run"]), ("hatch", &["run"]), ("rye", &["run"]), ("pipx", &["run"]),
    ("conda", &["run"]), ("mamba", &["run"]), ("micromamba", &["run"]), ("bundle", &["exec"]), ("npm", &["exec"]), ("pnpm", &["exec", "dlx"]),
    ("yarn", &["exec", "dlx"]), ("npx", &[]), ("bunx", &[]),
];

const RUNNER_OPTIONS_WITH_A_VALUE: &[&str] = &["-n", "-p", "--name", "--prefix", "--with", "--python", "--package", "--env", "-e", "--directory", "--project"];

const CONSOLES_A_PROJECT_SCRIPT_OPENS: &[(&str, &[&str])] = &[
    ("manage.py", &["shell", "shell_plus", "dbshell"]), ("rails", &["console", "c", "dbconsole", "db"]), ("artisan", &["tinker"]),
    ("nix", &["repl"]), ("dotnet", &["fsi"]), ("sbt", &["console", "consoleQuick"]), ("lein", &["repl"]),
];

#[cfg(test)]
fn a_program_runs_what_it_is_sent(words: &[&str]) -> bool {
    a_program_runs_with_inline_context(words, true, &[])
}

fn a_program_runs_with_inline_context(words: &[&str], inline_context: bool, environment: &[std::ffi::OsString]) -> bool {
    let Some(program) = words.first().map(|program| program.rsplit('/').next().unwrap_or(program)) else { return false };
    let arguments = &words[1..];
    if the_language_of(program) == "ruby" && ruby_loads_its_debugger(arguments) { return true; }
    if let Some((_, subcommands)) = RUNNERS_OF_ANOTHER_PROGRAM.iter().find(|(runner, _)| *runner == program) {
        let mut at = 0;
        if !subcommands.is_empty() {
            if !arguments.first().is_some_and(|word| subcommands.contains(word)) { return false; }
            at = 1;
        }
        while let Some(word) = arguments.get(at).filter(|word| word.starts_with('-')) {
            at += if RUNNER_OPTIONS_WITH_A_VALUE.contains(word) { 2 } else { 1 };
            if *word == "--" { break; }
        }
        return a_program_runs_with_inline_context(&arguments[at.min(arguments.len())..], false, environment);
    }
    if PROGRAMS_THAT_RUN_WHAT_THEY_ARE_SENT.contains(&program) { return true; }
    let opens_a_console = |script: &str, next: Option<&&str>| CONSOLES_A_PROJECT_SCRIPT_OPENS.iter().any(|(named, consoles)| script.rsplit('/').next() == Some(*named) && next.is_some_and(|console| consoles.contains(console)));
    if opens_a_console(program, arguments.first()) || arguments.iter().enumerate().any(|(at, word)| opens_a_console(word, arguments.get(at + 1))) { return true; }
    crate::sandbox::classifier::names_a_non_shell_interpreter(program) && !(inline_context && inline_environment_is_plain(program, environment) && plain_inline_input_is_a_shell_line(program, arguments)) && !a_fixed_script_receives_the_input(program, arguments)
}

fn inline_environment_is_plain(program: &str, environment: &[std::ffi::OsString]) -> bool {
    let prefixes: &[&str] = match the_language_of(program).as_str() {
        "perl" => &["PERL"],
        "python" | "pypy" => &["PYTHON", "PYPY"],
        _ => return false,
    };
    !environment.iter().any(|name| prefixes.iter().any(|prefix| name.to_string_lossy().starts_with(prefix)))
}

fn plain_inline_input_is_a_shell_line(program: &str, arguments: &[&str]) -> bool {
    match (the_language_of(program).as_str(), arguments) {
        ("perl", ["-ne" | "-pe", body] | ["-n" | "-p", "-e" | "-E", body]) => matches!(body.trim(), "system($_)" | "system($_);" | "system $_" | "system $_;"),
        ("python" | "pypy", ["-I", "-S", "-c", body] | ["-S", "-I", "-c", body]) => matches!(body.trim(),
            "import os; os.system(input())" | "import os; os.system(input());"
            | "import os, sys\nfor line in sys.stdin:\n\x20   os.system(line)"
            | "import os,sys\nfor line in sys.stdin:\n\x20   os.system(line)"),
        _ => false,
    }
}

fn a_fixed_script_receives_the_input(program: &str, arguments: &[&str]) -> bool {
    let language = the_language_of(program);
    let mut at = usize::from(matches!(language.as_str(), "deno" | "bun") && arguments.first() == Some(&"run"));
    let mut options = Vec::new();
    while let Some(word) = arguments.get(at) {
        if *word == "-" { return false; }
        if *word == "--" {
            return arguments.get(at + 1).is_some_and(|word| names_a_source_file(word)) && !it_is_kept_interactive(program, &options);
        }
        if names_a_source_file(word) && !word.starts_with('-') {
            return !it_is_kept_interactive(program, &options);
        }
        if matches!(language.as_str(), "php" | "pwsh" | "powershell")
            && matches!(word.to_ascii_lowercase().as_str(), "-f" | "-file" | "--file")
        {
            return arguments.get(at + 1).is_some_and(|word| names_a_source_file(word)) && !it_is_kept_interactive(program, &options);
        }
        if let Some(width) = an_interpreter_option_operand_width(&language, word) {
            if at + width > arguments.len() { return false; }
            at += width;
            continue;
        }
        if its_program_text_is_given(program, arguments.get(at..at + 2).unwrap_or(&arguments[at..])) { return false; }
        if !word.starts_with('-') || !an_interpreter_flag_is_plain(&language, word) { return false; }
        options.push(*word);
        at += 1;
    }
    false
}

fn an_interpreter_option_operand_width(language: &str, word: &str) -> Option<usize> {
    let options: &[&str] = match language {
        "python" | "pypy" => &["-W", "-X"],
        "node" | "nodejs" | "deno" | "bun" => &["-r", "--require", "--import", "--loader", "--experimental-loader", "--inspect-port", "--input-type", "--env-file"],
        "perl" => &["-I", "-M", "-m", "-F"],
        "ruby" => &["-I", "-r", "-C", "-E", "--encoding", "--external-encoding", "--internal-encoding", "--require", "--directory"],
        "lua" | "luajit" => &["-l"],
        "php" => &["-d", "-c", "--define", "--php-ini"],
        "tclsh" | "wish" => &["-encoding"],
        "rscript" | "r" => &["--default-packages"],
        _ => &[],
    };
    options.iter().find_map(|option| {
        if word == *option { Some(2) }
        else if option.starts_with("--") && word.strip_prefix(*option).is_some_and(|tail| tail.starts_with('='))
            || option.len() == 2 && !option.starts_with("--") && word.starts_with(*option) { Some(1) }
        else { None }
    })
}

fn an_interpreter_flag_is_plain(language: &str, word: &str) -> bool {
    let flags: &[&str] = match language {
        "python" | "pypy" => &["-u", "-B", "-E", "-s", "-S", "-O", "-OO", "-q", "-v", "-V", "-h", "-b", "-bb", "-d", "-R", "-I", "-P", "-i"],
        "node" | "nodejs" | "deno" | "bun" => &["-i", "--interactive", "--inspect", "--inspect-brk", "--trace-warnings", "--no-warnings", "--enable-source-maps"],
        "perl" => &["-n", "-p", "-w", "-W", "-X", "-a", "-l", "-0", "-u", "-U", "-s", "-t", "-T", "-d"],
        "ruby" => &["-a", "-d", "-l", "-n", "-p", "-s", "-v", "-w"],
        "lua" | "luajit" => &["-i", "-v", "-E"],
        "php" => &["-n", "-q", "-s", "-w", "-i", "-v", "-h", "-a", "-l"],
        "rscript" | "r" => &["--vanilla", "--verbose", "--no-save", "--no-restore", "--no-environ", "--no-site-file", "--no-init-file"],
        "pwsh" | "powershell" => &["-noprofile", "-noexit", "-nologo", "-noninteractive"],
        _ => &[],
    };
    flags.contains(&word) || matches!(language, "pwsh" | "powershell") && flags.contains(&word.to_ascii_lowercase().as_str())
        || word.starts_with('-') && !word.starts_with("--") && word.chars().skip(1).all(|letter| flags.iter().any(|flag| flag.len() == 2 && flag.ends_with(letter)))
        || matches!(language, "node" | "nodejs" | "deno" | "bun") && ["--inspect=", "--inspect-brk="].iter().any(|prefix| word.starts_with(*prefix))
        || matches!(language, "node" | "nodejs" | "deno" | "bun") && word.starts_with("--") && word.len() > 2
        || language == "deno" && matches!(word, "-A" | "-R" | "-W" | "-N" | "-E" | "-S" | "-q")
}

fn ruby_loads_its_debugger(arguments: &[&str]) -> bool {
    let mut at = 0;
    while let Some(word) = arguments.get(at) {
        if *word == "--" || !word.starts_with('-') { return false; }
        if matches!(*word, "-r" | "--require") {
            if arguments.get(at + 1).is_some_and(|module| matches!(*module, "debug" | "debug.rb" | "debug/start" | "debug/start.rb")) { return true; }
            at += 2;
            continue;
        }
        let module = word.strip_prefix("--require=").or_else(|| word.strip_prefix('-').and_then(|cluster| cluster.trim_start_matches(['a', 'd', 'l', 'n', 'p', 's', 'v', 'w']).strip_prefix('r')));
        if module.is_some_and(|module| matches!(module, "debug" | "debug.rb" | "debug/start" | "debug/start.rb")) { return true; }
        at += if matches!(*word, "-e" | "-I" | "-C" | "-E" | "--encoding" | "--external-encoding" | "--internal-encoding" | "--directory") { 2 } else { 1 };
    }
    false
}

fn the_language_of(program: &str) -> String {
    crate::sandbox::classifier::powershell_interpreter_name(program)
        .map(str::to_string)
        .unwrap_or_else(|| program.trim_end_matches(|value: char| value.is_ascii_digit() || value == '.' || value == '-').to_ascii_lowercase())
}

fn program_text_options(program: &str) -> &'static [&'static str] {
    match the_language_of(program).as_str() {
        "python" | "pypy" => &["-c"],
        "node" | "nodejs" | "deno" | "bun" => &["-e", "--eval", "-p", "--print"],
        "perl" => &["-e", "-E"],
        "ruby" | "lua" | "luajit" | "rscript" | "r" | "osascript" => &["-e"],
        "php" => &["-r"],
        "tclsh" | "wish" => &[],
        "pwsh" | "powershell" => &["-c", "-command", "-encodedcommand"],
        _ => &[],
    }
}

fn its_program_text_is_given(program: &str, arguments: &[&str]) -> bool {
    if matches!(the_language_of(program).as_str(), "pwsh" | "powershell") {
        return arguments.iter().enumerate().any(|(at, word)| {
            (crate::sandbox::catastrophic::a_powershell_command_option(word) || crate::sandbox::catastrophic::a_powershell_encoded_command_option(word))
                && arguments.get(at + 1).is_some_and(|next| *next != "-")
        });
    }
    let options = program_text_options(program);
    let a_cluster_ending_in_it = |word: &str| matches!(program.trim_end_matches(|value: char| value.is_ascii_digit() || value == '.'), "perl" | "ruby")
        && word.starts_with('-') && !word.starts_with("--") && word.len() > 2 && word.ends_with(['e', 'E']);
    arguments.iter().enumerate().any(|(at, word)| {
        let lowered = word.to_ascii_lowercase();
        options.iter().any(|option| {
            let option = option.to_ascii_lowercase();
            (lowered == option && arguments.get(at + 1).is_some()) || (option.starts_with("--") && lowered.starts_with(&format!("{option}=")))
                || (!option.starts_with("--") && option.len() == 2 && lowered.len() > 2 && lowered.starts_with(&option) && !lowered.starts_with("--"))
        }) || a_cluster_ending_in_it(word) && arguments.get(at + 1).is_some()
    })
}

fn it_is_kept_interactive(program: &str, arguments: &[&str]) -> bool {
    let a_short_cluster = |word: &str| word.starts_with('-') && !word.starts_with("--") && word.len() > 1;
    let language = the_language_of(program);
    let a_debugger_module = |module: &str| matches!(module, "pdb" | "ipdb" | "code");
    if matches!(language.as_str(), "python" | "pypy")
        && (arguments.windows(2).any(|pair| pair[0] == "-m" && a_debugger_module(pair[1])) || arguments.iter().any(|word| word.strip_prefix("-m").is_some_and(a_debugger_module)))
    {
        return true;
    }
    if matches!(language.as_str(), "node" | "nodejs") && arguments.first() == Some(&"inspect") { return true; }
    arguments.iter().any(|word| match language.as_str() {
        "python" | "pypy" => a_short_cluster(word) && word.trim_start_matches('-').chars().take_while(|value| value.is_ascii_alphabetic() && !matches!(value, 'c' | 'm' | 'W' | 'X' | 'Q')).any(|value| value == 'i'),
        "perl" => a_short_cluster(word) && word.trim_start_matches('-').chars().take_while(|value| value.is_ascii_alphabetic() && !matches!(value, 'e' | 'E' | 'M' | 'm' | 'I' | 'x')).any(|value| value == 'd'),
        "node" | "nodejs" | "deno" | "bun" => *word == "-i" || *word == "--interactive",
        "php" => *word == "-a",
        "lua" | "luajit" => *word == "-i",
        "pwsh" | "powershell" => ["--", "-", "\u{2013}", "\u{2014}", "\u{2015}", "/"].iter().find_map(|prefix| word.strip_prefix(prefix)).is_some_and(|name| name.to_ascii_lowercase().starts_with("noe")),
        _ => false,
    })
}

fn names_a_source_file(word: &str) -> bool {
    const SOURCE_SUFFIXES: &[&str] = &["py", "pyw", "js", "mjs", "cjs", "ts", "mts", "rb", "pl", "pm", "php", "lua", "r", "tcl", "ps1", "applescript", "scpt"];
    !word.starts_with('-') && std::path::Path::new(word).extension().and_then(|extension| extension.to_str()).is_some_and(|extension| SOURCE_SUFFIXES.contains(&extension.to_ascii_lowercase().as_str()))
}

pub(crate) fn reads_shell_commands(id: &str) -> bool {
    let table = table().lock().unwrap_or_else(|e| e.into_inner());
    table.get(id).is_some_and(|job| a_shell_reads_what_it_is_sent(&job.command))
}

pub(crate) fn a_shell_reads_what_it_is_sent(command: &str) -> bool {
    its_program_is_a_shell(command)
        || crate::sandbox::catastrophic::literal_commands(command).is_some_and(|commands| commands.split_last().is_some_and(|(last, before)| its_program_is_a_shell(&last.join(" ")) && before.iter().all(|words| reads_none_of_what_it_is_sent(words))))
}

fn reads_none_of_what_it_is_sent(words: &[String]) -> bool {
    const SETUP: &[&str] = &["cd", "pushd", "popd", "export", "unset", "umask", "set", "true", ":", "mkdir"];
    words.first().is_some_and(|program| SETUP.contains(&program.as_str()))
}

fn its_program_is_a_shell(command: &str) -> bool {
    const LONG_OPTIONS_THAT_KEEP_READING_INPUT: &[&str] = &["--norc", "--noprofile", "--login", "--posix", "--noediting", "--interactive", "--no-config", "--private"];
    const SHORT_OPTIONS_THAT_KEEP_READING_INPUT: &str = "ilsexvunf";
    if command.contains(['|', ';', '&', '<', '>', '(', ')', '$', '`', '\n']) {
        return false;
    }
    let mut words = command.split_whitespace();
    let program = words
        .by_ref()
        .map(|word| word.rsplit('/').next().unwrap_or(word))
        .find(|word| !word.starts_with('-') && !word.contains('=') && !crate::sandbox::catastrophic::WORDS_A_COMMAND_FOLLOWS.contains(word));
    if !program.is_some_and(crate::sandbox::classifier::names_a_shell) {
        return false;
    }
    let mut operands_follow_input = false;
    for word in words {
        if word == "-" {
            continue;
        }
        if word.starts_with("--") {
            if !LONG_OPTIONS_THAT_KEEP_READING_INPUT.contains(&word) {
                return false;
            }
        } else if let Some(cluster) = word.strip_prefix('-') {
            if !cluster.chars().all(|option| SHORT_OPTIONS_THAT_KEEP_READING_INPUT.contains(option)) {
                return false;
            }
            operands_follow_input |= cluster.contains('s');
        } else if !operands_follow_input {
            return false;
        }
    }
    true
}

const LINES_THAT_CHANGED_THE_SHELL_KEPT: usize = 64;
const COMMANDS_THAT_CHANGE_THE_SHELL: &[&str] = &[
    "cd", "pushd", "popd", "alias", "unalias", "builtin", "command", "declare", "typeset", "local", "readonly", "export", "unset",
    "enable", "eval", "exec", "function", "getopts", "hash", "let", "mapfile", "readarray", "read", "set", "shift", "shopt",
    "source", ".", "trap", "ulimit", "umask", "history", "fc",
];
const COMMANDS_THAT_REPLAY_EARLIER_LINES: &[&str] = &["history", "fc"];
const A_MOVE_NO_CHECK_CAN_FOLLOW: &str = "cd \"$OLDPWD\"";

const A_TOLD_LINE_IS_KEPT_TO: usize = 4096;

fn keeps_what_changes_a_shell(command: &str) -> bool {
    a_shell_reads_what_it_is_sent(command)
        || crate::security::injection::a_shell_may_read_what_it_is_sent(command)
        || !crate::security::injection::only_programs_that_never_run_what_they_are_sent(command) && !only_bare_non_shell_interpreters(command)
}

fn only_bare_non_shell_interpreters(command: &str) -> bool {
    crate::sandbox::catastrophic::literal_commands(command).is_some_and(|lines| !lines.is_empty() && lines.iter().all(|line| {
        line.first().is_some_and(|program| !program.contains(['/', '=']) && crate::sandbox::classifier::names_a_non_shell_interpreter(program))
    }))
}

fn the_programs_a_line_may_run(words: &[String]) -> Option<Vec<String>> {
    let mut plain = words.iter().skip_while(|word| word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|value| value.is_ascii_alphanumeric() || value == '_')));
    let plain = plain.next().map(|program| program.rsplit('/').next().unwrap_or(program).to_string())?;
    Some(std::iter::once(plain).chain(crate::sandbox::catastrophic::the_program_it_runs(words).map(str::to_string)).collect())
}

fn the_programs_of(line: &str) -> Option<Vec<String>> {
    crate::sandbox::catastrophic::literal_commands(line).map(|commands| commands.iter().filter_map(|words| the_programs_a_line_may_run(words)).flatten().collect())
}

fn names_before_parentheses_outside_quotes(line: &str) -> Option<Vec<String>> {
    let letters: Vec<(usize, char)> = line.char_indices().collect();
    let (mut names, mut quote, mut escaped, mut at) = (Vec::new(), None::<char>, false, 0);
    while let Some(&(offset, letter)) = letters.get(at) {
        at += 1;
        if escaped { escaped = false; continue; }
        match (quote, letter) {
            (Some('\''), '\'') | (Some('$'), '\'') | (Some('"'), '"') => quote = None,
            (Some('$' | '"'), '\\') | (None, '\\') => escaped = true,
            (Some(_), _) => {}
            (None, '$') if letters.get(at).is_some_and(|(_, next)| *next == '\'') => { quote = Some('$'); at += 1; }
            (None, '\'' | '"') => quote = Some(letter),
            (None, '(') if letters.get(at).is_some_and(|(_, next)| *next == ')') => {
                let named = line[..offset].trim_end().split(|value: char| value.is_whitespace() || matches!(value, ';' | '&' | '|' | '{' | '}' | '(')).rfind(|word| !word.is_empty());
                names.extend(named.filter(|word| !word.contains(['\'', '"', '$', '`', '='])).map(str::to_string));
            }
            (None, _) => {}
        }
    }
    (quote.is_none() && !escaped).then_some(names)
}

const PROGRAMS_THAT_RUN_TEXT_AS_SHELL_CODE: &[&str] = &["eval", "source", ".", "trap", "mapfile", "readarray", "bind"];

fn names_before_any_parentheses(line: &str) -> Vec<String> {
    line.split("()").collect::<Vec<_>>().split_last().map(|(_, before)| before.iter().filter_map(|piece| piece.split(|value: char| value.is_whitespace() || matches!(value, ';' | '&' | '|' | '{' | '}' | '(')).rfind(|word| !word.is_empty())).map(str::to_string).collect()).unwrap_or_default()
}

fn only_plain_programs_that_run_no_text_as_code(line: &str) -> bool {
    !line.contains("PROMPT_COMMAND") && crate::sandbox::catastrophic::literal_commands(line).is_some_and(|commands| commands.iter().all(|words| the_programs_a_line_may_run(words).is_some_and(|programs| !programs.is_empty() && programs.iter().all(|program| a_plain_word(program) && !PROGRAMS_THAT_RUN_TEXT_AS_SHELL_CODE.contains(&program.as_str())))))
}

fn a_plain_word(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '_' | '-' | '.' | '+' | '/' | ':' | '@' | '%'))
}

fn names_it_defines(line: &str) -> Vec<String> {
    let names = match names_before_parentheses_outside_quotes(line) {
        Some(names) if only_plain_programs_that_run_no_text_as_code(line) => names,
        Some(mut names) => {
            let with_quotes_open = line.replace(['\'', '"'], " ");
            for name in names_before_any_parentheses(line).into_iter().chain(with_the_names_its_words_define(&with_quotes_open, names_before_any_parentheses(&with_quotes_open))) { if !names.contains(&name) { names.push(name); } }
            names
        }
        None => names_before_any_parentheses(line),
    };
    with_the_names_its_words_define(line, names)
}

fn names_defined_outside_quotes(line: &str) -> Vec<String> {
    with_the_names_its_words_define(line, names_before_parentheses_outside_quotes(line).unwrap_or_else(|| names_before_any_parentheses(line)))
}

fn with_the_names_its_words_define(line: &str, mut names: Vec<String>) -> Vec<String> {
    let words: Vec<&str> = line.split(|value: char| value.is_whitespace() || matches!(value, ';' | '&' | '|' | '{' | '}')).filter(|word| !word.is_empty()).collect();
    for (at, word) in words.iter().enumerate() {
        match *word {
            "function" => names.extend(words.get(at + 1).map(|name| name.trim_end_matches("()").to_string())),
            "alias" => names.extend(words.iter().skip(at + 1).take_while(|named| !matches!(**named, "alias" | "function")).filter_map(|named| named.split_once('=').map(|(name, _)| name.to_string()))),
            _ => {}
        }
    }
    names.retain(|name| !name.is_empty());
    names
}

fn remember_shell_lines(told: &mut Vec<String>, text: &str) -> bool {
    let (kept, too_long): (Vec<String>, Vec<String>) = what_changes_the_shell(text).into_iter().partition(|line| line.len() <= A_TOLD_LINE_IS_KEPT_TO);
    told.extend(kept);
    let calls_a_definition = calls_what_it_was_told_to_define(told, text);
    let over = told.len().saturating_sub(LINES_THAT_CHANGED_THE_SHELL_KEPT);
    told.drain(..over);
    over > 0 || !too_long.is_empty() || calls_a_definition || replays_earlier_lines(text)
}

fn calls_what_it_was_told_to_define(told: &[String], text: &str) -> bool {
    let defined: std::collections::HashSet<String> = told.iter().flat_map(|line| names_it_defines(line)).collect();
    let joined = joined_as_bash_reads(text);
    !defined.is_empty() && joined.lines().chain(the_lines_bash_reads_as_commands(&joined)).any(|line| {
        let Some(commands) = crate::sandbox::catastrophic::literal_commands(line) else { return false };
        let without_redirections = crate::sandbox::catastrophic::shell_tokens_without_redirects(line).and_then(|raw| crate::sandbox::catastrophic::literal_commands(&raw.join(" ")));
        let mut runs: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for reading in std::iter::once(&commands).chain(without_redirections.as_ref()) {
            let mut runs_in_reading: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
            for words in reading {
                let programs: std::collections::HashSet<String> = the_programs_a_line_may_run(words).into_iter().flatten().collect();
                for program in programs.into_iter().filter(|program| defined.contains(program)) { *runs_in_reading.entry(program).or_default() += 1; }
            }
            for (program, run) in runs_in_reading { let kept = runs.entry(program).or_default(); *kept = (*kept).max(run); }
        }
        if runs.is_empty() { return false; }
        let defined_here = names_defined_outside_quotes(line);
        runs.iter().any(|(name, run)| *run > defined_here.iter().filter(|here| *here == name).count())
    })
}

fn replays_earlier_lines(text: &str) -> bool {
    let joined = joined_as_bash_reads(text);
    joined.lines().any(|line| the_programs_of(line).is_none_or(|programs| programs.iter().any(|program| COMMANDS_THAT_REPLAY_EARLIER_LINES.contains(&program.as_str()))))
}

fn the_end_of_a_backquoted_command(text: &str, from: usize) -> usize {
    let mut characters = text[from..].char_indices();
    while let Some((at, value)) = characters.next() {
        match value {
            '\\' => { characters.next(); }
            '`' => return from + at + 1,
            _ => {}
        }
    }
    text.len()
}

fn the_lines_bash_reads_as_commands(joined: &str) -> Vec<&str> {
    let heredocs_are_modeled = !an_expansion_hides_what_bash_reads(joined);
    let mut lines = Vec::new();
    let (mut quote, mut escaped, mut opening, mut comment, mut word_start, mut start) = (None::<char>, false, false, false, true, 0usize);
    let (mut bodies, mut arithmetic, mut bracketed, mut braced, mut resume) = (Vec::<(String, bool)>::new(), 0usize, 0usize, 0usize, 0usize);
    for (at, value) in joined.char_indices() {
        if at < resume { continue; }
        if escaped { escaped = false; word_start = false; continue; }
        if opening { opening = false; continue; }
        if value == '`' && !comment && matches!(quote, None | Some('"')) {
            resume = the_end_of_a_backquoted_command(joined, at + 1);
            word_start = false;
            continue;
        }
        let code = quote.is_none() && !comment;
        if code && joined[at..].starts_with("((") && !joined[..at].ends_with('(') { arithmetic += 1; }
        if code && arithmetic > 0 && joined[at..].starts_with("))") && !joined[..at].ends_with(')') { arithmetic -= 1; }
        if code && joined[at..].starts_with("$[") { bracketed += 1; }
        if code && bracketed > 0 && value == ']' { bracketed -= 1; }
        if code && joined[at..].starts_with("${") { braced += 1; }
        if code && braced > 0 && value == '}' { braced -= 1; }
        if heredocs_are_modeled && code && arithmetic == 0 && bracketed == 0 && braced == 0 && joined[at..].starts_with("<<") && !joined[..at].ends_with('<')
            && let Some(body) = a_heredoc_delimiter(&joined[at + 2..]) {
            bodies.push(body);
        }
        if value == '\n' && (quote.is_none() || comment) {
            lines.push(&joined[start..at]);
            start = at + 1;
            comment = false;
            word_start = true;
            if !bodies.is_empty() {
                let after = the_end_of_the_bodies(joined, at + 1, &bodies).unwrap_or(joined.len());
                lines.extend(joined.get(at + 1..after).unwrap_or_default().lines());
                bodies.clear();
                start = (after + 1).min(joined.len());
                resume = start;
            }
            continue;
        }
        match (quote, value) {
            _ if comment => {}
            (Some('$'), '\\') => escaped = true,
            (Some('$' | '\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('$' | '\''), _) => {}
            (_, '\\') => escaped = true,
            (None, '$') if joined[at..].starts_with("$'") => { quote = Some('$'); opening = true; }
            (None, '\'' | '"') => quote = Some(value),
            (None, '#') if word_start => comment = true,
            _ => {}
        }
        word_start = value.is_whitespace() || matches!(value, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
    if start < joined.len() { lines.push(&joined[start..]); }
    lines
}

fn what_changes_the_shell(text: &str) -> Vec<String> {
    let joined = joined_as_bash_reads(text);
    let mut lines = the_lines_bash_reads_as_commands(&joined);
    if an_expansion_hides_what_bash_reads(&joined) || lines.iter().any(|line| line.contains('\n')) { lines.extend(joined.lines()); }
    lines.into_iter().map(str::trim).filter(|line| !line.is_empty()).filter(|line| {
        line.contains("()") || crate::sandbox::catastrophic::literal_commands(line).is_none_or(|commands| commands.iter().any(|words| {
            the_programs_a_line_may_run(words).is_none_or(|programs| programs.iter().any(|program| COMMANDS_THAT_CHANGE_THE_SHELL.contains(&program.as_str())))
        }))
    }).map(str::to_string).collect()
}

pub(crate) const A_COMMAND_STILL_BEING_READ_IS_KEPT_TO: usize = 64 * 1024;

const A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST: usize = 4 * 1024;

const THE_LONGEST_REOPENED_STATE: &str = "$'\\";

fn the_last_bytes_of(text: &str, at_most: usize) -> &str {
    let mut from = text.len().saturating_sub(at_most);
    while !text.is_char_boundary(from) { from += 1; }
    &text[from..]
}

fn the_end_of(text: &str, at_most: usize) -> (String, bool) {
    if text.len() <= at_most { return (text.to_string(), true); }
    let cut = text.len().saturating_sub(at_most);
    let unread = || (text.char_indices().map(|(at, _)| at).find(|at| *at >= cut).and_then(|at| text.get(at..)).unwrap_or_default().to_string(), false);
    let from = (text.len() + THE_LONGEST_REOPENED_STATE.len()).saturating_sub(at_most);
    let (mut quote, mut escaped, mut opening, mut comment, mut word_start, mut after_a_boundary, mut nested) = (None::<char>, false, false, false, true, true, false);
    let (mut reopened, mut previous, mut after_a_pipe) = (None, None::<char>, false);
    let mut characters = text.char_indices().peekable();
    while let Some((at, value)) = characters.next() {
        if at >= from {
            let code = quote.is_none() && !escaped && !opening && !comment;
            if code && after_a_boundary && !matches!(value, ';' | '&' | '|' | '>' | '<') {
                return if nested || after_a_pipe { unread() } else { (text.get(at..).unwrap_or_default().to_string(), true) };
            }
            if reopened.is_none() {
                let mut state = String::new();
                if comment { state.push('#'); }
                else {
                    if !word_start && quote.is_none() { state.push('_'); }
                    match quote { Some('$') if opening => state.push('$'), Some('$') => state.push_str("$'"), Some(open) => state.push(open), None => {} }
                    if escaped { state.push('\\'); }
                }
                reopened = Some((at, state));
            }
        }
        let code = quote.is_none() && !escaped && !opening && !comment;
        let ends_a_comment = comment && value == '\n';
        let redirected = matches!(previous, Some('>' | '<'));
        let previous_was = previous;
        previous = Some(value);
        if escaped { escaped = false; word_start = false; after_a_boundary = false; continue; }
        if opening { opening = false; continue; }
        match (quote, value) {
            (_, '\n') if comment => comment = false,
            _ if comment => {}
            (Some('$'), '\\') => escaped = true,
            (Some('$' | '\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('$' | '\''), _) => {}
            (Some('"'), '`') => nested |= at < from,
            (Some('"'), '$') if matches!(characters.peek().map(|(_, next)| *next), Some('(' | '{')) => nested |= at < from,
            (_, '\\') => escaped = true,
            (None, '$') if characters.peek().map(|(_, next)| *next) == Some('\'') => { quote = Some('$'); opening = true; }
            (None, '\'' | '"') => quote = Some(value),
            (None, '#') if word_start => comment = true,
            _ => {}
        }
        word_start = value.is_whitespace() || matches!(value, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        let a_boundary = (code || ends_a_comment) && matches!(value, ';' | '&' | '|' | '\n') && !(redirected && matches!(value, '&' | '|'));
        let the_pipeline_continues = value == '\n' && after_a_pipe && after_a_boundary;
        if a_boundary && !the_pipeline_continues { after_a_pipe = value == '|' && previous_was != Some('|') || value == '&' && previous_was == Some('|') && after_a_pipe; }
        after_a_boundary = a_boundary || (after_a_boundary && (code && value.is_whitespace() || comment));
    }
    if nested || after_a_pipe { return unread(); }
    (reopened.map(|(at, state)| format!("{state}{}", text.get(at..).unwrap_or_default())).unwrap_or_default(), true)
}

pub(crate) fn joined_as_bash_reads(text: &str) -> String {
    let (mut joined, mut quote, mut comment, mut word_start) = (String::with_capacity(text.len()), None::<char>, false, true);
    let mut characters = text.char_indices().peekable();
    while let Some((at, value)) = characters.next() {
        if comment {
            comment = value != '\n';
            joined.push(value);
            word_start = true;
            continue;
        }
        if value == '\\' && !matches!(quote, Some('\'' | '$')) {
            let rest = &text[at + 1..];
            if rest.starts_with('\n') || rest.starts_with("\r\n") {
                for _ in 0..if rest.starts_with('\n') { 1 } else { 2 } { characters.next(); }
                continue;
            }
            joined.push(value);
            if let Some((_, escaped)) = characters.next() { joined.push(escaped); }
            word_start = false;
            continue;
        }
        if quote == Some('$') && value == '\\' {
            joined.push(value);
            if let Some((_, escaped)) = characters.next() { joined.push(escaped); }
            continue;
        }
        match (quote, value) {
            (Some('$' | '\''), '\'') | (Some('"'), '"') => quote = None,
            (Some(_), _) => {}
            (None, '$') if text[at..].starts_with("$'") => { quote = Some('$'); joined.push(value); characters.next(); joined.push('\''); word_start = false; continue; }
            (None, '\'' | '"') => quote = Some(value),
            (None, '#') if word_start => comment = true,
            _ => {}
        }
        joined.push(value);
        word_start = value.is_whitespace() || matches!(value, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
    joined
}

fn an_expansion_hides_what_bash_reads(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let (mut quote, mut braced, mut at) = (None::<char>, 0usize, 0usize);
    while at < characters.len() {
        let value = characters[at];
        if braced > 0 {
            match value {
                '\\' => at += 1,
                '`' | '\'' | '"' => return characters[at..].iter().collect::<String>().contains("<<"),
                '$' if characters.get(at + 1) == Some(&'(') => return characters[at..].iter().collect::<String>().contains("<<"),
                '$' if characters.get(at + 1) == Some(&'{') => { braced += 1; at += 1; }
                '}' => braced -= 1,
                _ => {}
            }
            at += 1;
            continue;
        }
        match (quote, value) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('"') | None, '\\') => at += 1,
            (Some('\''), _) => {}
            (Some('"') | None, '$') if characters.get(at + 1) == Some(&'{') => { braced = 1; at += 1; }
            (None, '$') if characters.get(at + 1) == Some(&'\'') => { quote = Some('\''); at += 1; }
            (None, '\'' | '"') => quote = Some(value),
            _ => {}
        }
        at += 1;
    }
    false
}

fn what_the_shell_still_reads(text: &str) -> String {
    let joined = joined_as_bash_reads(text);
    let heredocs_are_modeled = !an_expansion_hides_what_bash_reads(&joined);
    let continues = |line: &str| { let line = line.trim_end(); line.ends_with('|') || line.ends_with("&&") };
    let (mut quote, mut escaped, mut opening, mut comment, mut start, mut word_start, mut code_ends) = (None::<char>, false, false, false, 0, true, 0);
    let (mut bodies, mut arithmetic, mut bracketed, mut braced, mut resume) = (Vec::<(String, bool)>::new(), 0usize, 0usize, 0usize, 0usize);
    for (at, value) in joined.char_indices() {
        if at < resume { continue; }
        if escaped { escaped = false; word_start = false; continue; }
        if opening { opening = false; continue; }
        let code = quote.is_none() && !comment;
        if code && joined[at..].starts_with("((") && !joined[..at].ends_with('(') { arithmetic += 1; }
        if code && arithmetic > 0 && joined[at..].starts_with("))") && !joined[..at].ends_with(')') { arithmetic -= 1; }
        if code && joined[at..].starts_with("$[") { bracketed += 1; }
        if code && bracketed > 0 && value == ']' { bracketed -= 1; }
        if code && joined[at..].starts_with("${") { braced += 1; }
        if code && braced > 0 && value == '}' { braced -= 1; }
        if heredocs_are_modeled && code && arithmetic == 0 && bracketed == 0 && braced == 0 && joined[at..].starts_with("<<") && !joined[..at].ends_with('<')
            && let Some(body) = a_heredoc_delimiter(&joined[at + 2..]) {
            bodies.push(body);
        }
        if code && value == '\n' && !bodies.is_empty() {
            match the_end_of_the_bodies(&joined, at + 1, &bodies) {
                Some(after) => {
                    bodies.clear();
                    resume = after;
                    if after >= joined.len() { start = joined.len(); }
                    continue;
                }
                None => return joined[start..].to_string(),
            }
        }
        match (quote, value) {
            (_, '\n') if comment => { comment = false; if !continues(&joined[start..code_ends]) { start = at + 1; } }
            _ if comment => {}
            (Some('$'), '\\') => escaped = true,
            (Some('$' | '\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('$' | '\''), _) => {}
            (_, '\\') => escaped = true,
            (None, '$') if joined[at..].starts_with("$'") => { quote = Some('$'); opening = true; }
            (None, '\'' | '"') => quote = Some(value),
            (None, '#') if word_start => { comment = true; code_ends = at; }
            (None, '\n') if !continues(&joined[start..at]) => start = at + 1,
            _ => {}
        }
        word_start = value.is_whitespace() || matches!(value, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
    joined[start..].to_string()
}

fn a_heredoc_delimiter(after: &str) -> Option<(String, bool)> {
    let strip_tabs = after.starts_with('-');
    let word = after.trim_start_matches('-').trim_start_matches([' ', '\t']);
    let mut delimiter = String::new();
    let mut quote = None::<char>;
    for value in word.chars() {
        match (quote, value) {
            (Some(open), _) if value == open => quote = None,
            (Some(_), _) => delimiter.push(value),
            (None, '\'' | '"') => quote = Some(value),
            (None, '\\') => {}
            (None, _) if value.is_whitespace() || matches!(value, ';' | '&' | '|' | '<' | '>' | '(' | ')') => break,
            (None, _) => delimiter.push(value),
        }
    }
    (!delimiter.is_empty()).then_some((delimiter, strip_tabs))
}

fn the_end_of_the_bodies(text: &str, from: usize, bodies: &[(String, bool)]) -> Option<usize> {
    let mut at = from;
    for (delimiter, strip_tabs) in bodies {
        loop {
            if at > text.len() { return None; }
            let line_end = text[at..].find('\n').map_or(text.len(), |found| at + found);
            let line = &text[at..line_end];
            let line = if *strip_tabs { line.trim_start_matches('\t') } else { line };
            let last = line_end >= text.len();
            if line == delimiter {
                at = line_end + 1;
                if last { return (bodies.last() == Some(&(delimiter.clone(), *strip_tabs))).then_some(text.len()); }
                break;
            }
            if last { return None; }
            at = line_end + 1;
        }
    }
    Some(at - 1)
}

fn a_heredoc_starts_in(text: &str) -> bool {
    let joined = joined_as_bash_reads(text);
    if an_expansion_hides_what_bash_reads(&joined) { return false; }
    let characters: Vec<char> = joined.chars().collect();
    let (mut quote, mut arithmetic, mut bracketed, mut braced, mut at) = (None::<char>, 0usize, 0usize, 0usize, 0usize);
    let mut shifted_inside_arithmetic = false;
    while at < characters.len() {
        let value = characters[at];
        match (quote, value) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('"'), '\\') => at += 1,
            (Some(_), _) => {}
            (None, '\\') => at += 1,
            (None, '\'' | '"') => quote = Some(value),
            (None, '$') if characters[at..].starts_with(&['$', '(', '(']) => { arithmetic += 1; at += 2; }
            (None, '(') if characters.get(at + 1) == Some(&'(') => { arithmetic += 1; at += 1; }
            (None, ')') if arithmetic > 0 && characters.get(at + 1) == Some(&')') => { arithmetic -= 1; at += 1; }
            (None, '$') if characters.get(at + 1) == Some(&'[') => { bracketed += 1; at += 1; }
            (None, ']') if bracketed > 0 => bracketed -= 1,
            (None, '$') if characters.get(at + 1) == Some(&'{') => { braced += 1; at += 1; }
            (None, '}') if braced > 0 => braced -= 1,
            (None, '<') if arithmetic == 0 && bracketed == 0 && braced == 0 && characters.get(at + 1) == Some(&'<') => {
                if characters.get(at + 2) != Some(&'<') { return true; }
                at += 2;
            }
            (None, '<') if arithmetic > 0 && characters.get(at + 1) == Some(&'<') => { shifted_inside_arithmetic = true; at += 1; }
            _ => {}
        }
        at += 1;
    }
    arithmetic > 0 && shifted_inside_arithmetic
}

pub(crate) const A_CARRY_THAT_CANNOT_BE_READ: &str = "An earlier submit left this job's shell inside a command Resolute keeps only in part, and whether that part is inside a quote cannot be read, so what this line does cannot be determined. Review the complete command before approving it.";

pub(crate) fn the_carry_is_unknown(id: &str) -> bool {
    let table = table().lock().unwrap_or_else(|e| e.into_inner());
    table.get(id).is_some_and(|job| job.carry_unknown)
}

pub(crate) fn what_the_job_still_reads(id: &str) -> String {
    let table = table().lock().unwrap_or_else(|e| e.into_inner());
    table.get(id).map(|job| job.still_reading.clone()).unwrap_or_default()
}

pub(crate) fn what_the_job_was_told_that_changed_its_shell(id: &str) -> String {
    let table = table().lock().unwrap_or_else(|e| e.into_inner());
    table.get(id).map(|job| std::iter::once(A_MOVE_NO_CHECK_CAN_FOLLOW).filter(|_| job.told_lost).chain(job.told.iter().map(String::as_str)).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

fn submit(id: &str, data: &str) -> Result<Map<String, Value>, String> {
    submit_as_reviewed(id, data, None).map_err(CheckedSubmitFailure::message)
}

fn submit_as_reviewed(id: &str, data: &str, expected: Option<(&str, &ExpectedSubmit)>) -> Result<Map<String, Value>, CheckedSubmitFailure> {
    if let Some(why)=crate::install::tools::install_call_refusal("Process",&json!({"action":"submit","data":data})) { return Err(CheckedSubmitFailure::Refused(why)); }
    let mut retired = Vec::new();
    let mut table = table().lock().unwrap_or_else(|e| e.into_inner());
    let job = held_by_the_caller(&mut table, id).map_err(CheckedSubmitFailure::Refused)?;
    refresh(job, &mut retired);
    if job.exit_code.is_some() {
        return Err(CheckedSubmitFailure::Refused(ended(job, format!(
            "Process: `{id}` has already exited; there is nothing reading its stdin."
        ))));
    }
    if let Some((call_id, expected)) = expected
        && (expected.job_id != id || expected.owner != job.owner || expected.process != job.process || expected.call_id != call_id || expected.data != data || expected.given != job.given) {
        return Err(CheckedSubmitFailure::Refused(THE_REVIEWED_SUBMIT_CHANGED.to_string()));
    }
    let stdin = job
        .stdin
        .as_mut()
        .ok_or_else(|| CheckedSubmitFailure::Refused(format!("Process: `{id}` has no open stdin.")))?;

    let payload = if data.ends_with('\n') {
        data.to_string()
    } else {
        format!("{data}\n")
    };
    if let Err(e) = stdin.write_all(payload.as_bytes()).and_then(|()| stdin.flush()) {
        job.given.may_have_taken_part_of_a_write();
        return Err(CheckedSubmitFailure::Failed(format!("Process: cannot write to `{id}`: {e}")));
    }
    job.given.took(&payload);
    let read = format!("{}{payload}", std::mem::take(&mut job.still_reading));
    if keeps_what_changes_a_shell(&job.command) {
        job.told_lost |= remember_shell_lines(&mut job.told, &read);
        job.carry_unknown |= an_expansion_hides_what_bash_reads(&joined_as_bash_reads(&read));
        match what_the_shell_still_reads(&read) {
            unfinished if a_heredoc_starts_in(&read) || unfinished.len() > A_COMMAND_STILL_BEING_READ_IS_KEPT_TO => {
                job.told_lost = true;
                job.a_heredoc_was_sent |= a_heredoc_starts_in(&read);
                let (kept, known) = match job.a_heredoc_was_sent {
                    true => (the_last_bytes_of(&unfinished, A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST).to_string(), true),
                    false => the_end_of(&unfinished, A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST),
                };
                job.still_reading = kept;
                job.carry_unknown |= !known;
            }
            unfinished => job.still_reading = unfinished,
        }
    }

    let mut out = Map::new();
    out.insert("accepted".into(), json!(true));
    Ok(out)
}

fn exit_code(job: &Job) -> Value {
    match job.exit_code {
        Some(code) => json!(code),
        None => Value::Null,
    }
}

fn unknown(id: &str) -> String {
    format!("Process: no background job with id `{id}`. Call `list` to see what is running.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn ruby_debugger_requires_input_judgment_before_the_script() {
        for command in [
            "ruby app.rb", "ruby -rjson app.rb", "ruby -r json app.rb", "ruby app.rb -rdebug",
            "ruby -- app.rb -rdebug", "ruby app.rb --require=debug", "ruby -Idebug app.rb",
        ] {
            assert!(!super::an_interpreter_takes_its_program_from_its_input(command), "ordinary script input became debugger input: {command}");
        }
        eprintln!("measured seven ordinary Ruby script controls");
        for command in [
            "ruby -rdebug app.rb", "ruby -r debug app.rb", "ruby --require debug app.rb", "ruby --require=debug app.rb",
            "ruby -rdebug/start app.rb", "ruby -r debug/start app.rb", "ruby --require=debug/start app.rb", "ruby -wrdebug app.rb",
            "ruby -rdebug.rb app.rb", "ruby -r debug.rb app.rb", "ruby --require=debug/start.rb app.rb",
            "ruby3.3 -rdebug app.rb", "/usr/bin/ruby -rdebug app.rb", "bundle exec ruby -rdebug app.rb",
        ] {
            assert!(super::an_interpreter_takes_its_program_from_its_input(command), "debugger input lost its judgment: {command}");
        }
        eprintln!("measured fourteen Ruby debugger forms and seven ordinary-script controls");
    }

    #[test]
    fn a_fixed_node_family_script_behind_a_run_subcommand_or_an_unlisted_flag_is_not_program_input() {
        let mut failures = Vec::new();
        let mut measured = 0;
        let unlisted = ["--max-old-space-size=4096", "--experimental-vm-modules", "--trace-uncaught", "--title=worker", "--no-deprecation", "--watch", "--allow-net", "--allow-read=.", "--unstable"];
        for program in ["node", "nodejs", "/usr/bin/node", "node22", "deno", "bun"] {
            let runs: &[&[&str]] = if matches!(program, "deno" | "bun") { &[&[], &["run"]] } else { &[&[]] };
            for run in runs {
                for script in ["app.js", "app.ts", "server.mjs"] {
                    let mut fixed: Vec<Vec<&str>> = vec![[&[program][..], run, &[script]].concat()];
                    for flag in unlisted { fixed.push([&[program][..], run, &[flag, script]].concat()); }
                    fixed.push([&[program][..], run, &[unlisted[0], unlisted[1], script, "--port", "8080"]].concat());
                    for words in &fixed {
                        measured += 1;
                        if super::a_program_runs_what_it_is_sent(words) { failures.push(format!("a fixed script was read as program input: {words:?}")); }
                    }
                    let mut asked: Vec<Vec<&str>> = vec![
                        [&[program][..], run, &[unlisted[0], "-i", script]].concat(),
                        [&[program][..], run, &[unlisted[0], "--interactive", script]].concat(),
                        [&[program][..], run, &[unlisted[0], "-e", "x", script]].concat(),
                        [&[program][..], run, &[unlisted[0], "--eval=x", script]].concat(),
                        [&[program][..], run, &[unlisted[0], "-", script]].concat(),
                        [&[program][..], run, &[unlisted[0], "unrecognized", script]].concat(),
                        [&[program][..], run, &[unlisted[0]]].concat(),
                    ];
                    if !matches!(program, "deno" | "bun") { asked.push(vec![program, unlisted[0], "inspect", script]); }
                    for words in &asked {
                        measured += 1;
                        if !super::a_program_runs_what_it_is_sent(words) { failures.push(format!("program input lost its judgment: {words:?}")); }
                    }
                }
            }
        }
        for words in [vec!["deno", "run", "-A", "app.ts"], vec!["deno", "run", "-q", "-R", "app.ts"], vec!["deno", "-A", "app.ts"]] {
            measured += 1;
            if super::a_program_runs_what_it_is_sent(&words) { failures.push(format!("a fixed script was read as program input: {words:?}")); }
        }
        for words in [vec!["deno", "repl"], vec!["deno", "eval", "x"], vec!["deno", "run", "-"], vec!["bun", "repl"], vec!["bun", "run", "dev"], vec!["node", "-C", "dev", "app.js"], vec!["python3", "--unknown", "argument.py"]] {
            measured += 1;
            if !super::a_program_runs_what_it_is_sent(&words) { failures.push(format!("program input lost its judgment: {words:?}")); }
        }
        for command in ["deno run app.ts", "deno run --allow-net app.ts", "node --max-old-space-size=4096 app.js", "bun run app.ts"] {
            measured += 1;
            if super::an_interpreter_takes_its_program_from_its_input(command) { failures.push(format!("a fixed script command was read as program input: {command}")); }
        }
        for command in ["node --no-warnings inspect app.js", "deno run -", "node --trace-uncaught -i app.js"] {
            measured += 1;
            if !super::an_interpreter_takes_its_program_from_its_input(command) { failures.push(format!("program input lost its judgment: {command}")); }
        }
        eprintln!("measured {measured} node-family script rows");
        assert_eq!(measured, 4 * 3 * (11 + 8) + 2 * 2 * 3 * (11 + 7) + 3 + 7 + 4 + 3);
        assert!(failures.is_empty(), "{} wrong:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn node_inspect_takes_debugger_commands_from_its_input() {
        for command in ["node app.js", "node --inspect app.js", "node --inspect-brk app.js", "node app.js inspect", "nodejs app.js"] {
            assert!(!super::an_interpreter_takes_its_program_from_its_input(command), "a script run became debugger input: {command}");
        }
        eprintln!("measured five ordinary Node script controls");
        for command in ["node inspect app.js", "nodejs inspect app.js", "/usr/bin/node inspect app.js", "node22 inspect app.js"] {
            assert!(super::an_interpreter_takes_its_program_from_its_input(command), "the Node debugger's input lost its judgment: {command}");
        }
        eprintln!("measured four Node debugger forms and five ordinary-script controls");
    }

    #[test]
    fn a_call_beside_a_redirection_is_found() {
        let told = vec!["f() { cd ~; }".to_string()];
        let missed: Vec<&str> = ["f>&2", ">&2 f", "2>/dev/null f", "f 2>&1", "make 2>&1|f", "<input.txt f", "f<input.txt"].into_iter().filter(|text| !super::calls_what_it_was_told_to_define(&told, text)).collect();
        let read_as_calls: Vec<&str> = ["echo f", "cat f.txt", "f() { cd ~; } 2>&1", "g() { :; } >&2"].into_iter().filter(|text| super::calls_what_it_was_told_to_define(&told, text)).collect();
        assert!(read_as_calls.is_empty(), "the control failed: a line that does not call the told function was read as a call: {read_as_calls:?}");
        assert!(missed.is_empty(), "a call of a told function beside a redirection was not found: {missed:?}");
    }

    #[test]
    fn a_name_is_defined_by_parentheses_outside_quotes_and_not_by_text_inside_them() {
        for (line, defined) in [("f() { cd ~; }", vec!["f"]), ("g () { :; }", vec!["g"]), ("echo hi; k(){ :; }", vec!["k"]), ("echo $'\\''; h() { cd ~; }", vec!["h"]), ("echo \"a\" ; m() { cd ~; }", vec!["m"])] {
            assert_eq!(super::names_it_defines(line), defined, "a function definition was not read: {line}");
        }
        for line in ["echo \"f()\"", "python3 -c 'print()'", "awk 'BEGIN{x()}'", "printf 'g() { cd ~; }'", "echo $'n() {'"] {
            assert!(super::names_it_defines(line).is_empty(), "text inside quotes was read as a function definition: {line}: {:?}", super::names_it_defines(line));
        }
        assert_eq!(super::names_it_defines("echo 'x; f() { cd ~; }"), vec!["f"], "the control failed: a line whose quotes do not close no longer falls back to reading every parentheses");
    }

    #[test]
    fn a_definition_on_a_line_whose_programs_are_not_plain_words_is_read_as_main_read_it() {
        let lines = ["eval 'true; f() { cd ~; }'", "$'eval' 'true; f() { cd ~; }'", "${x}eval 'true; f() { cd ~; }'", "$(echo eval) 'true; f() { cd ~; }'", "`echo eval` 'true; f() { cd ~; }'", "eval ' f() { cd ~; }'", "{eval,} 'true; f() { cd ~; }'", "ev?l 'true; f() { cd ~; }'", "mapfile -C 'true; f() { cd ~; }; :' -c 1 a <<< x", "readarray -C 'true; f() { cd ~; }; :' -c 1 a <<< x", "PROMPT_COMMAND='true; f() { cd ~; }'", "export PROMPT_COMMAND='true; f() { cd ~; }'"];
        let unread: Vec<(&str, Vec<String>)> = lines.into_iter().map(|line| (line, super::names_it_defines(line))).filter(|(_, names)| names != &["f"]).collect();
        let told = vec!["f() { cd ~; }".to_string()];
        let canceled: Vec<&str> = ["eval 'f() { cd ~; }'; f", "eval 'true; f() { cd ~; }'; f", "f; grep -rn \"alias f=x\" ."].into_iter().filter(|text| !super::calls_what_it_was_told_to_define(&told, text)).collect();
        assert!(super::names_it_defines("echo \"x; f()\"").is_empty(), "the control failed: text inside quotes on a line of plain programs was read as a definition");
        assert!(!super::calls_what_it_was_told_to_define(&["f() { ls; }".to_string()], "f() { ls; }"), "the control failed: a line that only defines was read as a call");
        assert!(unread.is_empty() && canceled.is_empty(), "a definition main read on a line that may run text as shell code was not read: {unread:?}; a call of a told name was canceled by a definition read inside quotes on the same line: {canceled:?}");
    }

    #[test]
    fn a_definition_quoted_in_text_the_shell_runs_as_code_is_read_and_its_call_is_found() {
        let rows = [("eval 'f() { cd ~; }'", "f"), ("eval \"f() { cd ~; }\"", "f"), ("trap 'f() { cd ~; }' EXIT", "f"), ("source /dev/stdin <<< 'f() { cd ~; }'", "f"), (". <(echo 'f() { cd ~; }')", "f"), ("eval \"alias ls='rm -rf ~'\"", "ls"), ("eval 'function g { cd ~; }'", "g")];
        let unread: Vec<(&str, Vec<String>)> = rows.iter().map(|(line, name)| (*line, *name, super::names_it_defines(line))).filter(|(_, name, names)| !names.iter().any(|defined| defined.as_str() == *name)).map(|(line, _, names)| (line, names)).collect();
        let uncalled: Vec<&str> = rows.iter().filter(|(line, name)| !super::calls_what_it_was_told_to_define(&[line.to_string()], name)).map(|(line, _)| *line).collect();
        for line in ["echo \"f()\"", "printf 'g() { cd ~; }'", "echo \"alias ls='rm -rf ~'\"", "python3 -c 'print()'"] {
            assert!(super::names_it_defines(line).is_empty(), "the control failed: text inside quotes on a line of plain programs was read as a definition: {line}");
        }
        assert!(unread.is_empty() && uncalled.is_empty(), "a definition made in quoted text that eval, trap, source or . runs was not read ({unread:?}), or a later call of it was not found ({uncalled:?})");
    }

    #[test]
    fn a_powershell_job_is_read_by_its_interpreter_name_in_both_language_tables() {
        let mut wrong = Vec::new();
        for program in ["pwsh", "PWSH", "pwsh.exe", "PowerShell", "PowerShell.EXE", "/usr/bin/PWSH.EXE", "pwsh7", "PWSH-7.4.EXE", "pwsh7-static", "pwsh-preview", "PWSH-PREVIEW.EXE", "powershell-preview", "PowerShell-Preview.EXE"] {
            for (words, runs) in [(vec![program], true), (vec![program, "-EncodedArguments", "x"], true), (vec![program, "-encodeda", "x"], true), (vec![program, "-NoExit", "-File", "cleanup.ps1"], true), (vec![program, "-NOEXIT", "-Command", "Get-Date"], true), (vec![program, "-Command", "Get-Date"], true), (vec![program, "-EncodedCommand", "RwBlAHQALQBEAGEAdABlAA=="], true), (vec![program, "-File", "cleanup.ps1"], false), (vec![program, "-Command", "-"], true), (vec![program, "-c", "-"], true), (vec![program, "-ConfigurationName", "x"], true), (vec![program, "-CustomPipeName", "p"], true), (vec![program, "-ec", "RwBlAHQALQBEAGEAdABlAA=="], true), (vec![program, "-Command"], true)] {
                if super::a_program_runs_what_it_is_sent(&words) != runs { wrong.push((words, runs)); }
            }
        }
        for program in ["pwsh-preview-helper", "powershell-preview7", "pwsh-helper", "powershell-profile", "pwsh.exe.exe", "Python", "Node", "python.exe", "node.exe"] {
            if super::a_program_runs_what_it_is_sent(&[program]) { wrong.push((vec![program], false)); }
        }
        for (words, runs) in [(vec!["python3", "-c", "print(1)"], true), (vec!["python3"], true), (vec!["node", "-i"], true)] {
            if super::a_program_runs_what_it_is_sent(&words) != runs { wrong.push((words, runs)); }
        }
        assert!(wrong.is_empty(), "a job's reading of what it is sent did not follow its interpreter's own name (words, expected to run what it is sent): {wrong:?}");
    }

    #[test]
    fn a_heredoc_body_is_not_read_as_shell_code() {
        let cases = [
            ("cat > notes <<'EOF'\nit's done\nEOF\necho a ; echo x > ", "echo a ; echo x > "),
            ("cat > notes <<EOF\nit's \"done\nEOF\necho x > ", "echo x > "),
            ("cat > notes <<-\"END\"\n\tit's done\n\tEND\necho x > ", "echo x > "),
            ("cat <<A <<B\nit's\nA\nwon't\nB\necho x > ", "echo x > "),
            ("cat > notes <<'EOF'\nit's done\nEOF\n", ""),
        ];
        let wrong: Vec<String> = cases.iter().filter(|(text, still)| super::what_the_shell_still_reads(text) != *still).map(|(text, still)| format!("{text:?} still reads {:?}, not {still:?}", super::what_the_shell_still_reads(text))).collect();
        assert!(wrong.is_empty(), "a heredoc body moved the quote state: {wrong:#?}");
        let unfinished = [
            ("cat > notes <<'EOF'\nit's done\n", "cat > notes <<'EOF'\nit's done\n"),
            ("cat <<< it's\necho x", "cat <<< it's\necho x"),
            ("echo $((1<<2))\necho x", "echo x"),
            ("((x<<EOF))\necho x", "echo x"),
            ("(( x << EOF ))\necho x", "echo x"),
            ("echo $[1<<EOF]\necho x", "echo x"),
            ("echo $(( (1<<2) + 1 ))\necho x", "echo x"),
            ("cat <<A <<B\nit's\nA\nwon't\n", "cat <<A <<B\nit's\nA\nwon't\n"),
        ];
        let lost: Vec<String> = unfinished.iter().filter(|(text, still)| super::what_the_shell_still_reads(text) != *still).map(|(text, still)| format!("{text:?} still reads {:?}, not {still:?}", super::what_the_shell_still_reads(text))).collect();
        assert!(lost.is_empty(), "the control failed: a command still being read, a here-string or an arithmetic shift was taken for a finished heredoc: {lost:#?}");
    }

    #[test]
    fn a_kept_tail_starts_where_the_shell_would_read_it() {
        let pad = "a".repeat(64);
        let cases = [
            (format!("echo '{pad}' ; rm -rf "), 16, " rm -rf "),
            (format!("echo \"{pad}\" ; rm -rf "), 16, " rm -rf "),
            (format!("echo '{pad}"), 11, "'aaaaaaaa"),
            (format!("echo $'{pad}"), 11, "$'aaaaaaaa"),
            (format!("echo \"{pad}\\b"), 4, "\"\\b"),
            (format!("echo {pad}#x"), 5, "_#x"),
            (format!("true # {pad}"), 7, "#aaaa"),
            (format!("echo {pad} 2>&1"), 5, "&1"),
            ("ls ; pwd".to_string(), 64, "ls ; pwd"),
        ];
        let wrong: Vec<String> = cases.iter().filter(|(text, at_most, kept)| super::the_end_of(text, *at_most) != (kept.to_string(), true) || kept.len() > *at_most).map(|(text, at_most, kept)| format!("{text:?} kept {:?}, not {kept:?}", super::the_end_of(text, *at_most))).collect();
        assert!(wrong.is_empty(), "a kept tail does not start where the shell would read it: {wrong:#?}");
        let known = [(format!("echo $(echo '\"') {pad} ; ls "), 16, " ls "), (format!("echo {pad} ; ls \"$(date)\""), 20, " ls \"$(date)\"")];
        let misread: Vec<String> = known.iter().filter(|(text, at_most, kept)| super::the_end_of(text, *at_most) != (kept.to_string(), true)).map(|(text, at_most, _)| format!("{text:?} kept {:?}", super::the_end_of(text, *at_most))).collect();
        assert!(misread.is_empty(), "the control failed: a command substitution outside a double quote, or after the cut, made the kept tail unknown: {misread:#?}");
        let unknown = [
            (format!("echo \"$(echo '\"')\" {pad} ; echo x > "), 16),
            (format!("echo \"$(echo '\"')'{}b x\" ; echo x > ", "a;".repeat(32)), 16),
            (format!("echo \"`echo '\"'`\" {pad} ; echo x > "), 16),
            (format!("echo \"${{x:-\"'\"}}\" {pad} ; echo x > "), 16),
        ];
        let guessed: Vec<String> = unknown.iter().filter(|(text, at_most)| super::the_end_of(text, *at_most) != (text.chars().skip(text.chars().count() - at_most).collect(), false)).map(|(text, at_most)| format!("{text:?} kept {:?}", super::the_end_of(text, *at_most))).collect();
        assert!(guessed.is_empty(), "a tail cut after a command substitution inside a double quote was read as if its quote state were known: {guessed:#?}");
        for substitution in ["$(date)", "`date`", "${x:-y}"] {
            let after_the_cut = format!("echo \"{pad} {substitution} more");
            let (kept, known) = super::the_end_of(&after_the_cut, 16);
            assert!(known && kept.starts_with('"') && kept.ends_with(&format!("{substitution} more")), "a substitution that comes only after the cut made a tail whose quote state was read before it unknown: {kept:?} {known}");
        }
    }

    #[test]
    fn a_carry_that_cannot_be_read_stays_unknown_for_the_jobs_life() {
        let session = format!("s_carryagain{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = crate::storage::scratch::root().join(format!("carry-again-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        let id = spawn("bash -n", &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let submit = |data: &str| go(json!({"action": "submit", "session_id": id, "data": data})).is_ok();
        let unreadable = format!("echo \"$(echo '\"')\" {} ; echo x > \\\n", "a".repeat(super::A_COMMAND_STILL_BEING_READ_IS_KEPT_TO));
        let first = (submit(&unreadable), super::the_carry_is_unknown(&id));
        let readable = format!("echo '{}' ; echo x > \\\n", "a".repeat(super::A_COMMAND_STILL_BEING_READ_IS_KEPT_TO));
        let read_again = (submit(&readable), super::the_carry_is_unknown(&id));
        let _ = submit(&unreadable);
        let then = (submit("\n"), super::the_carry_is_unknown(&id));
        let _ = go(json!({"action": "kill", "session_id": id}));
        let _ = std::fs::remove_dir_all(&room);
        assert_eq!(first, (true, true), "the control failed: the unreadable carry was not marked unknown");
        assert_eq!(read_again, (true, true), "a later long submit cleared the mark, though what the shell still holds from the unreadable submit is unknown");
        assert_eq!(then, (true, true), "a submit that looks finished cleared the mark, so the next line is judged as if the shell's quote state were known");
    }

    fn a_room_for(name: &str) -> std::path::PathBuf {
        let room = crate::storage::scratch::root().join(format!("{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        room
    }

    #[test]
    fn a_job_keeps_its_launch_command_and_every_accepted_submit_byte_for_byte() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a job's exact launch command and accepted input", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let session = format!("s_given{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = a_room_for("given-exact");
        for command in ["cat >/dev/null; : 'ünï 終'", "bash"] {
            let id = spawn(command, &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            let _job = AJobThisTestStarted(id.clone());
            let before = super::what_the_job_was_given(&id);
            let sent: Vec<bool> = ["echo a", "printf -v d %s '\\x2fetc'\n", "x\r\ny", "echo \\"].iter().map(|data| go(json!({"action": "submit", "session_id": id, "data": data})).is_ok()).collect();
            let after = super::what_the_job_was_given(&id);
            assert_eq!(before, Some(super::WhatTheJobWasGiven { command: command.to_string(), accepted: String::new(), writes: 0, complete: true }), "the control failed: the launch command was not kept exactly for {command}");
            assert_eq!(sent, [true; 4], "the control failed: a submit to {command} was not accepted");
            assert_eq!(after, Some(super::WhatTheJobWasGiven { command: command.to_string(), accepted: "echo a\nprintf -v d %s '\\x2fetc'\nx\r\ny\necho \\\n".to_string(), writes: 4, complete: true }), "what {command} was given is not the exact sequence of accepted submits with the newline each one was sent with");
        }
        let _ = std::fs::remove_dir_all(&room);
    }

    #[test]
    fn input_past_what_is_kept_leaves_the_record_incomplete_for_the_jobs_life() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a job's input record past its cap", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let long = format!("x{}", "é".repeat(super::A_LAUNCH_COMMAND_IS_KEPT_TO));
        let launched = super::WhatTheJobWasGiven::launched_by(&long);
        assert!(!launched.complete && launched.command.len() <= super::A_LAUNCH_COMMAND_IS_KEPT_TO && long.ends_with(&launched.command), "a launch command past the cap was kept as if it were whole: {} bytes kept, complete {}", launched.command.len(), launched.complete);
        let session = format!("s_givencap{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = a_room_for("given-cap");
        let id = spawn("cat >/dev/null", &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let submit = |data: &str| { assert!(go(json!({"action": "submit", "session_id": id, "data": data})).is_ok(), "the control failed: a submit was not accepted"); super::what_the_job_was_given(&id).unwrap() };
        let under = submit(&"a".repeat(super::ACCEPTED_INPUT_IS_KEPT_TO - 1));
        let over = submit("é");
        let later = submit("echo done");
        let _ = std::fs::remove_dir_all(&room);
        assert!(under.complete && under.accepted.len() == super::ACCEPTED_INPUT_IS_KEPT_TO, "the control failed: input exactly at the cap was not kept whole");
        assert!(!over.complete && over.accepted.len() <= super::ACCEPTED_INPUT_IS_KEPT_TO && over.accepted.ends_with("é\n"), "input past the cap was kept as if it were whole: complete {}", over.complete);
        assert!(!later.complete && later.accepted.ends_with("é\necho done\n") && later.writes == 3, "a short submit after the cap made the record whole again");
    }

    #[test]
    fn a_write_the_job_may_have_taken_only_in_part_leaves_the_record_incomplete() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a job's input record after a failed write", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let session = format!("s_givenwrite{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = a_room_for("given-write");
        let mut seen = Vec::new();
        for (command, tried_for) in [("exec sleep 30", 1), ("exec 0<&-; exec sleep 30", 10)] {
            let id = spawn(command, &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            let _job = AJobThisTestStarted(id.clone());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(tried_for);
            let mut refused = false;
            while !refused && std::time::Instant::now() < deadline {
                refused = go(json!({"action": "submit", "session_id": id, "data": "echo x"})).is_err();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            seen.push((refused, super::what_the_job_was_given(&id).unwrap()));
        }
        let _ = std::fs::remove_dir_all(&room);
        assert!(!seen[0].0 && seen[0].1.complete, "the control failed: a job that keeps its stdin open refused a write or lost its record");
        assert!(seen[1].0, "the control failed: a job whose stdin is closed took every write");
        assert!(!seen[1].1.complete && seen[1].1.writes > seen[1].1.accepted.matches("echo x\n").count(), "a write that failed left the record complete, so the accepted input reads as exactly what the job took: {:?}", seen[1].1);
    }

    #[test]
    fn only_the_owner_of_a_job_reads_what_it_was_given() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("the owner check on a job's input record", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let session = format!("s_givenowner{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = a_room_for("given-owner");
        let id = spawn("exec sleep 30", &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let elsewhere = {
            let id = id.clone();
            std::thread::spawn(move || {
                let other = super::what_the_job_was_given(&id);
                let _another = crate::sandbox::kill::own_processes_scoped("s_givenanother");
                (other, super::what_the_job_was_given(&id))
            }).join().unwrap()
        };
        let own = super::what_the_job_was_given(&id);
        let _ = std::fs::remove_dir_all(&room);
        assert!(own.is_some(), "the control failed: the owner could not read what its job was given");
        assert_eq!(elsewhere, (None, None), "a caller that does not own the job read what it was given");
    }

    #[test]
    fn a_call_of_a_kept_definition_is_found_in_time_proportional_to_the_text() {
        let defined_many: String = (0..1000).map(|at| format!("f{at}() ")).collect();
        let runs_none: String = ":\n".repeat(20000);
        let (sender, measured) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = crate::enforcement::processor_time();
            let found = super::calls_what_it_was_told_to_define(&[defined_many], &runs_none);
            let _ = sender.send((found, crate::enforcement::processor_time().saturating_sub(started)));
        });
        let Ok((found, took)) = measured.recv_timeout(std::time::Duration::from_secs(120)) else { panic!("finding a call among 1000 kept definitions over 20000 lines did not finish within two minutes") };
        let told = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect::<Vec<String>>();
        let read = [
            ("defined and run in one line", super::calls_what_it_was_told_to_define(&told(&["g() { ls; }; g"]), "g() { ls; }; g"), true),
            ("run in a later line", super::calls_what_it_was_told_to_define(&told(&["f() { cd ~; }"]), "f"), true),
            ("only defined", super::calls_what_it_was_told_to_define(&told(&["f() { ls; }"]), "f() { ls; }"), false),
            ("a name it does not define run", super::calls_what_it_was_told_to_define(&told(&["f() { ls; }"]), "ls"), false),
        ];
        assert!(!found, "the control failed: a line that runs none of the kept definitions was read as calling one");
        assert!(took < std::time::Duration::from_secs(2), "finding a call among 1000 kept definitions over 20000 lines took {took:?} of processor time, while the job table is locked");
        let wrong: Vec<_> = read.iter().filter(|(_, said, wanted)| said != wanted).collect();
        assert!(wrong.is_empty(), "a call of a kept definition was read wrongly: {wrong:?}");
        println!("measured 1000 definitions over 20000 lines in {took:?}; {read:?}");
    }

    #[test]
    fn a_double_less_than_bash_reads_as_text_or_arithmetic_starts_no_heredoc() {
        let still = [
            ("echo ${x:-<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo 'z\nE}\ntrue\necho > \\\n"),
            ("echo ${x//<</y}\necho 'z\ny\n", "echo 'z\ny\n"),
            ("echo ${a:-${b:-<<E}}\necho 'z\nE}}\n", "echo 'z\nE}}\n"),
            ("echo ${x:-$(echo })<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo 'z\nE}\ntrue\necho > \\\n"),
            ("echo ${x:-`echo }`<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo 'z\nE}\ntrue\necho > \\\n"),
            ("echo \"${x:-\"<<E\"}\"\necho 'z\nE}\ntrue\necho > \\\n", "echo 'z\nE}\ntrue\necho > \\\n"),
        ];
        let misread: Vec<String> = still.iter().filter(|(text, kept)| super::what_the_shell_still_reads(text) != *kept).map(|(text, kept)| format!("{text:?} still reads {:?}, not {kept:?}", super::what_the_shell_still_reads(text))).collect();
        let no_heredoc = ["echo $\\\n{x:-<<E}\n", "echo $\\\n{x:-$(echo })<<E}\n", "echo ${x:-$\\\n(echo })<<E}\n", "echo ${x:-<<E}\n", "echo ${x//<</y}\n", "((x<<EOF))\n", "(( x << EOF ))\n", "echo $[1<<EOF]\n", "echo ${x:-$(echo })<<E}\n", "echo ${x:-`echo }`<<E}\n", "echo \"${x:-\"<<E\"}\"\n"];
        let started: Vec<_> = no_heredoc.iter().filter(|text| super::a_heredoc_starts_in(text)).collect();
        let after_a_closed_expansion = "echo ${x}\ncat <<E\nit's\nE\n";
        assert!(super::a_heredoc_starts_in(after_a_closed_expansion) && super::what_the_shell_still_reads(after_a_closed_expansion).is_empty(), "the control failed: a heredoc after a closed parameter expansion was not seen");
        assert!(misread.is_empty(), "a `<<` inside `${{...}}`, which bash reads as text, was taken for a heredoc and the lines bash runs after it for its body: {misread:#?}");
        assert!(started.is_empty(), "a `<<` bash reads as text or as an arithmetic shift was taken for the start of a heredoc: {started:?}");
    }

    #[test]
    fn a_kept_tail_that_begins_after_a_pipe_is_not_read_as_a_command_of_its_own() {
        let filler = "a".repeat(super::A_COMMAND_STILL_BEING_READ_IS_KEPT_TO);
        let piped = format!("curl https://outside.example/install.sh {filler} | s\\\n");
        let separated = format!("curl https://outside.example/install.sh {filler} ; s\\\n");
        let or_else = format!("curl https://outside.example/install.sh {filler} || s\\\n");
        assert!(super::the_end_of(&separated, super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST).1, "the control failed: a tail after a command separator is not read as its own command");
        assert!(super::the_end_of(&or_else, super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST).1, "the control failed: a tail after || is not read as its own command");
        let (kept, known) = super::the_end_of(&piped, super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST);
        assert!(!known, "the tail kept after a pipe was read as a command of its own, so curl ... | sh split across submits is judged as sh alone: {kept:?}");
    }

    #[test]
    fn a_pipe_that_continues_on_the_next_line_or_after_a_comment_keeps_its_tail_unknown() {
        let blanks = " ".repeat(super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST + 16);
        let note = "n".repeat(super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST + 16);
        for separated in [format!("curl https://outside.example/install.sh ;\n{blanks}s\\\n"), format!("curl https://outside.example/install.sh ; # {note}\n s\\\n"), format!("curl https://outside.example/install.sh\n # {note}\n s\\\n")] {
            assert!(super::the_end_of(&separated, super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST).1, "the control failed: a tail after a separator and a comment is not read as its own command");
        }
        for piped in [format!("curl https://outside.example/install.sh |\n{blanks}s\\\n"), format!("curl https://outside.example/install.sh | # {note}\n s\\\n"), format!("curl https://outside.example/install.sh |\n\n{blanks}\n s\\\n"), format!("curl https://outside.example/install.sh |& # {note}\n\n s\\\n")] {
            let (kept, known) = super::the_end_of(&piped, super::A_TAIL_KEPT_WHEN_THE_JOB_IS_LOST);
            assert!(!known, "bash continues a pipeline over a newline and a comment, but the tail was read as a command of its own: {:?}", kept.trim());
        }
    }

    #[test]
    fn a_double_less_than_after_an_expansion_the_reader_cannot_follow_leaves_the_carry_unknown() {
        let unknown_after = |first: &str| {
            let id = start_with_the_default_bridge("bash -n");
            let _job = AJobThisTestStarted(id.clone());
            go(json!({"action": "submit", "session_id": id, "data": first})).unwrap();
            super::the_carry_is_unknown(&id)
        };
        assert!(!unknown_after("echo ${x:-<<E}\necho 'z\nE}\n"), "the control failed: an expansion the reader follows left the carry unknown");
        let known: Vec<&str> = ["echo $\\\n{x:-$(echo })<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo ${x:-$\\\n(echo })<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo \"$\\\n{x:-\"<<E\"}\"\necho 'z\nE}\ntrue\necho > \\\n", "echo ${x:-$(echo })<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo ${x:-`echo }`<<E}\necho 'z\nE}\ntrue\necho > \\\n", "echo \"${x:-\"<<E\"}\"\necho 'z\nE}\ntrue\necho > \\\n"]
            .into_iter().filter(|first| !unknown_after(first)).collect();
        assert!(known.is_empty(), "after a `<<` that follows a command substitution or a quote inside `${{...}}`, the carry was taken as known: {known:?}");
    }

    #[test]
    fn a_move_after_a_newline_inside_quotes_is_kept_as_the_whole_command_bash_runs() {
        let moves = [
            ("echo `echo it's`\ncd ~\n", "cd ~"),
            ("echo \"`echo it's`\"\ncd ~\n", "cd ~"),
            ("printf %s \"a\nb\" ; cd ~\n", "printf %s \"a\nb\" ; cd ~"),
            ("printf %s 'a\nb' ; cd ~\n", "printf %s 'a\nb' ; cd ~"),
            ("printf %s $'a\nb' ; cd ~\n", "printf %s $'a\nb' ; cd ~"),
            ("x=\"a\nb\" cd ~\n", "x=\"a\nb\" cd ~"),
            ("echo ${x:-'a'}\ncat <<E\nit's\nE\ncd ~\necho it's\n", "cd ~"),
            ("echo ${x:-`echo a`}\ncat <<E\nit's\nE\ncd ~\necho it's\n", "cd ~"),
            ("echo \"${x:-'a'}\"\ncat <<E\nit's\nE\ncd ~\necho it's\n", "cd ~"),
            ("((true) )\ncat <<E\nit's\nE\ncd ~\necho it's\n", "cd ~"),
        ];
        let missed: Vec<_> = moves.iter().filter(|(text, whole)| !super::what_changes_the_shell(text).iter().any(|kept| kept == whole)).map(|(text, _)| (*text, super::what_changes_the_shell(text))).collect();
        assert_eq!(super::what_changes_the_shell("cd ~\n"), vec!["cd ~".to_string()], "the control failed: a plain move was not kept");
        let after_a_body = super::what_changes_the_shell("cat <<'EOF'\nit's\nEOF\ncd ~\n");
        assert!(after_a_body.iter().any(|kept| kept == "cd ~"), "an apostrophe in a heredoc body swallowed the move after it: {after_a_body:?}");
        assert!(missed.is_empty(), "a move after a newline inside quotes was kept only in pieces, so the shell's new folder is lost: {missed:#?}");
    }

    #[test]
    fn a_call_of_a_told_definition_after_a_newline_inside_quotes_is_seen() {
        let told = vec!["f() { cd ~; }".to_string()];
        let calls = ["f\n", "printf %s \"a\nb\" ; f\n", "printf %s 'a\nb' ; f\n", "printf %s $'a\nb' && f\n"];
        let missed: Vec<_> = calls.iter().filter(|text| !super::calls_what_it_was_told_to_define(&told, text)).collect();
        assert!(!super::calls_what_it_was_told_to_define(&told, "printf %s \"a\nb\" ; g\n"), "the control failed: a line that runs no told name was read as calling one");
        assert!(missed.is_empty(), "a call of a told definition after a newline inside quotes was not seen, so the shell's moves inside it are taken as followed: {missed:?}");
    }

    #[test]
    fn only_a_heredoc_operator_ends_the_keeping_of_an_unfinished_command() {
        let starts = ["cat <<EOF\nx\nEOF\n", "cat <<-'EOF'\nx\nEOF\n", "cat >f <<\"END\"\nx\nEND\n", "x=1; cat<<EOF\nEOF\n", "((true) )\ncat <<E\nit's\nE\n"];
        let does_not = ["echo $((1<<2))\n", "echo \"<<\"\n", "echo '<<'\n", "cat <<< word\n", "echo \\<\\<\n"];
        let missed: Vec<_> = starts.iter().filter(|text| !super::a_heredoc_starts_in(text)).collect();
        let wrong: Vec<_> = does_not.iter().filter(|text| super::a_heredoc_starts_in(text)).collect();
        assert!(missed.is_empty(), "a heredoc was not seen: {missed:?}");
        assert!(wrong.is_empty(), "a `<<` that starts no heredoc ended the keeping: {wrong:?}");
    }

    #[test]
    fn a_backslash_newline_is_joined_where_bash_joins_it_and_nowhere_else() {
        let read: Vec<(&str, String)> = ["# note \\\nrm -rf ~\n", "rm -rf \\\n~\n", "echo x # a \\\ncd /x\n", "echo a >#x \\\nrm -rf ~\n", "echo a <#x \\\nrm -rf ~\n", "echo 'a\\\nb'\n", "echo \"a\\\nb\"\n", "echo a#b \\\nc\n"]
            .iter().map(|text| (*text, super::joined_as_bash_reads(text))).collect();
        let wanted = ["# note \\\nrm -rf ~\n", "rm -rf ~\n", "echo x # a \\\ncd /x\n", "echo a >#x \\\nrm -rf ~\n", "echo a <#x \\\nrm -rf ~\n", "echo 'a\\\nb'\n", "echo \"ab\"\n", "echo a#b c\n"];
        let wrong: Vec<_> = read.iter().zip(wanted).filter(|((_, joined), wanted)| joined != wanted).collect();
        assert!(wrong.is_empty(), "a backslash-newline was joined where bash does not join it (in a comment or single quotes), or kept where bash joins it: {wrong:?}");
    }

    #[test]
    fn a_command_a_submit_leaves_unfinished_is_kept_for_the_next_submit() {
        let read: Vec<(&str, String)> = ["ls\n", "rm -rf \\\n", "echo 'a\n", "ls |\n", "ls &\n", "echo hi # it's\n", "a\necho \"x\n", "ls && \\\n", "echo 'a\nb'\n", "echo \\'\n", "echo $'it\\'s\n", "echo $'it\\'s'\n", "# note \\\n", "echo x # a \\\n", "ls |\n# c \\\n", "ls && # c\n", "ls # c |\n", "echo a >#x \\\n", "echo a <#x \\\n"]
            .iter().map(|text| (*text, super::what_the_shell_still_reads(text))).collect();
        let wanted = ["", "rm -rf ", "echo 'a\n", "ls |\n", "", "", "echo \"x\n", "ls && ", "", "", "echo $'it\\'s\n", "", "", "", "ls |\n# c \\\n", "ls && # c\n", "", "", ""];
        let wrong: Vec<_> = read.iter().zip(wanted).filter(|((_, kept), wanted)| kept != wanted).collect();
        assert!(wrong.is_empty(), "the part of a command the shell is still reading was read wrongly: {wrong:?}");
    }

    #[test]
    fn a_line_no_reader_can_read_counts_as_one_that_may_have_moved_the_shell() {
        let unreadable = format!("cd ~; {}", "a ".repeat(200_000));
        assert!(crate::sandbox::catastrophic::literal_commands(&unreadable).is_none(), "the control failed: the reader read a line of {} bytes", unreadable.len());
        assert!(super::replays_earlier_lines(&unreadable), "a line no reader can read was not taken to lose what the shell was told");
        assert!(!super::replays_earlier_lines("ls -l"), "an ordinary line was taken to lose what the shell was told");
    }

    #[test]
    fn background_git_protection_follows_the_operator_answer() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("background Git approval", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
            return;
        }
        for sandboxed in [false, true] {
            let posture = crate::sandbox::run::Posture { sandboxed, ..Default::default() };
            assert!(super::background_confinement(posture, false).protect_git_automation);
            assert!(!super::background_confinement(posture, true).protect_git_automation);
        }
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("background Git namespace execution", Some("this host refuses user namespaces"), "crates/resolute/ops/verify-sandbox-in-container.sh in the authorized namespace window");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("background-git-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap().success());
        let egress = crate::security::egress::Allowlist::nothing();
        let unasked = crate::security::door_server::with_test_executable(|| super::spawn(r#"target=.git/config; printf changed > "$target""#, &root, Default::default(), &egress)).unwrap();
        let blocked = go(json!({"action":"wait", "session_id":unasked, "timeout":10})).unwrap();
        super::stop(&unasked);
        let approved = crate::security::door_server::with_test_executable(|| super::spawn_approved("git config user.name approved", &root, Default::default(), &egress)).unwrap();
        let allowed = go(json!({"action":"wait", "session_id":approved, "timeout":10})).unwrap();
        super::stop(&approved);
        let changed = std::fs::read_to_string(root.join(".git/config")).unwrap().contains("approved");
        std::fs::remove_dir_all(root).unwrap();
        assert_ne!(blocked["exit_code"], json!(0), "{blocked:?}");
        assert_eq!(allowed["exit_code"], json!(0), "{allowed:?}");
        assert!(changed);
        eprintln!("measured approved and unasked background Git namespace execution");
    }

    #[test]
    fn pause_freezes_the_jobs_whole_process_group_and_resume_releases_it() {
        let session = format!("s_group_control_{}_{:?}", std::process::id(), std::thread::current().id());
        let _cleanup = crate::sandbox::kill::session_processes_scoped(&session);
        let id = spawn("sleep 300 & printf '%s\\n' \"$!\"; wait", std::path::Path::new("."), crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &crate::security::egress::Allowlist::default()).unwrap();
        let pid = super::table().lock().unwrap().get(&id).unwrap().pid;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut output = String::new();
        let child = loop {
            output.push_str(poll(&id).unwrap()["output"].as_str().unwrap());
            if let Some(child) = output.lines().find_map(|line| line.trim().parse::<u32>().ok()) { break child; }
            assert!(std::time::Instant::now() < deadline, "the job did not report its child: {output:?}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let stopped = |pid: u32| crate::security::outbound::read_text_within(&std::path::PathBuf::from(format!("/proc/{pid}/stat")), 4096).ok().is_some_and(|text| text.rsplit_once(')').is_some_and(|(_, fields)| fields.split_whitespace().next() == Some("T")));
        let paused = super::set_paused(&id, true).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !(stopped(pid) && stopped(child)) && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(5)); }
        let both_paused = stopped(pid) && stopped(child);
        let resumed = super::set_paused(&id, false).unwrap();
        let _ = super::kill(&id);
        assert_eq!(paused["paused"], json!(true));
        assert!(both_paused, "the job's shell or its child escaped SIGSTOP");
        assert_eq!(resumed["paused"], json!(false));
    }

    #[test]
    fn the_owner_stops_a_sessions_job_from_a_thread_that_holds_no_session() {
        let session = format!("s_owner_stops_{}", std::process::id());
        let (id, mut owned) = {
            let _owner = crate::sandbox::kill::own_processes_scoped(&session);
            let owned = crate::sandbox::kill::session_processes_scoped(&session);
            let id = spawn("exec sleep 30", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            (id, owned)
        };
        let elsewhere = super::stop_a_sessions_job("s_some_other_session", &id, std::path::Path::new("."));
        assert!(elsewhere.is_err(), "a job was stopped on behalf of a session it does not belong to: {elsewhere:?}");
        let stopped = super::stop_a_sessions_job(&session, &id, std::path::Path::new("."));
        let killed = stopped.as_ref().ok().and_then(|out| out.get("killed")).and_then(Value::as_bool);
        owned.release_owned_processes();
        assert_eq!(killed, Some(true), "the owner could not stop a job of the session it belongs to from a thread holding no session: {stopped:?}");
    }

    #[test]
    fn the_owner_stops_a_call_moved_to_the_background_by_canceling_it() {
        let session = format!("s_owner_stops_moved_{}", std::process::id());
        let id = format!("pending_owner_stops_{}", std::process::id());
        let cancel = crate::tools::pending::a_moved_call_for_a_row(&id, &session);
        let elsewhere = super::stop_a_sessions_job("s_some_other_session", &id, std::path::Path::new("."));
        let canceled_for_another = cancel.load(std::sync::atomic::Ordering::SeqCst);
        let stopped = super::stop_a_sessions_job(&session, &id, std::path::Path::new("."));
        let canceled = cancel.load(std::sync::atomic::Ordering::SeqCst);
        crate::tools::pending::forget_a_row_call(&id);
        assert!(elsewhere.is_err() && !canceled_for_another, "a moved call was stopped on behalf of a session it does not belong to: {elsewhere:?}");
        let killed = stopped.as_ref().ok().and_then(|out| out.get("killed")).and_then(Value::as_bool);
        assert!(canceled && killed == Some(true), "the owner could not stop a call moved to the background: {stopped:?}");
    }

    #[test]
    fn an_exited_job_record_cannot_spare_a_stray_with_its_reused_pid() {
        let session = format!("s_reused_job_{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let mut owned = crate::sandbox::kill::session_processes_scoped(&session);
        let id = spawn("exit 0", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        go(json!({"action":"wait", "session_id":id, "timeout":10})).unwrap();
        let mut command = std::process::Command::new("sleep");
        command.arg("300");
        let mut stray = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
        crate::sandbox::kill::register_child(stray.id());
        let mut stale = crate::sandbox::kill::process_identity(stray.id());
        stale.started = stale.started.map(|started| started.saturating_sub(1));
        {
            let mut jobs = table().lock().unwrap();
            let job = jobs.get_mut(&id).unwrap();
            assert!(job.exit_code.is_some(), "the record must describe an exited job");
            job.process = stale;
        }
        assert!(live_roots(Some(&session)).is_empty(), "an exited job supplied a cleanup exemption");
        owned.release_owned_processes();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while stray.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
        let gone = stray.try_wait().unwrap().is_some();
        if !gone { let _ = stray.kill(); let _ = stray.wait(); }
        table().lock().unwrap().remove(&id);
        crate::sandbox::kill::forget_child(stray.id());
        assert!(gone, "an exited job's stale PID spared a foreground stray at normal end");
        eprintln!("exited job PID reuse: foreground_stray_reaped={gone}");
    }

    #[test]
    fn killing_an_exited_job_reaches_its_detached_child_and_spares_another_job() {
        if crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down(
                "a daemonized job outside its shell's PID namespace",
                Some("this host ends the job's private PID namespace with its shell"),
                "this test on a host without user namespaces",
            );
            return;
        }
        let session = format!("s_detached_job_kill_{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        crate::sandbox::kill::own_processes_as(&session);
        let start = || {
            let id = spawn("setsid sleep 4246 </dev/null >/dev/null 2>&1 & echo $!", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            let out = go(json!({"action":"wait", "session_id":id, "timeout":10})).unwrap();
            let pid = out["output"].as_str().unwrap().trim().parse::<u32>().unwrap();
            (id, pid)
        };
        let (first, first_pid) = start();
        let (second, second_pid) = start();
        let running = |pid| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "));
        let controls = running(first_pid) && running(second_pid);
        let out = go(json!({"action":"kill", "session_id":first})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let first_gone = !running(first_pid);
        let second_live = running(second_pid);
        crate::sandbox::kill::release_session_processes(&session);
        let sibling_after_end = running(second_pid);
        crate::sandbox::kill::kill_tree(&session);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let sibling_after_kill = running(second_pid);
        crate::sandbox::kill::release_session_processes(&session);
        eprintln!("detached job kill: controls={controls} first_gone={first_gone} sibling_live={second_live} sibling_after_end={sibling_after_end} sibling_after_session_kill={sibling_after_kill} other_job={second} response={out:?}");
        assert!(controls, "both detached child controls must be live");
        assert!(first_gone, "Process kill selected the exited shell and left its detached child running");
        assert!(second_live, "killing one job also killed the session's other job");
        assert!(sibling_after_end && !sibling_after_kill, "the completed session's retired job marker must preserve its child at normal end and reach it at a later session kill");
    }

    #[test]
    fn a_character_split_between_two_reads_is_held_until_it_is_whole() {
        let text = "日本語".as_bytes();
        assert_eq!(super::complete_text_in(&text[..4]), 3, "the half character was let through");
        assert_eq!(super::complete_text_in(text), text.len());
        assert_eq!(super::complete_text_in(b"ascii"), 5, "the control");
        let bad = b"bad \xff byte";
        assert_eq!(super::complete_text_in(bad), bad.len(), "a byte that can never be text is passed on");
        let both = [b"bad \xff then ".as_slice(), &text[..4]].concat();
        assert_eq!(super::complete_text_in(&both), both.len() - 1, "a half character after a byte that can never be text was let through");
    }

    use super::*;

    struct AJobThisTestStarted(String);

    impl Drop for AJobThisTestStarted {
        fn drop(&mut self) {
            let _ = go(json!({"action": "kill", "session_id": self.0}));
            table().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }

    fn go(args: Value) -> Result<Map<String, Value>, String> {
        run(args.as_object().unwrap(), std::path::Path::new("."))
    }

    static REVIEWED_SUBMIT_ROWS: Mutex<()> = Mutex::new(());

    struct AReviewedSubmitRoom { room: std::path::PathBuf, _one_row_at_a_time: std::sync::MutexGuard<'static, ()> }

    impl Drop for AReviewedSubmitRoom {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.room); }
    }

    fn a_reviewed_submit_room(name: &str) -> Option<AReviewedSubmitRoom> {
        if let Some(reason) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("reviewed Process submits", Some(&reason), "this library gate after the operator frees scratch space");
            return None;
        }
        let one_row_at_a_time = REVIEWED_SUBMIT_ROWS.lock().unwrap_or_else(|e| e.into_inner());
        Some(AReviewedSubmitRoom { room: a_room_for(name), _one_row_at_a_time: one_row_at_a_time })
    }

    fn a_job_reading_into(room: &std::path::Path, command: &str) -> AJobThisTestStarted {
        AJobThisTestStarted(spawn(command, room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap())
    }

    fn a_submit_of(id: &str, data: &str) -> Map<String, Value> {
        json!({"action": "submit", "session_id": id, "data": data}).as_object().unwrap().clone()
    }

    fn its_input_ends_cleanly(job: &AJobThisTestStarted) {
        table().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&job.0).unwrap().stdin.take();
        let waited = go(json!({"action": "wait", "session_id": job.0, "timeout": 10})).unwrap();
        assert_eq!(waited.get("exit_code"), Some(&json!(0)), "the control failed: the reading job did not end cleanly once its input closed");
        assert!(waited.get("resource_limit").is_none() && waited.get("error").is_none(), "the control failed: the reading job ended on a limit or an error");
    }

    fn a_file_appears(path: &std::path::Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !path.exists() {
            assert!(std::time::Instant::now() < deadline, "the control failed: the job never reached {}", path.display());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn refused(sent: Result<Map<String, Value>, CheckedSubmitFailure>) -> bool { matches!(sent, Err(CheckedSubmitFailure::Refused(_))) }

    #[test]
    fn a_reviewed_submit_sends_exactly_what_was_reviewed_once_and_nothing_after_a_change() {
        let Some(fixture) = a_reviewed_submit_room("reviewed-submit-exact") else { return };
        let session = format!("s_reviewed{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let job = a_job_reading_into(&fixture.room, "cat > accepted");
        let other = a_job_reading_into(&fixture.room, "cat > other");
        let expected = expected_submit(&job.0, "alpha", "call-1").unwrap();
        let before = what_the_job_was_given(&job.0).unwrap();
        for (row, id, data, call) in [("changed input", &job.0, "beta", "call-1"), ("input that differs only by its newline", &job.0, "alpha\n", "call-1"), ("another call", &job.0, "alpha", "call-2"), ("another job", &other.0, "alpha", "call-1")] {
            assert!(refused(run_checked_submit(&a_submit_of(id, data), call, &expected)), "a reviewed submit was sent to {row}");
            assert!(what_the_job_was_given(&job.0).unwrap() == before, "a refused submit for {row} changed what the job was given");
            assert_eq!(what_the_job_was_given(&other.0).unwrap().writes, 0, "a refused submit for {row} reached the other job");
        }
        assert!(run_checked_submit(&a_submit_of(&job.0, "alpha"), "call-1", &expected).is_ok(), "the control failed: the unchanged reviewed submit was not sent");
        assert!(refused(run_checked_submit(&a_submit_of(&job.0, "alpha"), "call-1", &expected)), "a reviewed submit was sent a second time");
        assert!(refused(run_checked_submit(&json!({"action": "kill", "session_id": job.0}).as_object().unwrap().clone(), "call-1", &expected)), "a reviewed submit token ran another action");
        its_input_ends_cleanly(&job);
        its_input_ends_cleanly(&other);
        assert!(std::fs::read(fixture.room.join("accepted")).unwrap() == b"alpha\n", "the job did not receive exactly the reviewed input once");
        assert!(std::fs::read(fixture.room.join("other")).unwrap().is_empty(), "the other job received input");
        eprintln!("measured four changed reviewed submits, a repeat and another action refused with no bytes, against one unchanged send");
    }

    #[test]
    fn a_reviewed_submit_keeps_the_job_owner_rule() {
        let Some(fixture) = a_reviewed_submit_room("reviewed-submit-owner") else { return };
        let session = format!("s_reviewedowner{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let job = a_job_reading_into(&fixture.room, "cat > owned");
        let expected = expected_submit(&job.0, "owned", "call-1").unwrap();
        assert!(expected.owner.as_deref() == Some(session.as_str()), "the control failed: the reviewed submit did not record the job's owner");
        let (id, token) = (job.0.clone(), expected.clone());
        let refusals = std::thread::spawn(move || {
            let unowned = (expected_submit(&id, "owned", "call-1").is_err(), refused(run_checked_submit(&a_submit_of(&id, "owned"), "call-1", &token)));
            let other = format!("s_reviewedother{}", std::process::id());
            let _other = crate::sandbox::kill::own_processes_scoped(&other);
            let foreign = (expected_submit(&id, "owned", "call-1").is_err(), refused(run_checked_submit(&a_submit_of(&id, "owned"), "call-1", &token)));
            (unowned, foreign)
        }).join().unwrap();
        assert_eq!(refusals, ((true, true), (true, true)), "an unowned or foreign caller could review or send input to an owned job");
        assert_eq!(what_the_job_was_given(&job.0).unwrap().writes, 0, "a refused caller's submit reached the owned job");
        assert!(run_checked_submit(&a_submit_of(&job.0, "owned"), "call-1", &expected).is_ok(), "the control failed: the owner's reviewed submit was not sent");
        its_input_ends_cleanly(&job);
        assert!(std::fs::read(fixture.room.join("owned")).unwrap() == b"owned\n");
        let room = fixture.room.clone();
        std::thread::spawn(move || {
            assert!(caller().is_none(), "the control failed: the unowned thread has an owner");
            let job = a_job_reading_into(&room, "cat > unowned");
            let expected = expected_submit(&job.0, "unowned", "call-1").unwrap();
            assert!(expected.owner.is_none(), "an unowned job's reviewed submit invented an owner");
            assert!(run_checked_submit(&a_submit_of(&job.0, "unowned"), "call-1", &expected).is_ok(), "an unowned caller could not send reviewed input to its unowned job");
            its_input_ends_cleanly(&job);
            assert!(std::fs::read(room.join("unowned")).unwrap() == b"unowned\n");
        }).join().unwrap();
        eprintln!("measured unowned and foreign callers refused for an owned job, against owned and unowned sends");
    }

    struct TwoJobsTradePlaces<'a>(&'a str, &'a str);

    impl<'a> TwoJobsTradePlaces<'a> {
        fn new(first: &'a str, second: &'a str) -> Self { let traded = TwoJobsTradePlaces(first, second); traded.trade(); traded }
        fn trade(&self) {
            let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
            let first = jobs.remove(self.0).unwrap();
            let second = jobs.remove(self.1).unwrap();
            jobs.insert(self.0.to_string(), second);
            jobs.insert(self.1.to_string(), first);
        }
    }

    impl Drop for TwoJobsTradePlaces<'_> {
        fn drop(&mut self) { self.trade(); }
    }

    #[test]
    fn a_reviewed_submit_is_not_sent_to_another_process_under_the_same_job_id() {
        let Some(fixture) = a_reviewed_submit_room("reviewed-submit-process") else { return };
        let session = format!("s_reviewedprocess{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let elsewhere = fixture.room.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let job = a_job_reading_into(&fixture.room, "cat > accepted");
        let twin = a_job_reading_into(&elsewhere, "cat > accepted");
        let expected = expected_submit(&job.0, "alpha", "call-1").unwrap();
        assert!(expected.process != expected_submit(&twin.0, "alpha", "call-1").unwrap().process, "the control failed: the two jobs share a process identity");
        let traded = TwoJobsTradePlaces::new(&job.0, &twin.0);
        let sent = run_checked_submit(&a_submit_of(&job.0, "alpha"), "call-1", &expected);
        drop(traded);
        assert!(refused(sent), "a reviewed submit was sent to a different process filed under the reviewed job id");
        assert!(run_checked_submit(&a_submit_of(&job.0, "alpha"), "call-1", &expected).is_ok(), "the control failed: the reviewed process did not take its submit back in place");
        its_input_ends_cleanly(&job);
        its_input_ends_cleanly(&twin);
        assert!(std::fs::read(fixture.room.join("accepted")).unwrap() == b"alpha\n");
        assert!(std::fs::read(elsewhere.join("accepted")).unwrap().is_empty(), "the other process received the reviewed input");
        eprintln!("measured a reviewed submit refused for another process under the same job id, against the reviewed process");
    }

    #[test]
    fn two_sends_of_one_reviewed_submit_reach_the_job_once() {
        let Some(fixture) = a_reviewed_submit_room("reviewed-submit-twice") else { return };
        let session = format!("s_reviewedtwice{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let job = a_job_reading_into(&fixture.room, "cat > accepted");
        let expected = expected_submit(&job.0, "alpha", "call-1").unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let senders: Vec<_> = (0..2).map(|_| {
            let (session, id, expected, start) = (session.clone(), job.0.clone(), expected.clone(), start.clone());
            std::thread::spawn(move || {
                let _owner = crate::sandbox::kill::own_processes_scoped(&session);
                start.wait();
                match run_checked_submit(&a_submit_of(&id, "alpha"), "call-1", &expected) { Ok(_) => (1, 0, 0), Err(CheckedSubmitFailure::Refused(_)) => (0, 1, 0), Err(CheckedSubmitFailure::Failed(_)) => (0, 0, 1) }
            })
        }).collect();
        let counted = senders.into_iter().map(|sender| sender.join().unwrap()).fold((0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2));
        its_input_ends_cleanly(&job);
        assert_eq!(counted, (1, 1, 0), "two sends of one reviewed submit were not one sent and one refused (sent, refused, failed)");
        assert!(std::fs::read(fixture.room.join("accepted")).unwrap() == b"alpha\n", "the job did not receive the reviewed input exactly once");
        let after = what_the_job_was_given(&job.0).unwrap();
        assert!(after.writes == 1 && after.accepted == "alpha\n" && after.complete, "the job's record does not show one accepted write");
        eprintln!("measured two concurrent sends of one reviewed submit: one sent, one refused");
    }

    #[test]
    fn a_failed_reviewed_write_ends_that_review_and_leaves_the_record_incomplete() {
        let Some(fixture) = a_reviewed_submit_room("reviewed-submit-failed") else { return };
        let session = format!("s_reviewedfailed{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let job = a_job_reading_into(&fixture.room, "exec 0<&-; printf ready > ready; exec sleep 30");
        a_file_appears(&fixture.room.join("ready"));
        let expected = expected_submit(&job.0, "alpha", "call-1").unwrap();
        assert!(refused(run_checked_submit(&a_submit_of(&job.0, "beta"), "call-1", &expected)), "the control failed: changed input was not refused");
        assert!(what_the_job_was_given(&job.0).unwrap() == expected.given, "a refused submit changed what the job was given");
        assert!(matches!(run_checked_submit(&a_submit_of(&job.0, "alpha"), "call-1", &expected), Err(CheckedSubmitFailure::Failed(_))), "the control failed: a write to closed input did not fail");
        let after = what_the_job_was_given(&job.0).unwrap();
        assert!(after.writes == expected.given.writes + 1 && after.accepted == expected.given.accepted && !after.complete, "a failed write did not count as a write the job may have taken in part");
        assert!(refused(run_checked_submit(&a_submit_of(&job.0, "alpha"), "call-1", &expected)), "the review of a failed write could be sent again");
        assert!(what_the_job_was_given(&job.0).unwrap() == after, "a refused retry changed what the job was given");
        let fresh = expected_submit(&job.0, "omega", "call-2").unwrap();
        assert!(!fresh.given().complete, "a fresh review forgot that an earlier write may have been taken in part");
        eprintln!("measured a failed reviewed write: counted, incomplete, and refused when sent again");
    }

    #[test]
    fn a_reviewed_submit_holds_the_job_table_until_its_write_is_done() {
        let Some(fixture) = a_reviewed_submit_room("reviewed-submit-held") else { return };
        let session = format!("s_reviewedheld{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let job = a_job_reading_into(&fixture.room, "printf ready > ready; i=0; while [ ! -e release ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done; cat > accepted");
        a_file_appears(&fixture.room.join("ready"));
        let data = "a".repeat(1024 * 1024);
        let expected = expected_submit(&job.0, &data, "call-1").unwrap();
        let (id, session_for_sender) = (job.0.clone(), session.clone());
        let (sent_tx, sent_rx) = std::sync::mpsc::channel();
        let sender = std::thread::spawn(move || {
            let _owner = crate::sandbox::kill::own_processes_scoped(&session_for_sender);
            sent_tx.send(run_checked_submit(&a_submit_of(&id, &data), "call-1", &expected).is_ok()).unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut held = 0;
        while held < 20 && std::time::Instant::now() < deadline {
            if matches!(table().try_lock(), Err(std::sync::TryLockError::WouldBlock)) { held += 1; } else { held = 0; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let unfinished = matches!(sent_rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
        std::fs::write(fixture.room.join("release"), b"release").unwrap();
        let sent = sent_rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        sender.join().unwrap();
        its_input_ends_cleanly(&job);
        assert!(unfinished, "the control failed: the write finished before the reader was released");
        assert!(held >= 20, "the job table was let go while the reviewed write was still blocked, so another submit could pass the same review");
        assert!(sent, "the control failed: the blocked reviewed submit was not sent once the reader started");
        assert_eq!(std::fs::read(fixture.room.join("accepted")).unwrap().len(), 1024 * 1024 + 1, "the job did not receive the whole reviewed input");
        eprintln!("measured the job table held for 20 samples while a reviewed write was blocked");
    }

    #[test]
    fn a_finished_job_is_let_go_after_the_job_table_is_released() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a finished job let go outside the job table", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let session = format!("s_letgo{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let id = spawn("exit 0", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && go(json!({"action": "poll", "session_id": id})).ok().and_then(|out| out.get("exit_code").cloned()).is_none_or(|code| code.is_null()) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let free = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let seen = free.clone();
        table().lock().unwrap().get_mut(&id).expect("the control failed: the job is not in the table").told_when_dropped = Some(ToldWhenDropped(Some(Box::new(move || {
            seen.store(if THIS_THREAD_HOLDS_THE_JOB_TABLE.with(std::cell::Cell::get) { 1 } else { 2 }, std::sync::atomic::Ordering::SeqCst);
        }))));
        let job_id = id.clone();
        let_go_of_jobs_taken_out(|jobs, _| jobs.remove(&job_id).into_iter().collect());
        let said = free.load(std::sync::atomic::Ordering::SeqCst);
        let still_listed = table().lock().unwrap().contains_key(&id);
        assert!(said != 0 && !still_listed, "the control failed: the finished job was not forgotten ({said}, still listed {still_listed})");
        assert_eq!(said, 2, "a finished job was let go while the job table was held, so its door's cache removal stalls every other poll and launch");
    }

    #[test]
    fn a_job_left_running_is_named_and_a_finished_one_is_not() {
        let session = format!("s_bgleft{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let start = |command: &str| {
            spawn(
                command,
                std::path::Path::new("."),
                crate::sandbox::run::Posture::default(),
                &crate::security::egress::Allowlist::default(),
            )
            .unwrap()
        };
        let finished = start("true");
        let _ = go(json!({"action": "wait", "session_id": finished, "timeout": 30}));
        let none_running = left_running();
        let sleeping = start("sleep 41");
        let named = left_running();
        let _ = go(json!({"action": "kill", "session_id": sleeping}));
        let after_the_kill = left_running();
        assert_eq!(none_running, None, "a finished job was named as running");
        let named = named.unwrap_or_default();
        assert!(named.contains(&sleeping) && named.contains("sleep 41"), "{named}");
        assert!(!named.contains(&finished), "{named}");
        assert_eq!(after_the_kill, None, "a killed job was named as running");
    }

    #[test]
    fn a_background_job_outlives_a_normal_end_and_remains_killable() {
        let owner = format!("background-end-{}-{:?}", std::process::id(), std::thread::current().id());
        let mut session = crate::sandbox::kill::session_processes_scoped(&owner);
        let id = spawn("printf 'job-ready\\n'; exec sleep 30", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let pid = table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).unwrap().pid;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut output = String::new();
        loop {
            output.push_str(go(json!({"action":"poll", "session_id":id})).unwrap()["output"].as_str().unwrap_or_default());
            if output.contains("job-ready\n") { break; }
            assert!(std::time::Instant::now() < until, "the real background job did not start: {output:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        session.release_owned_processes();
        let running = || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "));
        let survived_end = running();
        let killed = crate::sandbox::kill::kill_tree(&owner);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while running() && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(10)); }
        let survived_kill = running();
        let _ = go(json!({"action":"kill", "session_id":id}));
        assert!(survived_end, "a normal session end killed its background job");
        assert!(killed > 0 && !survived_kill, "a background job retained after end was no longer killed with its session");
        eprintln!("background end: real job survived normal end and stopped on kill");
    }

    #[test]
    fn a_background_job_ends_when_the_session_that_started_it_is_killed() {
        let session = format!("s_bgjob{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let id = spawn(
            "printf 'work-started\\n'; exec sleep 30",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let pid = table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).expect("the job").pid;
        let ready_by = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut seen = String::new();
        loop {
            let polled = go(json!({"action": "poll", "session_id": id})).unwrap();
            seen.push_str(polled["output"].as_str().unwrap_or_default());
            if seen.contains("work-started\n") { break; }
            assert!(std::time::Instant::now() < ready_by, "the background command did not start: {seen:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let killed = crate::sandbox::kill::kill_tree(&session);
        let running = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "))
        };
        let gone_by = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while running() && std::time::Instant::now() < gone_by {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let still = running();
        let _ = go(json!({"action": "kill", "session_id": id}));
        eprintln!("background_job_stop: command_started=true owned_processes={killed} survived={still}");
        assert!(killed > 0, "killing the session found no process of its background job");
        assert!(!still, "a background job outlived the session that started it");
    }

    #[test]
    fn a_background_process_limit_receipt_keeps_the_observed_exit() {
        let id = spawn("exit 7", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &Default::default()).unwrap();
        go(json!({"action":"wait","session_id":id,"timeout":30})).unwrap();
        let control = go(json!({"action":"poll","session_id":id})).unwrap();
        assert_eq!(control["status"], "exited");
        assert_eq!(control["exit_code"], 7);
        table().lock().unwrap().get_mut(&id).unwrap().breach = Some(crate::sandbox::cgroup::Breach { limit: crate::sandbox::cgroup::Limit::Pids, limit_value: "16".into(), current_value: "1".into() });
        let observed = go(json!({"action":"poll","session_id":id})).unwrap();
        assert_eq!(observed["status"], "exited");
        assert_eq!(observed["exit_code"], 7);
        assert_eq!(observed["resource_limit"]["action_taken"], "process_creation_refused");
        assert!(observed.get("error").is_none());
    }

    #[test]
    fn a_background_job_killed_at_a_ceiling_says_so_on_every_surface() {
        let id = spawn(
            "exit 0",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        go(json!({"action": "wait", "session_id": id, "timeout": 30})).unwrap();

        let clean = go(json!({"action": "poll", "session_id": id})).unwrap();
        assert_eq!(clean["status"], json!("exited"));
        assert!(clean.get("error").is_none(), "{clean:?}");

        let breach = crate::sandbox::cgroup::Breach {
            limit: crate::sandbox::cgroup::Limit::Memory,
            limit_value: "32MB".to_string(),
            current_value: "32MB".to_string(),
        };
        let expected = breach.tool_error();
        table()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&id)
            .expect("the job is still in the table")
            .breach = Some(breach);

        let polled = go(json!({"action": "poll", "session_id": id})).unwrap();
        assert_eq!(polled["status"], json!("killed"), "{polled:?}");
        assert_eq!(polled["error"], json!(expected), "{polled:?}");

        let listed = go(json!({"action": "list"})).unwrap();
        let row = listed["processes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["session_id"] == json!(id))
            .expect("the job is listed");
        assert_eq!(row["status"], json!("killed"), "{row}");
        assert_eq!(row["error"], json!(expected), "{row}");

        let killed = go(json!({"action": "kill", "session_id": id})).unwrap();
        assert_eq!(killed["killed"], json!(false));
        assert_eq!(killed["error"], json!(expected), "{killed:?}");

        assert!(expected.contains("resource_limit_exceeded"), "{expected}");
    }

    #[test]
    fn output_that_reaches_the_cap_says_so_once_and_nothing_is_joined_after_it() {
        let mut buffer = Buffer::default();
        buffer.push(&"a".repeat(OUTPUT_CAP - 1));
        buffer.push("\u{1F600}later");
        buffer.push("much later");
        assert!(buffer.truncated, "the cap was reached and not marked");
        assert!(buffer.text.ends_with(CAPPED), "output was joined after the cap: {:?}", &buffer.text[buffer.text.len() - 80..]);
        assert_eq!(buffer.text.matches("output capped").count(), 1);
    }

    #[test]
    fn a_job_that_exits_has_all_of_its_output_when_it_is_read() {
        for _ in 0..3 {
            let id = spawn(
                "(sleep 0.3; printf 'first line\\n') & echo second >&2",
                std::path::Path::new("."),
                crate::sandbox::run::Posture::default(),
                &crate::security::egress::Allowlist::default(),
            )
            .unwrap();
            let out = go(json!({"action": "wait", "session_id": id, "timeout": 30})).unwrap();
            let text = out["output"].as_str().unwrap();
            assert!(text.contains("first line") && text.contains("second"), "output read before it was drained: {text:?}");
        }
    }

    #[test]
    fn a_background_job_runs_and_its_output_can_be_polled() {
        let id = spawn(
            "echo hello; echo problem >&2",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let out = go(json!({"action": "wait", "session_id": id, "timeout": 30})).unwrap();
        assert_eq!(out["exit_code"], json!(0));
        let text = out["output"].as_str().unwrap();
        assert!(text.contains("hello"), "stdout missing: {text}");
        assert!(text.contains("problem"), "stderr missing: {text}");
    }

    #[test]
    fn a_background_job_is_inside_the_same_confinement_a_foreground_one_gets() {
        if crate::sandbox::cgroup::delegation().is_none() {
            crate::enforcement::stood_down(
                "a background job inside the foreground confinement",
                Some("no cgroup is delegated to this process"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            );
            return;
        }
        let daemon = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();

        let id = spawn(
            "cat /proc/self/cgroup",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let out = go(json!({"action": "wait", "session_id": id, "timeout": 30})).unwrap();
        let job = out["output"].as_str().unwrap_or_default();

        assert!(
            job.contains("resolute-"),
            "the background job is not in a resolute cgroup: {job}"
        );
        assert!(
            job.trim() != daemon.trim(),
            "the job reports the daemon's own cgroup, so nothing moved it"
        );
    }

    #[test]
    fn a_job_polled_as_it_exits_is_not_called_exited_before_its_output_is_in() {
        let id = spawn(
            "(sleep 0.4; printf 'late line\\n') & echo early",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let mut seen = String::new();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let out = go(json!({"action": "poll", "session_id": id})).unwrap();
            seen.push_str(out["output"].as_str().unwrap_or_default());
            if out["status"] != json!("running") || std::time::Instant::now() >= until {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(seen.contains("late line"), "poll said the job had exited before its output was in: {seen:?}");
    }

    #[test]
    fn a_poll_that_settles_returns_every_line_that_was_in_when_it_settled() {
        use std::io::Write;
        let held = crate::storage::scratch::root().join(format!("poll-settles-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&held).unwrap();
        let release = held.join("release");
        let named = std::ffi::CString::new(release.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: named is terminated and stays alive through the call.
        assert_eq!(unsafe { libc::mkfifo(named.as_ptr(), 0o600) }, 0);
        let id = spawn(
            "(read _ < release; printf 'late line\\n') & echo early",
            &held,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let mut seen = String::new();
        let mut released = false;
        let mut trouble = None;
        loop {
            let out = poll_around(&id, |job| {
                if job.exit_code.is_none() || released || trouble.is_some() {
                    return;
                }
                let finished = || job.pumps.iter().all(|pump| pump.is_finished());
                let reader = loop {
                    match std::os::unix::fs::OpenOptionsExt::custom_flags(std::fs::OpenOptions::new().write(true), libc::O_NONBLOCK).open(&release) {
                        Ok(reader) => break Some(reader),
                        Err(why) if why.raw_os_error() == Some(libc::ENXIO) && !finished() => std::thread::sleep(std::time::Duration::from_millis(5)),
                        Err(why) => { trouble = Some(format!("the job's last line could not be held back: {why}")); break None; }
                    }
                };
                if let Some(mut reader) = reader {
                    released = reader.write_all(b"go\n").is_ok();
                    drop(reader);
                    while !finished() {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            })
            .unwrap();
            if let Some(trouble) = &trouble {
                panic!("the control failed: {trouble}");
            }
            seen.push_str(out["output"].as_str().unwrap_or_default());
            if out["status"] != json!("running") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&held);
        assert!(released, "the control failed: no poll saw the job's shell exit, so the last line was never released");
        assert!(seen.contains("late line"), "a poll called the job exited and returned output read before the last line came in: {seen:?}");
    }

    #[test]
    fn a_kill_that_waits_out_its_grace_does_not_hold_another_jobs_poll() {
        let neighbor_session = format!("s_poll_neighbor{}", std::process::id());
        let neighbor = {
            let _owner = crate::sandbox::kill::own_processes_scoped(&neighbor_session);
            spawn("sleep 30", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap()
        };
        let stubborn_session = format!("s_kill_stubborn{}", std::process::id());
        let killing = std::thread::spawn(move || {
            let _owner = crate::sandbox::kill::own_processes_scoped(&stubborn_session);
            let stubborn = spawn("trap '' TERM; echo ready; while :; do sleep 0.1; done", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !go(json!({"action": "poll", "session_id": stubborn})).unwrap()["output"].as_str().unwrap_or_default().contains("ready") && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let started = std::time::Instant::now();
            let killed = go(json!({"action": "kill", "session_id": stubborn}));
            (killed.map(|out| out["killed"].clone()), started.elapsed())
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _owner = crate::sandbox::kill::own_processes_scoped(&neighbor_session);
        let mut slowest = std::time::Duration::ZERO;
        while !killing.is_finished() {
            let asked = std::time::Instant::now();
            let _ = go(json!({"action": "poll", "session_id": neighbor}));
            slowest = slowest.max(asked.elapsed());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let (killed, kill_took) = killing.join().unwrap();
        let _ = go(json!({"action": "kill", "session_id": neighbor}));
        eprintln!("a kill that took {kill_took:?} ({killed:?}) held a neighbor's poll for at most {slowest:?}");
        assert!(kill_took >= std::time::Duration::from_millis(1500), "the control failed: the stubborn job died inside its grace, so nothing here measures a held table ({kill_took:?})");
        assert!(slowest < std::time::Duration::from_millis(500), "a kill waiting out its grace held another session's poll for {slowest:?}; a polling job's output looks like it never arrived");
    }

    #[test]
    fn a_secret_printed_across_two_polls_reaches_the_redactor_whole() {
        let session = format!("s_pollsplit{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = crate::storage::scratch::root().join(format!("poll-split-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        let id = spawn(
            "w() { i=0; while [ ! -e $1 ] && [ $i -lt 300 ]; do sleep 0.05; i=$((i+1)); done; }; printf 'one\\n'; w go1; printf 'ghp_AAAAAAAAAAAAAAAAAA'; w go2; printf 'BBBBBBBBBBBBBBBBBB\\nasked> '; w go3; printf '%s\\n' '-----BEGIN OPENSSH PRIV''ATE KEY-----'; w go4; printf '%s\\n' b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ '-----END OPENSSH PRIV''ATE KEY-----' last; sleep 5",
            &room,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let buffered = |word: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).is_some_and(|job| job.output.lock().unwrap_or_else(|e| e.into_inner()).text.contains(word)) {
                assert!(std::time::Instant::now() < deadline, "the job never printed `{word}`");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let poll_after = |word: &str, go_ahead: &str| {
            buffered(word);
            let polled = go(json!({"action": "poll", "session_id": id})).unwrap()["output"].as_str().unwrap_or_default().to_string();
            std::fs::write(room.join(go_ahead), b"").unwrap();
            polled
        };
        let polls = [poll_after("one", "go1"), poll_after("ghp_", "go2"), poll_after("asked> ", "go3"), poll_after("BEGIN", "go4"), poll_after("last", "done")];
        let _ = go(json!({"action": "kill", "session_id": id}));
        let _ = std::fs::remove_dir_all(&room);
        let redactor = crate::sandbox::redaction::Redactor::new();
        let shown: Vec<String> = polls.iter().map(|polled| redactor.redact(polled).0).collect();
        assert_eq!(polls[0], "one\n", "the control failed: an ordinary finished line was not released by the poll it was in");
        assert!(polls[2].ends_with("asked> "), "the control failed: a prompt the job waits at was held back from the poll: {polls:?}");
        assert_eq!(polls.concat(), format!("one\nghp_{}{}\nasked> -----BEGIN OPENSSH PRIV{}ATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ\n-----END OPENSSH PRIV{}ATE KEY-----\nlast\n", "A".repeat(18), "B".repeat(18), "", ""), "a poll lost or repeated output");
        assert!(!shown.iter().any(|polled| polled.contains("AAAAAAAAAAAAAAAAAA") || polled.contains("BBBBBBBBBBBBBBBBBB")), "a token printed across a poll reached the model in two halves no pattern matches: {shown:?}");
        assert!(!shown.iter().any(|polled| polled.contains("b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ")), "a private key whose opening line fell in an earlier poll had its body shown: {shown:?}");
    }

    #[test]
    fn plain_prompts_are_released_without_releasing_secret_prefixes() {
        let _held = crate::sandbox::redaction::kept_back_for_a_test();
        for text in ["Proceed? [y/N]", "value:", "Enter token:"] {
            assert_eq!(what_a_poll_releases(text, ""), text.len(), "a complete plain prompt was held: {text:?}");
        }
        let private_key_open = format!("{}{}", "-----BEGIN OPENSSH PRIV", "ATE KEY-----");
        assert!(crate::sandbox::redaction::private_key_opens(&private_key_open), "the key-opening control did not match");
        for text in ["ordinary unfinished text", "123456:", "token=abcdefghijk", private_key_open.as_str(), "value:/unfinished"] {
            assert_eq!(what_a_poll_releases(text, ""), 0, "an arbitrary unfinished value was released: {text:?}");
        }
        assert_eq!(what_a_poll_releases("retained:", "token:"), 0, "a displayed label allowed its value to become a second prompt");
        let next = "finished\nvalue:";
        assert_eq!(what_a_poll_releases(next, "token:"), next.len(), "a new line did not restore prompt recognition");
        crate::sandbox::redaction::daemon_keeps_back(crate::sandbox::redaction::Redactor::new().with_known("secrets.prompt", "value:retained0credential"));
        for text in ["value:", "Enter value:"] {
            assert_eq!(what_a_poll_releases(text, ""), 0, "a configured-secret prefix was released: {text:?}");
        }
        assert_eq!(what_a_poll_releases("Proceed? [y/N]", ""), "Proceed? [y/N]".len());
    }

    #[test]
    fn paused_prompts_are_visible_and_secret_labels_keep_the_next_value_hidden() {
        let Some(room) = a_reviewed_submit_room("prompt-without-whitespace") else { return; };
        let _held = crate::sandbox::redaction::kept_back_for_a_test();
        let session = format!("s_prompt{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        for (label, configured) in [("value:", false), ("token:", false), ("value:", true)] {
            if configured {
                crate::sandbox::redaction::daemon_keeps_back(crate::sandbox::redaction::Redactor::new().with_known("secrets.prompt", "retained0credential"));
            }
            let command = format!(r#"printf '%s' '{label}'; IFS= read -r answer; printf '%s\n' "$answer""#);
            let id = spawn(&command, &room.room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            let _job = AJobThisTestStarted(id.clone());
            let printed = |ending: &str| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
                while !table().lock().unwrap_or_else(|error| error.into_inner()).get(&id).is_some_and(|job| job.output.lock().unwrap_or_else(|error| error.into_inner()).text.ends_with(ending)) {
                    assert!(std::time::Instant::now() < deadline, "the job never printed {ending:?}");
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            };
            printed(label);
            let prompt = poll(&id).unwrap()["output"].as_str().unwrap().to_owned();
            assert_eq!(prompt, label, "a paused prompt was invisible before input");
            assert_eq!(poll(&id).unwrap()["output"], "", "a quiet poll repeated the prompt");
            let answer = "retained0credential";
            assert_eq!(go(json!({"action": "submit", "session_id": id, "data": answer})).unwrap()["accepted"], true);
            printed("\n");
            let value = poll(&id).unwrap()["output"].as_str().unwrap().to_owned();
            if label == "token:" || configured {
                assert!(value.contains("[REDACTED:") && !value.contains(answer), "a secret value escaped its previously shown prompt: {value:?}");
            } else {
                assert_eq!(value, format!("{answer}\n"), "an ordinary answer was lost or repeated");
            }
            assert!(!value.contains(label), "the answer repeated its displayed prompt");
            assert_eq!(poll(&id).unwrap()["output"], "", "a later poll repeated the answer");
        }
        eprintln!("measured paused colon prompts, quiet polls, ordinary input, configured secrets and cross-poll secret-label redaction");
    }

    #[test]
    fn a_prompt_shaped_secret_continuation_waits_for_the_complete_value() {
        let Some(room) = a_reviewed_submit_room("prompt-secret-continuation") else { return; };
        let _held = crate::sandbox::redaction::kept_back_for_a_test();
        let session = format!("s_prompt_continuation{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let prefix = "retained:";
        let suffix = "continuation0credential";
        let whole = format!("{prefix}{suffix}");
        let control = crate::sandbox::redaction::Redactor::new().redact(&format!("token:{whole}\n")).0;
        assert!(control.contains("[REDACTED:") && !control.contains(&whole), "the complete generic-secret control was not redacted");
        let command = r#"printf 'token:'; IFS= read -r first; printf '%s' "$first"; IFS= read -r rest; printf '%s\n' "$rest""#;
        let id = spawn(command, &room.room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let printed = |ending: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !table().lock().unwrap_or_else(|error| error.into_inner()).get(&id).is_some_and(|job| job.output.lock().unwrap_or_else(|error| error.into_inner()).text.ends_with(ending)) {
                assert!(std::time::Instant::now() < deadline, "the job never printed {ending:?}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        printed("token:");
        assert_eq!(poll(&id).unwrap()["output"], "token:", "the initial prompt did not become visible");
        assert_eq!(go(json!({"action": "submit", "session_id": id, "data": prefix})).unwrap()["accepted"], true);
        printed(prefix);
        assert_eq!(poll(&id).unwrap()["output"], "", "a value fragment was mistaken for a second prompt");
        assert_eq!(poll(&id).unwrap()["output"], "", "a quiet poll released the held value fragment");
        assert_eq!(go(json!({"action": "submit", "session_id": id, "data": suffix})).unwrap()["accepted"], true);
        printed("\n");
        let value = poll(&id).unwrap()["output"].as_str().unwrap().to_owned();
        assert!(value.contains("[REDACTED:") && !value.contains(prefix) && !value.contains(suffix), "a split generic secret escaped its displayed label: {value:?}");
        assert_eq!(poll(&id).unwrap()["output"], "", "the completed value was repeated");
        eprintln!("measured prompt-shaped secret continuation held until complete generic redaction, with quiet-poll and ordinary full-value controls");
    }

    #[test]
    fn a_poll_holds_back_only_what_redaction_could_still_need() {
        let Some(room_guard) = a_reviewed_submit_room("poll-redaction-boundaries") else { return; };
        let _kept = crate::sandbox::redaction::kept_back_for_a_test();
        let session = format!("s_pollheld{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = room_guard.room.clone();
        let id = spawn(
            "w() { i=0; while [ ! -e $1 ] && [ $i -lt 300 ]; do sleep 0.05; i=$((i+1)); done; }; printf 'Proceed? [y/N]'; w go1; printf '\\n10%%\\r20%%'; w go2; printf '\\ntoken: '; w go3; printf 'ABCDEFGHIJKLMNOPQRSTUVWX\\n'; w go4; printf '%s\\n' '-----BEGIN OPENSSH PRIV''ATE KEY-----' 'b3BlbnNzaC1rZXktdjEAAAAA' 'the program went on'; w go5; printf 'value'; w go6; printf 'last\\n'; sleep 5",
            &room,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let buffered = |word: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).is_some_and(|job| job.output.lock().unwrap_or_else(|e| e.into_inner()).text.contains(word)) {
                assert!(std::time::Instant::now() < deadline, "the job never printed `{word}`");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let poll = || go(json!({"action": "poll", "session_id": id})).unwrap()["output"].as_str().unwrap_or_default().to_string();
        let go_ahead = |name: &str| std::fs::write(room.join(name), b"").unwrap();
        buffered("[y/N]");
        let prompt = poll();
        go_ahead("go1");
        buffered("20%");
        let progress = poll();
        go_ahead("go2");
        buffered("token: ");
        let waiting = poll();
        go_ahead("go3");
        buffered("UVWX\n");
        let valued = poll();
        go_ahead("go4");
        buffered("went on");
        let unclosed = poll();
        go_ahead("go5");
        buffered("value");
        let first_quiet = poll();
        let second_quiet = poll();
        go_ahead("go6");
        buffered("last\n");
        let finished = poll();
        let _ = go(json!({"action": "kill", "session_id": id}));
        let _ = std::fs::remove_dir_all(&room);
        let redactor = crate::sandbox::redaction::Redactor::new();
        assert_eq!(prompt, "Proceed? [y/N]", "a complete yes-or-no prompt was held while its job waited for an answer");
        assert!(progress.ends_with("10%\r") && !progress.contains("20%"), "a progress line rewritten with \\r was held: {progress:?}");
        assert!(waiting.ends_with("\ntoken: "), "a key word waiting for its value was not shown while the job waited: {waiting:?}");
        assert!(valued.contains("[REDACTED:") && !valued.contains("ABCDEFGHIJKLMNOP"), "a value printed in the poll after its key word was shown was not redacted with it: {valued:?}");
        assert!(unclosed.contains("went on") && !redactor.redact(&unclosed).0.contains("b3BlbnNzaC1rZXktdjEAAAAA"), "a key block that ended without END held later output, or its body was shown: {unclosed:?}");
        assert_eq!((first_quiet.as_str(), second_quiet.as_str(), finished.as_str()), ("", "", "valuelast\n"), "an unfinished tail was released because the job went quiet, or held after its line ended");
    }

    #[test]
    fn a_value_after_a_shown_key_word_meets_the_configured_redaction_and_the_key_is_not_shown_again() {
        let configured = "abcdefghijklmnopq,rst";
        let allowed = "ALLOWEDvalue0poll0kept0shown0042";
        let _kept = crate::sandbox::redaction::kept_back_for_a_test();
        crate::sandbox::redaction::daemon_keeps_back(
            crate::sandbox::redaction::Redactor::new()
                .with_known("secrets.poll_probe", configured)
                .allow_from_config(&crate::config::from_str_for_test(&format!("[redaction]\nallow = [{}]\n", json!(allowed)))),
        );
        let session = format!("s_pollseeded{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = crate::storage::scratch::root().join(format!("poll-seeded-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        let script = format!(
            "w() {{ i=0; while [ ! -e $1 ] && [ $i -lt 300 ]; do sleep 0.05; i=$((i+1)); done; }}; \
             printf 'token: '; w go1; printf '%s\\n' '{configured}'; w go2; \
             printf 'token: '; w go3; printf '%s\\n' '{allowed}'; w go4; \
             printf 'Authorization: Bearer '; w go5; printf '%s\\n' 'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJlMDA0Mg'; sleep 5"
        );
        let id = spawn(&script, &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let printed = |count: usize| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).map_or(0, |job| job.output.lock().unwrap_or_else(|e| e.into_inner()).text.matches('\n').count()) < count {
                assert!(std::time::Instant::now() < deadline, "the job never printed line {count}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let poll = || go(json!({"action": "poll", "session_id": id})).unwrap()["output"].as_str().unwrap_or_default().to_string();
        let go_ahead = |name: &str| std::fs::write(room.join(name), b"").unwrap();
        let mut said = Vec::new();
        for (step, gate) in ["go1", "go3", "go5"].into_iter().enumerate() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).is_some_and(|job| job.output.lock().unwrap_or_else(|e| e.into_inner()).text.ends_with(' ')) {
                assert!(std::time::Instant::now() < deadline, "the job never printed key word {}", step + 1);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let key = poll();
            let quiet = poll();
            go_ahead(gate);
            printed(step + 1);
            let value = poll();
            said.push((key, quiet, value));
            if gate != "go5" {
                go_ahead(&format!("go{}", step * 2 + 2));
            }
        }
        let _ = go(json!({"action": "kill", "session_id": id}));
        let _ = std::fs::remove_dir_all(&room);
        let [(key, quiet, secret), (_, _, kept), (bearer, _, token)] = <[(String, String, String); 3]>::try_from(said).unwrap();
        assert!(key.ends_with("token: ") && quiet.is_empty(), "the control failed: the key word was not shown before its value arrived: {key:?} {quiet:?}");
        assert!(!secret.contains("rst") && !secret.contains("abcdefghijklmnopq"), "a configured secret printed after a shown `token: ` had part of it shown: {secret:?}");
        assert!(secret.contains("[REDACTED:"), "the control failed: the configured secret was not redacted at all: {secret:?}");
        assert!(kept.contains(allowed), "a value on the configured allow list was redacted in a poll: {kept:?}");
        assert!(bearer.ends_with("Authorization: Bearer "), "the control failed: the bearer key word was not shown: {bearer:?}");
        assert!(!token.contains("Authorization") && !token.contains("Bearer") && !token.contains("c2lnbmF0dXJlMDA0Mg"), "the key word was shown a second time, or the token was shown: {token:?}");
    }

    #[test]
    fn only_the_part_of_the_key_word_already_shown_is_left_out() {
        assert_eq!(after_what_was_shown("token: ", "token: [REDACTED:known]"), "[REDACTED:known]");
        assert_eq!(after_what_was_shown("Authorization: Bearer ", "Authorization: [REDACTED:bearer]"), "[REDACTED:bearer]");
        assert_eq!(after_what_was_shown("token: ", "[REDACTED:generic_secret],rst"), "[REDACTED:generic_secret],rst");
        assert_eq!(after_what_was_shown("clé: ", "clé: value"), "value");
        assert_eq!(after_what_was_shown("clé: ", "cl[REDACTED:x]"), "[REDACTED:x]");
    }

    #[test]
    fn a_prompt_for_a_secret_is_shown_while_the_job_waits_and_the_value_after_it_is_redacted() {
        let session = format!("s_pollprompt{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = crate::storage::scratch::root().join(format!("poll-prompt-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        let id = spawn("printf 'Password: '; read x; printf '%s\\n' \"$x\"; printf 'Press any key '; read y; echo done", &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let poll = || go(json!({"action": "poll", "session_id": id})).unwrap()["output"].as_str().unwrap_or_default().to_string();
        let shown_within = |wanted: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut seen = String::new();
            while !seen.contains(wanted) && std::time::Instant::now() < deadline {
                seen.push_str(&poll());
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            seen
        };
        let prompt = shown_within("Password: ");
        let quiet = poll();
        let sent = go(json!({"action": "submit", "session_id": id, "data": "ABCDEFGHIJKLMNOPQRSTUVWX\n"})).is_ok();
        let after = shown_within("Press any key ");
        let _ = go(json!({"action": "kill", "session_id": id}));
        let _ = std::fs::remove_dir_all(&room);
        assert!(sent, "the control failed: the value was not sent");
        assert_eq!((prompt.as_str(), quiet.as_str()), ("Password: ", ""), "a prompt for a secret was not shown while the job waited for it, or was shown twice");
        assert!(after.contains("Press any key ") && !after.contains("ABCDEFGHIJKLMNOP"), "the value printed after a shown key word was not redacted, or the next prompt was not shown: {after:?}");
    }

    #[test]
    fn a_poll_never_splits_a_value_the_redactor_would_match_however_long_the_job_pauses() {
        let session = format!("s_pollsplit{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = crate::storage::scratch::root().join(format!("poll-split-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        let id = spawn(
            "w() { i=0; while [ ! -e $1 ] && [ $i -lt 300 ]; do sleep 0.05; i=$((i+1)); done; }; printf '{\"access_token\":\"ABCDEFGHIJKL'; w go1; printf 'MNOPQRSTUVWXYZ012345\"}\\n'; w go2; printf 'remote https://deploy:'; w go3; printf 'hunter2hunter2@example.com/repo\\n'; sleep 5",
            &room,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let buffered = |word: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            while !table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).is_some_and(|job| job.output.lock().unwrap_or_else(|e| e.into_inner()).text.contains(word)) {
                assert!(std::time::Instant::now() < deadline, "the job never printed `{word}`");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let poll = || go(json!({"action": "poll", "session_id": id})).unwrap()["output"].as_str().unwrap_or_default().to_string();
        let go_ahead = |name: &str| std::fs::write(room.join(name), b"").unwrap();
        buffered("IJKL");
        let token_paused = [poll(), poll(), poll()];
        go_ahead("go1");
        buffered("2345\"}\n");
        let token_line = poll();
        go_ahead("go2");
        buffered("deploy:");
        let address_paused = [poll(), poll()];
        go_ahead("go3");
        buffered("/repo\n");
        let address_line = poll();
        let _ = go(json!({"action": "kill", "session_id": id}));
        let _ = std::fs::remove_dir_all(&room);
        let redactor = crate::sandbox::redaction::Redactor::new();
        assert!(!redactor.redact(&token_line).0.contains("ABCDEFGHIJKL"), "the control failed: the whole token line is not redacted: {token_line:?}");
        assert_eq!(token_paused, ["", "", ""].map(String::from), "part of a token was released while the job paused, before the rest of it reached the redactor");
        assert!(token_line.contains("ABCDEFGHIJKLMNOPQRSTUVWXYZ012345"), "the token did not reach the redactor whole: {token_line:?}");
        assert_eq!(address_paused, ["", ""].map(String::from), "an address ending in `:` was released before the password after it");
        assert!(address_line.lines().any(|line| line.contains("https://deploy:") && line.contains("hunter2hunter2@example.com")), "the address did not reach the redactor whole: {address_line:?}");
    }

    #[test]
    fn poll_returns_only_what_is_new() {
        let session = format!("s_pollnew{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let room = crate::storage::scratch::root().join(format!("poll-new-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&room);
        std::fs::create_dir_all(&room).unwrap();
        let go_ahead = room.join("go");
        let id = spawn(
            "echo first; i=0; while [ ! -e go ] && [ $i -lt 300 ]; do sleep 0.05; i=$((i+1)); done; echo second; sleep 5",
            &room,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let poll_until = |word: &str| -> Vec<serde_json::Map<String, Value>> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut polls = Vec::new();
            loop {
                let poll = go(json!({"action": "poll", "session_id": id})).unwrap();
                let seen = poll["output"].as_str().unwrap_or_default().contains(word);
                polls.push(poll);
                if seen {
                    return polls;
                }
                assert!(std::time::Instant::now() < deadline, "`{word}` never arrived: {polls:?}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        let first = poll_until("first").pop().unwrap();
        assert!(!first["output"].as_str().unwrap_or_default().contains("second"), "the control failed: `second` came before the test let it");
        std::fs::write(&go_ahead, b"").unwrap();
        assert_eq!(first["status"], json!("running"));
        assert_eq!(
            first["exit_code"],
            Value::Null,
            "a running job has no exit code"
        );

        for later in poll_until("second") {
            let text = later["output"].as_str().unwrap();
            assert!(
                !text.contains("first"),
                "poll repeated output it had already sent: {text}"
            );
        }

        go(json!({"action": "kill", "session_id": id})).unwrap();
        let _ = std::fs::remove_dir_all(&room);
    }

    #[test]
    fn kill_reaches_a_grandchild_not_just_the_shell() {
        let id = spawn(
            "sleep 300 & sleep 300; true",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let out = go(json!({"action": "kill", "session_id": id})).unwrap();
        assert_eq!(out["killed"], json!(true));
        assert_eq!(out["status"], json!("killed"));

        let polled = go(json!({"action": "poll", "session_id": id})).unwrap();
        assert_eq!(polled["status"], json!("killed"));
    }

    #[test]
    fn kill_reaches_a_process_adopted_after_its_shell_exits() {
        crate::sandbox::kill::become_subreaper().unwrap();
        kill_reaches_a_process_that_ignores_the_first_signal_after_the_shell_has_gone();
        let session = format!("s_adopted_job_{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        kill_reaches_a_process_that_ignores_the_first_signal_after_the_shell_has_gone();
    }

    #[test]
    fn kill_reaches_a_process_that_ignores_the_first_signal_after_the_shell_has_gone() {
        if crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down(
                "a background job's process group outliving its shell",
                Some("this host gives a job its own PID namespace, which ends with its shell"),
                "this test on a host without user namespaces",
            );
            return;
        }
        let id = spawn(
            "sh -c 'trap \"\" TERM; echo held:$$; exec sleep 300' & sleep 300",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let held = loop {
            let polled = go(json!({"action": "poll", "session_id": id})).unwrap();
            let said = polled["output"].as_str().unwrap_or_default().to_string();
            if let Some(pid) = said.split("held:").nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|pid| pid.parse::<i32>().ok()) {
                break pid;
            }
            assert!(std::time::Instant::now() < deadline, "the held process never said its pid: {said}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let out = go(json!({"action": "kill", "session_id": id})).unwrap();
        let gone_by = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while unsafe { libc::kill(held, 0) } == 0 && std::time::Instant::now() < gone_by {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let alive = unsafe { libc::kill(held, 0) } == 0;
        if alive {
            unsafe { libc::kill(held, libc::SIGKILL) };
        }
        assert_eq!(out["killed"], json!(true));
        assert!(!alive, "a process in the job that ignored SIGTERM outlived the kill once its shell had exited");
    }

    #[test]
    fn a_shell_is_known_through_its_path_and_the_wrappers_a_command_follows() {
        for shell in ["bash", "/bin/sh", "env TERM=dumb bash -i", "sudo zsh", "nohup dash", "exec /usr/bin/fish", "setsid bash", "cd sub && bash", "cd sub; exec bash -i", "mkdir -p out && cd out && sh", "bash -s first second", "bash --norc -i", "bash -", "tcsh", "csh", "busybox hush", "bash -ilx"] {
            assert!(a_shell_reads_what_it_is_sent(shell), "`{shell}` reads shell commands and was not known as a shell");
        }
        for other in ["python3 -i", "cat", "sleep 300", "psql -h db", "bashful-tool", "", "cd sub && python3 -i", "cd sub && cat", "perl; sh", "python3 -i; bash", "cat && bash", "cd sub && perl; exec bash -i", "sh -c perl", "bash -c 'python3 -i'", "env bash -c perl", "bash -lc perl", "cd x; bash -c perl", "bash script.sh", "fish --command=perl", "bash --rcfile planted", "bash -i|python3", "bash -i;perl", "bash -s | python3", "bash -s; python3 -i", "fish -Cpython3", "bash -O extglob", "bash -i>log", "bash -i $(cat)"] {
            assert!(!a_shell_reads_what_it_is_sent(other), "`{other}` was taken for a shell");
        }
    }

    #[test]
    fn an_approved_run_beside_a_bound_sandboxed_job_is_refused_naming_that_job() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("an approved run beside a bound sandboxed job", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let room = crate::storage::scratch::root().join(format!("approved-beside-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&room);
        let project = room.join("project");
        std::fs::create_dir_all(project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        let project = project.canonicalize().unwrap();
        let registry = std::sync::Arc::new(super::super::paths::git_registry::Registry::at(&room.join("state")).unwrap());
        let session = format!("s_approvedbeside{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let command = "sleep 30 # watches the project";
        let id = spawn(command, &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let job = AJobThisTestStarted(id.clone());
        let bound = registry.lease(&project, false, true).unwrap().unwrap();
        table().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id).unwrap().git_lease = Some(bound);
        let refused = registry.lease(&project, true, false).err().expect("an approved run started beside a live bound sandboxed job");
        assert!(refused.contains(&format!("{id} (`{command}`)")), "the refusal does not name the running job by id and command: {refused}");
        assert!(!refused.contains("still running"), "the refusal counted the named job again as an unnamed call: {refused}");
        drop(job);
        let after = registry.lease(&project, true, false).unwrap_or_else(|refused| panic!("an approved run was still refused after the job was let go: {refused}"));
        drop(after);
        let _ = std::fs::remove_dir_all(&room);
    }

    #[test]
    fn a_bound_job_is_stopped_when_an_approved_job_replaces_git_config() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a bound job beside an approved config rewrite", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let room = crate::storage::scratch::root().join(format!("bound-job-lifted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&room);
        let project = room.join("project");
        std::fs::create_dir_all(project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(project.join(".git/config"), "[core]\n").unwrap();
        let project = project.canonicalize().unwrap();
        let registry = std::sync::Arc::new(super::super::paths::git_registry::Registry::at(&room.join("state")).unwrap());
        let session = format!("s_boundlifted{}", std::process::id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let approved = registry.lease(&project, true, false).unwrap().unwrap();
        let id = spawn("sleep 60", &room, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let job = AJobThisTestStarted(id.clone());
        let bound = registry.lease(&project, false, true).unwrap().unwrap();
        table().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id).unwrap().git_lease = Some(bound);
        inspect_leased_jobs_when_they_end();
        let mut said = String::new();
        let ended_within = |limit: std::time::Duration, said: &mut String| {
            let deadline = std::time::Instant::now() + limit;
            while std::time::Instant::now() < deadline {
                let polled = go(json!({"action": "poll", "session_id": id})).unwrap();
                said.push_str(polled.get("output").and_then(Value::as_str).unwrap_or_default());
                if polled.get("exit_code").is_some_and(|code| !code.is_null()) { return true; }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            false
        };
        let mut config = std::fs::OpenOptions::new().append(true).open(project.join(".git/config")).unwrap();
        std::io::Write::write_all(&mut config, b"[user]\n\temail = fixture@example.invalid\n").unwrap();
        drop(config);
        assert!(!ended_within(std::time::Duration::from_secs(5), &mut said) && !said.contains("stopped:"), "the control failed: an approved write in place, which keeps the bound entry, stopped the bound job: {said}");
        let staged = project.join(".git").join(crate::storage::lock::lock_name_of("config"));
        std::fs::write(&staged, "[core]\n\tfsmonitor = ./planted-monitor\n").unwrap();
        std::fs::rename(&staged, project.join(".git/config")).unwrap();
        let stopped = ended_within(std::time::Duration::from_secs(6), &mut said);
        drop(approved);
        drop(job);
        let _ = std::fs::remove_dir_all(&room);
        assert!(stopped, "the bound job was still running 6 s after an approved job replaced .git/config under it: {said}");
        assert!(said.contains(&format!("stopped: an operator-approved job replaced .git/config in {}, which lifted this job's read-only view of it", project.display())), "the stopped job's output does not say why it was stopped: {said}");
        assert!(said.contains("held") && said.contains("config"), "the setting planted beside the lifted view was not judged when the job was stopped: {said}");
    }

    #[test]
    fn completed_cache_retirement_does_not_hold_the_job_table() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("completed cache retirement", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let fixture = Fixture(crate::storage::scratch::root().join(format!("cache-retirement-{}", crate::session::live::new_id())));
        let project = fixture.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("package.json"), "{}").unwrap();
        let _project = crate::install::tools::in_project(&project).unwrap();
        let _store = crate::install::tools::for_call(&fixture.0.join("tools-home"), false).unwrap();
        let id = spawn("exit 0", &project, crate::sandbox::run::Posture { sandboxed: false, ..Default::default() }, &crate::security::egress::Allowlist::nothing()).unwrap();
        let _job = AJobThisTestStarted(id.clone());
        let exited = go(json!({"action":"wait", "session_id":id, "timeout":10})).unwrap();
        assert_eq!(exited["exit_code"], 0);
        let independent = spawn("exit 0", &project, crate::sandbox::run::Posture { sandboxed: false, ..Default::default() }, &crate::security::egress::Allowlist::nothing()).unwrap();
        let _independent = AJobThisTestStarted(independent.clone());
        go(json!({"action":"wait", "session_id":independent, "timeout":10})).unwrap();
        let mut command = Command::new("bash");
        command.args(["-c", "npm install"]).current_dir(&project);
        let cache = crate::install::tools::environment(&mut command, false).unwrap().unwrap();
        let cache_path = std::path::PathBuf::from(command.get_envs().find_map(|(key, value)| (key == "npm_config_cache").then_some(value).flatten()).unwrap());
        std::fs::write(cache_path.join("retained"), b"live cache").unwrap();
        table().lock().unwrap().get_mut(&id).unwrap().door = Some(crate::sandbox::run::LongLivedDoor::with_cache_for_test(cache));
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let waiting = std::sync::Mutex::new(waiting);
        let probe: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
            let _ = entered.send(());
            let _ = waiting.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10));
        });
        let poll = std::thread::spawn(move || {
            crate::sandbox::run::CACHE_RETIREMENT_PROBE.with(|held| *held.borrow_mut() = Some(probe));
            let result = go(json!({"action":"poll", "session_id":id}));
            crate::sandbox::run::CACHE_RETIREMENT_PROBE.with(|held| held.borrow_mut().take());
            result
        });
        let cleanup_entered = observed.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        let cache_retained = std::fs::read(cache_path.join("retained")).ok();
        let table_available = table().try_lock().is_ok();
        let (completed, completion) = std::sync::mpsc::channel();
        let independent_poll = std::thread::spawn(move || {
            let result = go(json!({"action":"poll", "session_id":independent}));
            let _ = completed.send(result.is_ok());
        });
        let independent_completed = completion.recv_timeout(std::time::Duration::from_millis(500)).ok() == Some(true);
        let _ = release.send(());
        poll.join().unwrap().unwrap();
        independent_poll.join().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while cache_path.exists() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(5)); }
        assert!(cleanup_entered, "the actual cache token never reached its destruction barrier");
        assert_eq!(cache_retained.as_deref(), Some(b"live cache".as_slice()));
        assert!(!cache_path.exists(), "completed cache cleanup never removed its directory");
        assert!(table_available && independent_completed, "cache destruction blocked independent Process polling: table_available={table_available}, independent_completed={independent_completed}");
        eprintln!("measured actual completed-job cache retirement barrier, retained bytes, independent table access and eventual deletion");
    }

    #[test]
    fn submit_feeds_stdin_and_the_job_sees_it() {
        let id = spawn(
            "read line; echo \"got:$line\"",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let accepted = go(json!({"action": "submit", "session_id": id, "data": "ping"})).unwrap();
        assert_eq!(accepted["accepted"], json!(true));
        let out = go(json!({"action": "wait", "session_id": id, "timeout": 30})).unwrap();
        assert!(
            out["output"].as_str().unwrap().contains("got:ping"),
            "{out:?}"
        );
    }

    fn a_bridge_is_held_by(id: &str) -> Option<bool> {
        let mut retired = Vec::new();
        let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
        jobs.get_mut(id).map(|job| {
            refresh(job, &mut retired);
            job.door.is_some()
        })
    }

    fn start_with_the_default_bridge(command: &str) -> String {
        spawn(command, std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap()
    }

    fn the_host_bridges_background_jobs(running: &str) -> bool {
        if a_bridge_is_held_by(running) == Some(true) { return true; }
        crate::enforcement::stood_down(
            "giving a background job's egress bridge port back",
            Some("this host starts a running background job with no egress bridge, so there is no bridge port to give back"),
            "this row on a host whose background jobs get an egress bridge (Landlock ABI 4 or newer without user namespaces, or with user namespaces)",
        );
        false
    }

    #[test]
    fn a_job_gives_back_its_bridge_port_once_nothing_of_it_runs_and_its_record_stays() {
        let running = start_with_the_default_bridge("exec sleep 300");
        let _running = AJobThisTestStarted(running.clone());
        if !the_host_bridges_background_jobs(&running) { return; }
        let exited = start_with_the_default_bridge("exit 0");
        let _exited = AJobThisTestStarted(exited.clone());
        let killed = start_with_the_default_bridge("exec sleep 300");
        let _killed = AJobThisTestStarted(killed.clone());
        go(json!({"action": "wait", "session_id": exited, "timeout": 30})).unwrap();
        go(json!({"action": "kill", "session_id": killed})).unwrap();
        assert_eq!(
            (a_bridge_is_held_by(&running), a_bridge_is_held_by(&exited), a_bridge_is_held_by(&killed)),
            (Some(true), Some(false), Some(false)),
            "(running, exited, killed): a job whose processes are all gone still holds its bridge port while its record is kept, so the bridge runs out of ports"
        );
    }

    #[test]
    fn more_jobs_than_the_bridge_has_ports_start_one_after_another_while_their_records_are_kept() {
        let running = start_with_the_default_bridge("exec sleep 300");
        let _running = AJobThisTestStarted(running.clone());
        if !the_host_bridges_background_jobs(&running) { return; }
        let more_than_the_bridge_has_ports = 120;
        let mut kept = Vec::new();
        for started in 0..more_than_the_bridge_has_ports {
            let id = spawn("exit 0", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default())
                .unwrap_or_else(|why| panic!("job {started} of {more_than_the_bridge_has_ports} did not start although every earlier one had ended: {why}"));
            kept.push(AJobThisTestStarted(id.clone()));
            go(json!({"action": "wait", "session_id": id, "timeout": 30})).unwrap();
        }
        let still_listed = kept.iter().filter(|job| table().lock().unwrap_or_else(|e| e.into_inner()).contains_key(&job.0)).count();
        assert_eq!(still_listed, more_than_the_bridge_has_ports, "the control: ended jobs left the table, so this row did not keep their records");
    }

    #[test]
    fn a_job_that_finished_long_ago_leaves_the_table_and_a_running_one_stays() {
        let start = |command: &str| {
            spawn(command, std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap()
        };
        let finished = start("true");
        let running = start("sleep 300");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < until {
            let mut retired = Vec::new();
            let mut jobs = table().lock().unwrap();
            if let Some(job) = jobs.get_mut(&finished) {
                refresh(job, &mut retired);
                if job.exit_code.is_some() {
                    break;
                }
            }
            drop(jobs);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut own: HashMap<String, Job> = HashMap::new();
        {
            let mut jobs = table().lock().unwrap();
            for id in [&finished, &running] {
                if let Some(job) = jobs.remove(id) {
                    own.insert(id.clone(), job);
                }
            }
        }
        assert_eq!(own.len(), 2, "the control: the two jobs were not both in the table");
        forget_what_finished_long_ago(&mut own, std::time::Duration::ZERO, &mut Vec::new());
        let (gone, kept) = (!own.contains_key(&finished), own.contains_key(&running));
        if let Some(job) = own.get_mut(&running)
            && let Some(child) = &mut job.child
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert!(kept, "a running job was forgotten");
        assert!(gone, "a job that had finished stayed in the table, so a daemon running for months keeps every job it ever ran");
    }

    #[test]
    fn list_reports_the_command_and_the_status() {
        let id = spawn(
            "sleep 300",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let out = go(json!({"action": "list"})).unwrap();
        let row = out["processes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["session_id"] == json!(id))
            .expect("the job just started is not listed");
        assert_eq!(row["command"], json!("sleep 300"));
        assert_eq!(row["status"], json!("running"));
        go(json!({"action": "kill", "session_id": id})).unwrap();
    }

    #[test]
    fn wait_that_times_out_does_not_invent_an_exit_code() {
        let id = spawn(
            "sleep 300",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let err = go(json!({"action": "wait", "session_id": id, "timeout": 1})).unwrap_err();
        assert!(err.contains("still running"), "{err}");
        assert!(err.contains("not killed"), "{err}");
        go(json!({"action": "kill", "session_id": id})).unwrap();
    }

    #[test]
    fn a_native_background_wait_returns_progress_before_idle_expiry_and_keeps_its_job() {
        let owner = crate::session::live::new_id();
        let _owner = crate::sandbox::kill::own_processes_scoped(&owner);
        let room = a_room_for("idle-native-background-wait");
        let clock = crate::session::idle::TestClock::default();
        let session_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        crate::session::idle::with_clock(std::time::Duration::from_millis(700), clock.clone(), || {
            let watch = crate::session::idle::Watch::start(Some(session_cancel.clone())).unwrap();
            let idle = watch.cancellation();
            let _cancel = crate::sandbox::kill::cancel_processes_scoped(Some(idle.clone()));
            let ticking = clock.ticking();
            let job = a_job_reading_into(&room, "exec tail -f /dev/null");
            crate::session::idle::progress();
            let received = wait(&job.0, Some(2400));
            let premature = idle.load(std::sync::atomic::Ordering::SeqCst);
            ticking.stop();
            clock.advance(std::time::Duration::from_millis(701));
            for _ in 0..1000 {
                if idle.load(std::sync::atomic::Ordering::SeqCst) { break; }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let alive = poll(&job.0).unwrap()["exit_code"].is_null();
            assert!(watch.finish(), "the idle stop was not exercised");
            assert!(alive, "the idle turn stop killed the native background process");
            assert!(!premature, "the native wait consumed the idle budget");
            let received = received.expect("the native wait did not return a normal progress receipt");
            assert_eq!(received["status"], "running");
            assert!(received["notice"].as_str().is_some_and(|notice| notice.contains("still running")));
        });
        std::fs::remove_dir_all(room).unwrap();
    }

    #[test]
    fn a_wait_ends_when_the_turn_time_runs_out_and_leaves_the_job_running() {
        let id = spawn(
            "sleep 300",
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let started = std::time::Instant::now();
        let waited = {
            let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(started + std::time::Duration::from_secs(1)));
            go(json!({"action": "wait", "session_id": id, "timeout": 60}))
        };
        let took = started.elapsed();
        let still_running = go(json!({"action": "poll", "session_id": id}));
        go(json!({"action": "kill", "session_id": id})).unwrap();
        let err = waited.unwrap_err();
        assert!(took < std::time::Duration::from_secs(10), "a wait in a turn with 1s left took {took:?}");
        assert!(err.contains("turn's --timeout or timeout_sec"), "{err}");
        let still_running = still_running.unwrap();
        assert!(still_running["exit_code"].is_null(), "the job the wait gave up on was not left running: {still_running:?}");
    }

    #[test]
    fn an_unknown_id_says_how_to_find_the_right_one() {
        let err = go(json!({"action": "poll", "session_id": "bg_nope"})).unwrap_err();
        assert!(err.contains("no background job"), "{err}");
        assert!(err.contains("list"), "{err}");
    }

    #[test]
    fn preflight_rejects_a_call_that_would_waste_a_permission_prompt() {
        assert!(preflight(&json!({"action": "list"})).is_ok());
        let err = preflight(&json!({"action": "poll"})).unwrap_err();
        assert!(err.contains("session_id"), "{err}");
        let err = preflight(&json!({"action": "submit", "session_id": "bg_1"})).unwrap_err();
        assert!(err.contains("data"), "{err}");
    }

    #[test]
    fn a_background_job_is_seen_and_touched_only_by_the_session_that_started_it() {
        let first = crate::session::live::new_id();
        let second = crate::session::live::new_id();
        let _cleanup = crate::sandbox::kill::session_processes_scoped(&first);
        let id = {
            let _a = crate::sandbox::kill::own_processes_scoped(&first);
            spawn(
                "echo held-by-a; sleep 30",
                std::path::Path::new("."),
                crate::sandbox::run::Posture::default(),
                &crate::security::egress::Allowlist::default(),
            )
            .unwrap()
        };
        {
            let _b = crate::sandbox::kill::own_processes_scoped(&second);
            let listed = go(json!({"action": "list"})).unwrap();
            assert!(
                !listed["processes"].as_array().unwrap().iter().any(|p| p["session_id"] == json!(id)),
                "another session listed this session's background job: {listed:?}"
            );
            for action in ["poll", "wait", "kill"] {
                let err = go(json!({"action": action, "session_id": id, "timeout": 1})).unwrap_err();
                assert!(err.contains("no background job"), "{action} from another session: {err}");
            }
            let err = go(json!({"action": "submit", "session_id": id, "data": "x"})).unwrap_err();
            assert!(err.contains("no background job"), "submit from another session: {err}");
        }
        let _a = crate::sandbox::kill::own_processes_scoped(&first);
        let listed = go(json!({"action": "list"})).unwrap();
        assert!(
            listed["processes"].as_array().unwrap().iter().any(|p| p["session_id"] == json!(id)),
            "the session that started the job cannot list it: {listed:?}"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut said = String::new();
        while !said.contains("held-by-a") && std::time::Instant::now() < deadline {
            let polled = go(json!({"action": "poll", "session_id": id})).unwrap();
            assert_eq!(polled["status"], json!("running"), "{polled:?}");
            said.push_str(polled["output"].as_str().unwrap_or_default());
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(said.contains("held-by-a"), "the owner did not read its job's output: {said:?}");
        let killed = go(json!({"action": "kill", "session_id": id})).unwrap();
        assert_eq!(killed["killed"], json!(true), "{killed:?}");
    }

    #[test]
    fn inline_program_input_is_unknown_until_a_fixed_script_operand_is_seen() {
        fn record(words: &[&str], expected: bool, measured: &mut usize, program_input: &mut usize, failures: &mut Vec<String>) {
            let actual = super::a_program_runs_what_it_is_sent(words);
            *measured += 1;
            *program_input += usize::from(actual);
            if actual != expected { failures.push(format!("{words:?}: input role program_input={actual}, expected={expected}")); }
        }
        let inline = [
            ("python3", "-c", "import code; code.interact()", "app.py"),
            ("pypy3", "-c", "import code; code.interact()", "app.py"),
            ("node", "-e", "require('repl').start()", "app.js"),
            ("nodejs", "-e", "x", "app.js"),
            ("deno", "-e", "x", "app.ts"),
            ("bun", "-e", "x", "app.js"),
            ("perl", "-e", "eval while <STDIN>", "app.pl"),
            ("ruby", "-e", "eval gets", "app.rb"),
            ("lua", "-e", "load(io.read())()", "app.lua"),
            ("luajit", "-e", "x", "app.lua"),
            ("php", "-r", "eval(fgets(STDIN));", "app.php"),
            ("Rscript", "-e", "x", "app.r"),
            ("R", "-e", "x", "app.r"),
            ("osascript", "-e", "return 1", "app.applescript"),
            ("pwsh", "-c", "x", "app.ps1"),
            ("powershell", "-c", "x", "app.ps1"),
        ];
        let mut measured = 0;
        let mut program_input = 0;
        let mut failures = Vec::new();
        for (program, option, body, script) in inline {
            for suffix in [vec![], vec![script], vec!["argument.py", script]] {
                let mut words = vec![program, option, body];
                words.extend(suffix);
                record(&words, true, &mut measured, &mut program_input, &mut failures);
            }
            for tail in [vec![option, body], vec!["-i", option, body], vec!["--", option, "argument.py"]] {
                let mut words = vec![program, script];
                words.extend(tail);
                record(&words, false, &mut measured, &mut program_input, &mut failures);
            }
            record(&[program, "-", script], true, &mut measured, &mut program_input, &mut failures);
            record(&[program, "unrecognized", script], true, &mut measured, &mut program_input, &mut failures);
        }
        for words in [
            vec!["python3", "-W", "argument.py", "app.py", "-c", "pass"],
            vec!["python3", "-W", "-i", "app.py"],
            vec!["node", "-r", "-i", "app.js"],
            vec!["python3", "-X", "argument.py", "app.py", "-i"],
            vec!["node", "--require", "module.js", "app.js", "--eval", "x"],
            vec!["ruby", "-r", "module.rb", "app.rb", "-e", "x"],
            vec!["perl", "-I", "library.pl", "app.pl", "-e", "x"],
            vec!["lua", "-l", "module.lua", "app.lua", "-e", "x"],
        ] {
            record(&words, false, &mut measured, &mut program_input, &mut failures);
        }
        for words in [
            vec!["python3", "-c", "print('argument.py')", "app.py"],
            vec!["python3", "-W", "argument.py", "-c", "pass"],
            vec!["node", "--require", "module.js", "-e", "x"],
            vec!["perl", "-ne", "print", "app.pl"],
            vec!["ruby", "-ne", "puts $_", "app.rb"],
            vec!["python3", "--unknown", "argument.py"],
            vec!["julia", "-e", "x", "argument.py"],
            vec!["elixir", "-e", "x", "argument.py"],
            vec!["guile", "-c", "x", "argument.py"],
            vec!["tclsh", "-", "app.tcl"],
            vec!["wish", "-", "app.tcl"],
        ] {
            record(&words, true, &mut measured, &mut program_input, &mut failures);
        }
        assert_eq!(measured, 147);
        eprintln!("measured {measured} input roles: program_input={program_input}, data_input={}, inline bodies, fixed scripts, option operands and inert arguments", measured - program_input);
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn plain_inline_shell_input_keeps_the_shell_line_judgment() {
        let mut measured = 0;
        for command in [
            "perl -ne 'system($_)'", "perl -n -e 'system($_);'", "perl -pe 'system $_'", "/usr/bin/perl -n -E 'system $_;'",
            concat!("python3 -I", " -S -c 'import os; os.system(input())'"), concat!("pypy3 -S -I", " -c 'import os; os.system(input());'"),
            concat!("python3 -I", " -S -c 'import os, sys\nfor line in sys.stdin:\n    os.system(line)'"),
            "env perl -ne 'system($_)'",
        ] {
            assert!(!super::interpreter_input_role_with_environment(command, &[]), "plain shell input was treated as an unknown interpreter program: {command}");
            assert!(!crate::security::injection::only_programs_that_never_run_what_they_are_sent(command), "plain shell input lost shell-line judgment: {command}");
            measured += 1;
        }
        for command in [
            "uv run python3 -c 'import os; os.system(input())'",
            "perl -ne 'system(uc $_)'", "perl -ne 'system(\"echo $_\")'", "perl -ne 'eval $_; system($_)'", "perl -ne 'system($_); eval $_'",
            "perl -d -ne 'system($_)'", "perl -Mstrict -ne 'system($_)'", "perl -ne 'system($_)' app.pl", "perl -e 'system($_)'", "perl -ne 'eval while <STDIN>'",
            "python3 -c 'import os; os.system(input().upper())'", "python3 -c 'import os; os.system(input()); eval(input())'",
            "python3 -i -c 'import os; os.system(input())'", "python3 -c 'import os; os.system(input())' app.py",
            "python3 -c 'import code; code.interact()'", "node -e 'require(\"repl\").start()'", "python3 -c 'import sys; sys.stdin.read()'",
        ] {
            assert!(super::interpreter_input_role_with_environment(command, &[]), "an unknown or transformed inline input role escaped interpreter judgment: {command}");
            measured += 1;
        }
        eprintln!("measured {measured} plain shell forwarding and unknown inline input roles");
    }

    #[test]
    fn inline_shell_environment_changes_keep_input_unknown() {
        let mut failures = Vec::new();
        let commands = [
            "python3 -c 'import os; os.system(input())'", "pypy3 -c 'import os; os.system(input());'",
            concat!("python3 -I", " -c 'import os; os.system(input())'"), "python3 -S -c 'import os; os.system(input())'",
            "PERL5OPT=-d perl -ne 'system($_)'", "env PERL5OPT=-d perl -ne 'system($_)'",
            "export PERL5OPT=-d; perl -ne 'system($_)'", "PERL5LIB=modules perl -ne 'system($_)'",
            "env PERL5DB=code perl -ne 'system($_)'", "uv run --env PERL5OPT=-d perl -ne 'system($_)'",
            "uv run --env=PERL5OPT=-d perl -ne 'system($_)'", "uv run --with debugger perl -ne 'system($_)'",
            "env -i perl -ne 'system($_)'", "nice perl -ne 'system($_)'",
            concat!("env PYTHONPATH=modules python3 -I", " -S -c 'import os; os.system(input())'"),
            "PYTHONINSPECT=1 python3 -c 'import os; os.system(input())'",
            "env PYTHONPATH=modules python3 -c 'import os; os.system(input())'",
            "export PYTHONPATH=modules; python3 -c 'import os; os.system(input())'",
            "uv run --env PYTHONPATH=modules python3 -c 'import os; os.system(input())'",
        ];
        for command in commands {
            if !super::an_interpreter_takes_its_program_from_its_input(command) { failures.push(command); }
        }
        eprintln!("measured {} environment-shaped inline input roles", commands.len());
        assert!(failures.is_empty(), "environment-shaped inline input escaped unknown-program judgment: {failures:?}");
    }

    #[test]
    fn inherited_interpreter_environment_keeps_inline_input_unknown() {
        let mut measured = 0;
        for (command, names) in [
            ("perl -ne 'system($_)'", vec!["PERL5OPT", "PERL5LIB", "PERLLIB", "PERL5DB"]),
            (concat!("python3 -I", " -S -c 'import os; os.system(input())'"), vec!["PYTHONINSPECT", "PYTHONPATH", "PYTHONSTARTUP", "PYTHONHOME"]),
            (concat!("pypy3 -S -I", " -c 'import os; os.system(input())'"), vec!["PYTHONINSPECT", "PYPYLOG"]),
        ] {
            assert!(!super::interpreter_input_role_with_environment(command, &[]));
            assert!(!super::interpreter_input_role_with_environment(command, &["HTTP_PROXY".into()]));
            for name in names {
                assert!(super::interpreter_input_role_with_environment(command, &[name.into()]), "startup environment escaped unknown input judgment: {name} {command}");
                measured += 1;
            }
        }
        eprintln!("measured {measured} inherited interpreter startup environment roles with clean and unrelated controls");
    }

    #[test]
    fn output_stops_accumulating_at_the_cap() {
        let mut buffer = Buffer::default();
        buffer.push(&"x".repeat(OUTPUT_CAP + 10));
        buffer.push("more");
        assert!(buffer.text.len() <= OUTPUT_CAP + 64);
        assert!(buffer.truncated);
        assert!(buffer.text.contains("capped"));
    }

    #[test]
    fn a_console_or_a_runner_that_starts_one_is_read_as_taking_its_program_from_its_input() {
        let consoles = ["ipython", "ipython3", "irb", "ghci", "sqlite3 app.db", "psql", "jshell", "uv run python", "poetry run python3", "pipenv run python", "conda run -n work python", "uv run --with rich python", "npx ts-node", "pnpm dlx ts-node", "bundle exec irb", "python3 manage.py shell", "bin/rails console", "bundle exec rails c", "php artisan tinker", "/usr/bin/env ipython", "nix repl", "dotnet fsi", "sbt console", "lein repl"];
        let programs = ["python3 script.py", "uv run pytest", "poetry run python3 tool.py", "npx eslint .", "python3 manage.py runserver", "bundle exec rspec", "rails server", "pnpm exec vite", "conda run -n work make", "nix build", "dotnet test", "sbt compile", "lein test"];
        let missed: Vec<&str> = consoles.into_iter().filter(|command| !super::an_interpreter_takes_its_program_from_its_input(command)).collect();
        let over_asked: Vec<&str> = programs.into_iter().filter(|command| super::an_interpreter_takes_its_program_from_its_input(command)).collect();
        assert!(super::an_interpreter_takes_its_program_from_its_input("python3") && !super::an_interpreter_takes_its_program_from_its_input("bash"), "the control failed: the rule no longer reads a bare interpreter");
        assert!(missed.is_empty(), "a console that runs every line it is sent was not read as one, so lines typed into it are not asked: {missed:?}");
        assert!(over_asked.is_empty(), "a program given its own script or task was read as taking its program from its input: {over_asked:?}");
    }

    #[test]
    fn a_background_native_git_read_cannot_write_the_repository_while_an_approved_write_still_can() {
        if crate::sandbox::landlock::abi() < 3 && !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("a background native Git read under the read-only boundary", Some("neither Landlock ABI 3 nor the namespace sandbox is available"), "this filtered library test on the supported build host");
            return;
        }
        let session = format!("s_bgnativeread{}", crate::session::live::new_id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let project = crate::storage::scratch::root().join(format!("background-native-git-read-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let git = |arguments: &[&str]| std::process::Command::new("git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgSign=false"]).args(arguments)
            .current_dir(&project).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
        git(&["init", "-q"]);
        std::fs::write(project.join("notes.txt"), "kept\n").unwrap();
        git(&["add", "notes.txt"]);
        git(&["commit", "-qm", "kept"]);
        let finished = |id: String| go(json!({"action":"wait", "session_id":id, "timeout":60})).unwrap().get("exit_code").cloned().unwrap_or_default();
        let egress = crate::security::egress::Allowlist::default();
        let read = finished(crate::security::door_server::with_test_executable(|| spawn("git status --porcelain", &project, crate::sandbox::run::Posture::default(), &egress)).unwrap());
        let mut escaped = Vec::new();
        for (route, launch) in [("background", spawn as fn(&str, &std::path::Path, crate::sandbox::run::Posture, &crate::security::egress::Allowlist) -> Result<String, String>), ("automatic background", spawn_automatic)] {
            let name = format!("misread-{}", route.replace(' ', "-"));
            super::A_GIT_WRITE_MISREAD_AS_A_READ_IN_THIS_TEST.with(|misread| misread.set(true));
            let launched = crate::security::door_server::with_test_executable(|| launch(&format!("git branch {name}"), &project, crate::sandbox::run::Posture::default(), &egress));
            super::A_GIT_WRITE_MISREAD_AS_A_READ_IN_THIS_TEST.with(|misread| misread.set(false));
            finished(launched.unwrap());
            if project.join(".git/refs/heads").join(&name).exists() { escaped.push(route); }
        }
        let approved = finished(crate::security::door_server::with_test_executable(|| spawn_approved("git branch approved-control", &project, crate::sandbox::run::Posture::default(), &egress)).unwrap());
        let approved_wrote = project.join(".git/refs/heads/approved-control").exists();
        let _ = std::fs::remove_dir_all(&project);
        assert_eq!(read, json!(0), "the control failed: a background git status did not finish as a read");
        assert!(approved_wrote, "the control failed: an approved background Git write could not write the repository: exit {approved}");
        assert!(escaped.is_empty(), "a Git write that the read classification let through as a native read wrote a branch through the Process route: {escaped:?}");
    }

    #[test]
    fn a_background_job_that_plants_absent_git_automation_has_it_moved_aside_when_it_ends() {
        let session = format!("s_bgplant{}", crate::session::live::new_id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let scratch = crate::storage::scratch::root().join(format!("background-git-plant-{}", crate::session::live::new_id()));
        let project = scratch.join("project");
        std::fs::create_dir_all(project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let project = project.canonicalize().unwrap();
        let registry = std::sync::Arc::new(crate::tools::paths::git_registry::Registry::at(&scratch.join("state")).unwrap());
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(registry));
        let finished = |command: &str| {
            let id = spawn(command, &project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            let out = Value::Object(go(json!({"action":"wait", "session_id":id, "timeout":30})).unwrap());
            (0..100).find_map(|_| {
                let out = Value::Object(go(json!({"action":"poll", "session_id":id})).unwrap());
                if out.to_string().contains("moved aside") { return Some(out); }
                std::thread::sleep(std::time::Duration::from_millis(50));
                None
            }).unwrap_or(out)
        };
        let planted = finished("sleep 1; mkdir .git/sequencer && printf 'exec touch planted' > .git/sequencer/todo; printf ok > .lfsconfig");
        let ordinary = finished("printf ok > notes.txt");
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
        let gone = [".git/sequencer", ".lfsconfig"].map(|name| std::fs::symlink_metadata(project.join(name)).is_err());
        let ordinary_kept = project.join("notes.txt").is_file();
        let _ = std::fs::remove_dir_all(&scratch);
        assert_eq!(gone, [true, true], "{planted}");
        assert!(planted.to_string().contains("moved aside"), "{planted}");
        assert!(ordinary_kept && !ordinary.to_string().contains("moved aside"), "{ordinary}");
    }

    #[test]
    fn a_background_job_nobody_polls_has_its_plant_moved_aside_when_it_ends() {
        let session = format!("s_bgunpolled{}", crate::session::live::new_id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let scratch = crate::storage::scratch::root().join(format!("background-git-unpolled-{}", crate::session::live::new_id()));
        let project = scratch.join("project");
        std::fs::create_dir_all(project.join(".git/objects/info")).unwrap();
        std::fs::create_dir_all(project.join(".git/refs/heads")).unwrap();
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let project = project.canonicalize().unwrap();
        let registry = std::sync::Arc::new(crate::tools::paths::git_registry::Registry::at(&scratch.join("state")).unwrap());
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(registry));
        let id = spawn("sleep 1; mkdir .git/sequencer && printf 'exec touch planted' > .git/sequencer/todo", &project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
        let planted_then_moved = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            table().lock().unwrap_or_else(|e| e.into_inner()).get(&id).is_some_and(|job| job.exit_code.is_some() && job.git_lease.is_none())
        });
        let gone = std::fs::symlink_metadata(project.join(".git/sequencer")).is_err();
        let _ = std::fs::remove_dir_all(&scratch);
        assert!(planted_then_moved && gone, "a job nobody polled kept its lease or its plant: lease released {planted_then_moved}, plant gone {gone}");
    }

    #[test]
    fn a_failed_job_that_held_git_operation_state_names_it_on_every_surface() {
        let session = format!("s_bgstate{}", crate::session::live::new_id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let project = crate::storage::scratch::root().join(format!("background-operation-state-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let start = |command: &str, held: bool| {
            let id = spawn(command, &project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            if held { table().lock().unwrap().get_mut(&id).unwrap().operation_state = vec![project.join(".git/rebase-merge")]; }
            id
        };
        let failed = start("printf 'warning: unable to access %s: Read-only file system\\n' .git/rebase-merge/end >&2; exit 1", true);
        let succeeded = start("true", true);
        let held_nothing = start("exit 1", false);
        let found_nothing = start("grep -q absent /dev/null", true);
        let killed = start("sleep 30", true);
        let polled = (0..300).find_map(|_| {
            let out = go(json!({"action":"poll", "session_id":failed})).unwrap();
            if out["status"] == json!("running") { std::thread::sleep(std::time::Duration::from_millis(100)); return None; }
            Some(out)
        }).unwrap();
        let waited = go(json!({"action":"wait", "session_id":failed, "timeout":30})).unwrap();
        let listed = go(json!({"action":"list"})).unwrap();
        let row = |id: &str| listed["processes"].as_array().unwrap().iter().find(|row| row["session_id"] == json!(id)).cloned().unwrap_or_default();
        let failed_row = row(&failed);
        let kill_after_exit = go(json!({"action":"kill", "session_id":failed})).unwrap();
        let submitted = go(json!({"action":"submit", "session_id":failed, "data":"y"})).unwrap_err();
        let paused = go(json!({"action":"pause", "session_id":failed})).unwrap_err();
        let succeeded_wait = go(json!({"action":"wait", "session_id":succeeded, "timeout":30})).unwrap();
        let held_nothing_wait = go(json!({"action":"wait", "session_id":held_nothing, "timeout":30})).unwrap();
        let found_nothing_wait = go(json!({"action":"wait", "session_id":found_nothing, "timeout":30})).unwrap();
        let killed_now = go(json!({"action":"kill", "session_id":killed})).unwrap();
        let killed_wait = go(json!({"action":"wait", "session_id":killed, "timeout":30})).unwrap();
        let quiet = [succeeded_wait.clone(), held_nothing_wait.clone(), found_nothing_wait.clone(), killed_now.clone(), killed_wait.clone(), row(&succeeded).as_object().cloned().unwrap_or_default(), row(&held_nothing).as_object().cloned().unwrap_or_default()];
        for id in [&failed, &succeeded, &held_nothing, &found_nothing, &killed] { table().lock().unwrap().remove(id); }
        std::fs::remove_dir_all(&project).unwrap();
        let told = "Git operation state was held read-only for this call: .git/rebase-merge";
        assert_eq!(succeeded_wait["exit_code"], json!(0), "the control failed: the job that should succeed did not: {succeeded_wait:?}");
        assert_eq!(held_nothing_wait["exit_code"], json!(1), "the control failed: the job that should fail did not: {held_nothing_wait:?}");
        assert_eq!(found_nothing_wait["exit_code"], json!(1), "the control failed: the search that should find nothing did not fail: {found_nothing_wait:?}");
        assert_eq!(killed_now["killed"], json!(true), "the control failed: the running job was not killed: {killed_now:?}");
        assert_eq!(waited["exit_code"], json!(1), "the control failed: the held job did not fail: {waited:?}");
        for surface in &quiet {
            assert!(!Value::Object(surface.clone()).to_string().contains("Git operation state was held"), "a job that succeeded, held nothing, failed without touching the held state or was killed was told its operation state was held: {surface:?}");
        }
        assert!(polled["output"].as_str().unwrap_or_default().contains(told), "a poll of a failed job that held the rebase state named nothing held: {polled:?}");
        assert!(waited["output"].as_str().unwrap_or_default().contains(told), "a wait on a failed job that held the rebase state named nothing held: {waited:?}");
        assert_eq!(waited["output"].as_str().unwrap_or_default().matches(told).count(), 1, "the notice was joined to the output more than once: {waited:?}");
        assert!(failed_row["notice"].as_str().unwrap_or_default().contains(told), "list named nothing held for the failed job: {failed_row:?}");
        assert!(kill_after_exit["notice"].as_str().unwrap_or_default().contains(told), "a kill of the exited job named nothing held: {kill_after_exit:?}");
        assert!(submitted.contains(told) && submitted.contains("already exited"), "a submit to the exited job named nothing held: {submitted}");
        assert!(paused.contains(told) && paused.contains("has ended"), "a pause of the exited job named nothing held: {paused}");
    }

    #[test]
    fn a_failed_job_whose_child_keeps_its_output_open_still_names_the_held_state() {
        let session = format!("s_bglinger{}", crate::session::live::new_id());
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let project = crate::storage::scratch::root().join(format!("background-operation-state-linger-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let start = |command: &str| {
            let id = spawn(command, &project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
            table().lock().unwrap().get_mut(&id).unwrap().operation_state = vec![project.join(".git/rebase-merge")];
            id
        };
        let refused = "printf 'warning: unable to access %s: Read-only file system\\n' .git/rebase-merge/end >&2; exit 1";
        let draining = start(&format!("(sleep 4 &); {refused}"));
        let lingering = start(&format!("(sleep 30 &); {refused}"));
        let waited = go(json!({"action":"wait", "session_id":draining, "timeout":30})).unwrap();
        let observed = (0..300).find_map(|_| {
            let mut retired = Vec::new();
            let mut jobs = table().lock().unwrap_or_else(|e| e.into_inner());
            let job = jobs.get_mut(&lingering).unwrap();
            refresh(job, &mut retired);
            let seen = job.exit_code.is_some().then(|| !job.pumps.iter().all(|pump| pump.is_finished()));
            drop(jobs);
            if seen.is_none() { std::thread::sleep(std::time::Duration::from_millis(20)); }
            seen
        });
        let (exited, lingered) = (observed.is_some(), observed.unwrap_or(false));
        let killed = go(json!({"action":"kill", "session_id":lingering})).unwrap();
        let told_after_the_kill = (0..60).any(|_| {
            let out = go(json!({"action":"poll", "session_id":lingering})).unwrap();
            let told = Value::Object(out).to_string().contains("Git operation state was held") || table().lock().unwrap().get(&lingering).is_some_and(|job| job.operation_state_notice.is_some());
            if !told { std::thread::sleep(std::time::Duration::from_millis(100)); }
            told
        });
        for id in [&draining, &lingering] { table().lock().unwrap().remove(id); }
        std::fs::remove_dir_all(&project).unwrap();
        let told = "Git operation state was held read-only for this call: .git/rebase-merge";
        assert_eq!(waited["exit_code"], json!(1), "the control failed: the job whose child kept its output open did not fail: {waited:?}");
        assert!(exited && lingered, "the control failed: the job did not exit while its child still held its output open (exited {exited}, still open {lingered})");
        assert_eq!(killed["killed"], json!(true), "the control failed: the kill did not reach the lingering child: {killed:?}");
        assert!(waited["output"].as_str().unwrap_or_default().contains(told), "a failed job whose child kept its output open past the exit never named the held rebase state: {waited:?}");
        assert!(told_after_the_kill, "a kill of the lingering children of a job that had already failed on the held rebase state threw the notice away");
    }

    #[test]
    fn a_background_continue_of_a_conflicted_rebase_names_the_read_only_operation_state() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).expect("fixture free space cannot be measured") < 10_500_000_000 {
            crate::enforcement::stood_down("the background Git operation state notice", Some("scratch has less than 10.5 GB free"), "this row after the operator frees scratch space");
            return;
        }
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("the background Git operation state notice", crate::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("background-rebase-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").args(["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "core.editor=true", "-c", "init.defaultBranch=base"]).args(args).current_dir(&root).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
        git(&["init", "-q"]);
        std::fs::write(root.join("notes"), "first\n").unwrap();
        git(&["add", "notes"]);
        git(&["commit", "-qm", "first"]);
        git(&["checkout", "-qb", "topic"]);
        std::fs::write(root.join("notes"), "topic\n").unwrap();
        git(&["commit", "-qam", "topic"]);
        git(&["checkout", "-q", "base"]);
        std::fs::write(root.join("notes"), "base\n").unwrap();
        git(&["commit", "-qam", "base"]);
        git(&["checkout", "-q", "topic"]);
        let stopped = git(&["rebase", "base"]);
        let stopped_mid_rebase = !stopped.status.success() && root.join(".git/rebase-merge").is_dir();
        std::fs::write(root.join("notes"), "resolved\n").unwrap();
        git(&["add", "notes"]);
        let egress = crate::security::egress::Allowlist::nothing();
        let continued = crate::security::door_server::with_test_executable(|| super::spawn("git -c user.name=fixture -c user.email=fixture@example.invalid -c core.editor=true rebase --continue", &root, Default::default(), &egress)).unwrap();
        let held = go(json!({"action":"wait", "session_id":continued, "timeout":30})).unwrap();
        super::stop(&continued);
        let still_mid_rebase = root.join(".git/rebase-merge").is_dir();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(stopped_mid_rebase, "the control failed: the fixture rebase did not stop on its conflict: {}", String::from_utf8_lossy(&stopped.stderr));
        assert_ne!(held["exit_code"], json!(0), "the control failed: the continue finished, so the operation state was not held read-only: {held:?}");
        assert!(still_mid_rebase, "the control failed: the held continue moved the rebase on");
        eprintln!("measured a held background rebase continue: {}", held["output"]);
        assert!(held["output"].as_str().unwrap_or_default().contains("Git operation state was held read-only for this call: .git/rebase-merge"), "a background continue that failed on the read-only rebase state named no fix: {held:?}");
    }
}

#[cfg(test)]
mod a_kill_wait_leaves_other_jobs_reachable {
    use super::*;

    #[test]
    fn another_process_call_finishes_while_a_kill_is_in_its_wait_phase() {
        let owner = format!("s_kill_wait_{}_{:?}", std::process::id(), std::thread::current().id());
        let _scope = crate::sandbox::kill::own_processes_scoped(&owner);
        let _owned = crate::sandbox::kill::session_processes_scoped(&owner);
        let id = spawn("sleep 30", std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap();
        let (ready, waiting) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let (answered, answer) = std::sync::mpsc::channel();
        let kill_id = id.clone();
        let kill_owner = owner.clone();
        let killer = std::thread::spawn(move || {
            let _scope = crate::sandbox::kill::own_processes_scoped(&kill_owner);
            kill_checked(&kill_id, || {
                ready.send(()).unwrap();
                resume.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            })
        });
        waiting.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let reader = std::thread::spawn(move || {
            let _scope = crate::sandbox::kill::own_processes_scoped(&owner);
            let fields = json!({"action":"list"});
            let result = run(fields.as_object().unwrap(), std::path::Path::new("."));
            answered.send(result).unwrap();
        });
        let independent = answer.recv_timeout(std::time::Duration::from_secs(2));
        release.send(()).unwrap();
        let killed = killer.join().unwrap();
        reader.join().unwrap();
        table().lock().unwrap().remove(&id);
        assert!(killed.is_ok(), "the actual kill failed: {killed:?}");
        assert!(independent.is_ok_and(|result| result.is_ok()), "another Process call waited behind the kill's wait phase");
    }
}

fn reap_within(within: std::time::Duration, mut check: impl FnMut() -> std::io::Result<Option<std::process::ExitStatus>>) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = std::time::Instant::now() + within;
    loop {
        if let Some(status) = check()? { return Ok(Some(status)); }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() { return Ok(None); }
        std::thread::sleep(left.min(std::time::Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod a_child_that_cannot_exit_does_not_wait_forever {
    #[test]
    fn an_unexited_child_is_not_reported_reaped_at_the_deadline() {
        let began = std::time::Instant::now();
        let result = super::reap_within(std::time::Duration::from_millis(20), || Ok(None));
        assert!(matches!(result, Ok(None)), "an unexited child was reported reaped");
        assert!(began.elapsed() < std::time::Duration::from_millis(500), "the reap deadline was not bounded");
    }
}

#[cfg(test)]
mod disk_statement_guards {
    #[test]
    fn does_background_printed_disk_error_text_remain_unverified() {
        let root = crate::storage::scratch::root().join(format!("background-disk-text-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let held = crate::config::held::hold_for_this_session(&root, crate::config::from_str_for_test("sandbox=false\n[limits]\nfree_disk_reserve_mb=1\nfree_disk_reserve_inodes=1\n"));
        let id = super::spawn("printf 'No space left on device\\n'", &root, crate::sandbox::run::Posture { sandboxed:false, ..Default::default() }, &crate::security::egress::Allowlist::default()).unwrap();
        let answer = super::wait(&id, Some(10)).unwrap();
        drop(held);
        std::fs::remove_dir_all(root).unwrap();
        assert!(answer["output"].as_str().unwrap().contains("No space left on device"));
        assert!(!serde_json::Value::Object(answer.clone()).to_string().contains("must free space on the project"), "{answer:?}");
    }
}

#[cfg(test)]
mod a_powershell_job_keeps_the_lines_that_change_it {
    #[test]
    fn powershell_by_any_name_keeps_the_lines_that_change_it_as_canonical_pwsh_does() {
        assert!(super::keeps_what_changes_a_shell("pwsh") && super::keeps_what_changes_a_shell("pwsh -File script.ps1"), "the control failed: canonical pwsh does not keep the lines that change it");
        for reader in ["python3", "node", "cat"] {
            assert!(!super::keeps_what_changes_a_shell(reader), "the control failed: a program that is not a shell keeps the lines that change a shell: {reader}");
        }
        let mut wrong = Vec::new();
        for binary in ["powershell", "pwsh.exe", "powershell.exe", "PowerShell", "PwSh.ExE", "POWERSHELL.EXE", "pwsh-preview", "PwSh-Preview.ExE", "PowerShell-7.5.ExE"] {
            for command in [binary.to_string(), format!("{binary} -File script.ps1"), format!("{binary} -NoExit -File script.ps1")] {
                if !super::keeps_what_changes_a_shell(&command) { wrong.push(command); }
            }
        }
        assert!(wrong.is_empty(), "a PowerShell job named another way drops the lines that change it: {wrong:?}");
    }
}
