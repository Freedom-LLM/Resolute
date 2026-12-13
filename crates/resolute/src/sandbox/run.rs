use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::cgroup::{Breach, ToolCgroup};
use super::policy::ResourceLimits;

#[cfg(test)]
std::thread_local! { pub(crate) static INJECTED_BREACH: std::cell::RefCell<Option<Breach>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
thread_local! { static NAMESPACE_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
pub(crate) struct NamespaceOnly;

#[cfg(test)]
pub(crate) fn namespace_only_here() -> NamespaceOnly { NAMESPACE_ONLY.with(|held| held.set(true)); NamespaceOnly }

#[cfg(test)]
impl Drop for NamespaceOnly { fn drop(&mut self) { NAMESPACE_ONLY.with(|held| held.set(false)); } }

#[cfg(test)]
thread_local! { static EVIDENCE_LAUNCH_PROBE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
pub(crate) struct EvidenceLaunchProbe(bool);

#[cfg(test)]
pub(crate) fn evidence_launch_probe_scoped() -> EvidenceLaunchProbe {
    EvidenceLaunchProbe(EVIDENCE_LAUNCH_PROBE.with(|held| held.replace(true)))
}

#[cfg(test)]
impl Drop for EvidenceLaunchProbe {
    fn drop(&mut self) { EVIDENCE_LAUNCH_PROBE.with(|held| held.set(self.0)); }
}

pub struct Completed {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub turn_ran_out: bool,
    pub breach: Option<Breach>,
    pub throttled_us: u64,
}

impl Completed {
    pub fn what_it_ran_past(&self, wall_time_secs: u64) -> String {
        if self.turn_ran_out {
            "the time the turn had left under its --timeout or timeout_sec".to_string()
        } else {
            format!("its {wall_time_secs}s wall-time limit")
        }
    }

    pub fn ended_by_sigsys(&self) -> bool {
        self.signal == Some(SIGSYS)
    }

    pub fn kill_note(&self) -> Option<String> {
        match self.signal? {
            libc::SIGXFSZ => Some("... ended by SIGXFSZ: a per-file size limit or a sent signal may be responsible; the cause is unconfirmed. Resolute applies the tool's file-size rlimit, capped by the inherited hard limit. The operator must inspect that limit and output sizes before retrying ...".into()),
            SIGSYS => Some(
                "... ended by SIGSYS; it can be the seccomp filter or a signal the tool itself \
                 or another process sent. The cause is not confirmed. The operator can choose \
                 a per-tool syscall-filter waiver for this session ..."
                    .to_string(),
            ),
            signal if crate::sandbox::kill::stopped_by_resolute() => Some(format!(
                "... killed by signal {signal}: Resolute stopped this process because the \
                 session was killed or the daemon was stopped, on the operator's instruction. \
                 Nothing on the host did it ..."
            )),
            signal if crate::sandbox::kill::this_thread_is_told_to_stop() => Some(format!(
                "... killed by signal {signal}: Resolute stopped this process because the turn \
                 it belonged to was interrupted or its session was told to stop. Nothing on \
                 the host did it ..."
            )),
            signal => Some(format!("... terminated by signal {signal}; its sender and cause are unconfirmed. A host process, the tool itself or a resource limit may be responsible. The operator must inspect available process and resource evidence before choosing a repair ...")),
        }
    }

    pub fn termination_note(&self, program: &str) -> Option<String> {
        self.confinement_note().map(|note| format!("{program} terminated while running. {note}"))
    }

    pub fn resource_limit_receipt(&self) -> Option<serde_json::Value> {
        let breach = self.breach.as_ref()?;
        Some(serde_json::json!({
            "limit_type": breach.limit.limit_type(), "limit_value": breach.limit_value,
            "current_value": breach.current_value, "action_taken": breach.action_taken(),
            "exit_code": self.exit_code, "signal": self.signal,
        }))
    }

    pub fn observed_result(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut result = serde_json::json!({"exit_code":self.exit_code,"signal":self.signal,"stdout":String::from_utf8_lossy(&self.stdout),"stderr":String::from_utf8_lossy(&self.stderr)}).as_object().unwrap().clone();
        if let Some(receipt) = self.resource_limit_receipt() { result.insert("resource_limit".into(), receipt); }
        result
    }

    pub fn confinement_note(&self) -> Option<String> {
        if self.breach.as_ref().is_some_and(|breach| breach.limit != super::cgroup::Limit::Pids || self.signal.is_some()) {
            return self.limit_note();
        }
        self.kill_note()
    }

    pub fn limit_note(&self) -> Option<String> {
        if let Some(breach) = &self.breach {
            return Some(format!(
                "{} Observed command exit code: {}; signal: {}. {}",
                breach.tool_error(), self.exit_code.map(|code| code.to_string()).unwrap_or_else(|| "none".into()), self.signal.map(|signal| signal.to_string()).unwrap_or_else(|| "none".into()),
                match breach.limit {
                    super::cgroup::Limit::Memory => "Every tool's memory limit is scaled to fit under \
                         `daemon.session_memory_budget_mb`; raise that if this tool legitimately \
                         needs more.",
                    super::cgroup::Limit::Pids => "The process-count limit is the tool's own and is \
                         not a setting. The command's author must start fewer processes; the operator \
                         can inspect its launch pattern before retrying.",
                }
            ));
        }
        None
    }

    pub fn throttle_note(&self, elapsed: Duration) -> Option<String> {
        let throttled = Duration::from_micros(self.throttled_us);
        if throttled < THROTTLE_FLOOR
            || throttled.as_secs_f64() < elapsed.as_secs_f64() * THROTTLE_SHARE
        {
            return None;
        }
        Some(format!(
            "{:.1}s of that was spent throttled at the CPU ceiling, not working",
            throttled.as_secs_f64()
        ))
    }
}

pub(crate) fn timeout_throttle_note(note: &str) -> String {
    format!("{note}; a longer permitted timeout may allow finite work to finish. CPU capacity affects throughput; the operator's hard timeout ceiling still applies.")
}

const SIGSYS: i32 = libc::SIGSYS;

const THROTTLE_SHARE: f64 = 0.20;

const THROTTLE_FLOOR: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug)]
pub struct Confinement {
    pub limits: ResourceLimits,
    pub wall_time_secs: u64,
    pub seccomp: bool,
    pub no_new_privs: bool,
    pub deny_network: bool,
    pub deny_subprocess: bool,
    pub evidence: bool,
    pub protect_git_automation: bool,
    pub egress_bridge: bool,
    pub own_tree: bool,
    pub messages_in_english: bool,
}

impl Confinement {
    pub fn standard() -> Confinement {
        let _ = super::netns::session_namespaces();
        Confinement {
            limits: super::policy::DEFAULT_LIMITS,
            wall_time_secs: super::policy::DEFAULT_LIMITS.wall_time_secs,
            seccomp: true,
            no_new_privs: true,
            deny_network: false,
            deny_subprocess: false,
            evidence: false,
            protect_git_automation: true,
            egress_bridge: matches!(crate::security::bridge::posture_for(true), crate::security::bridge::Posture::Enforced | crate::security::bridge::Posture::SetupFailed),
            own_tree: false,
            messages_in_english: false,
        }
    }

    pub fn with_messages_in_english(self) -> Confinement {
        Confinement {
            messages_in_english: true,
            ..self
        }
    }

    pub(crate) fn needs_egress_bridge(self) -> bool {
        self.egress_bridge || (self.no_new_privs && !self.deny_network && !super::spawn::Sandbox::available() && super::landlock::abi() >= 4)
    }

    pub fn in_its_own_tree(self) -> Confinement {
        Confinement {
            own_tree: true,
            ..self
        }
    }

    pub fn without_isolation(self) -> Confinement {
        Confinement {
            seccomp: false,
            no_new_privs: false,
            egress_bridge: false,
            own_tree: false,
            ..self
        }
    }

    pub fn waived(self, waiver: Waiver) -> Confinement {
        match waiver {
            Waiver::None => self,
            Waiver::SyscallFilter => Confinement {
                seccomp: false,
                ..self
            },
        }
    }

    pub fn for_posture(self, posture: Posture) -> Confinement {
        let held = self.waived(posture.waiver);
        if posture.sandboxed {
            held
        } else {
            held.without_isolation()
        }
    }

    pub fn without_network(self) -> Confinement {
        Confinement {
            deny_network: true,
            ..self
        }
    }

    pub fn with_wall_time(self, seconds: u64) -> Confinement {
        Confinement {
            wall_time_secs: seconds,
            ..self
        }
    }
}

thread_local! {
    static DECLARED: std::cell::RefCell<Vec<super::spawn::Mount>> = const { std::cell::RefCell::new(Vec::new()) };
    static OPERATOR_MEMORY: std::cell::RefCell<Option<super::spawn::Mount>> = const { std::cell::RefCell::new(None) };
}

pub struct AdditionalMounts(Vec<super::spawn::Mount>);
impl Drop for AdditionalMounts {
    fn drop(&mut self) { DECLARED.with(|held| *held.borrow_mut() = std::mem::take(&mut self.0)); }
}
pub(crate) fn additional_mounts_for_this_call(mounts: Vec<super::spawn::Mount>) -> AdditionalMounts {
    DECLARED.with(|held| { let mut held=held.borrow_mut();let previous=held.clone();held.extend(mounts);AdditionalMounts(previous) })
}

pub struct DeclaredForThisCall;

impl Drop for DeclaredForThisCall {
    fn drop(&mut self) {
        DECLARED.with(|held| held.borrow_mut().clear());
        OPERATOR_MEMORY.with(|held| *held.borrow_mut() = None);
    }
}

pub(crate) fn declared_writable_roots() -> Vec<std::path::PathBuf> {
    DECLARED.with(|held| held.borrow().iter().filter(|mount| mount.access == super::spawn::Access::ReadWrite).map(|mount| mount.source.clone()).collect())
}

pub fn declare_for_this_call(mounts: Vec<super::spawn::Mount>) -> DeclaredForThisCall {
    DECLARED.with(|held| *held.borrow_mut() = mounts);
    DeclaredForThisCall
}

pub(crate) fn declare_operator_memory_for_this_call(mount: super::spawn::Mount) -> DeclaredForThisCall {
    OPERATOR_MEMORY.with(|held| *held.borrow_mut() = Some(mount.clone()));
    declare_for_this_call(vec![mount])
}

pub(crate) fn known_tool_environment_value(name: &str) -> Option<String> {
    if matches!(name, "HOME" | "PWD") { return None; }
    if let Some(value) = crate::install::tools::known_environment_value(name) { return Some(value); }
    let held = crate::config::held::held_now();
    let sandboxed = held.as_ref().map(|(_, config)| crate::sandbox::enabled_in_config(config));
    if name == "TMPDIR" && sandboxed.is_none() { return None; }
    if name == "TMPDIR" && sandboxed == Some(true) {
        return if super::spawn::Sandbox::available() { Some("/tmp".into()) }
            else { super::netns::session_scratch().ok()?.join("tmp").to_str().map(str::to_owned) };
    }
    let pass = super::environment::pass_through_for(held.as_ref().map(|(path, _)| path.as_path()));
    super::environment::given_to_a_tool(&pass).into_iter().find_map(|(key, value)| (key == name).then(|| value.into_string().ok()).flatten())
}

pub fn enabled_at(cwd: &std::path::Path) -> bool {
    match crate::config::load_for_cwd(cwd) {
        Ok(config) => crate::sandbox::enabled_in_config(&config),
        Err(_) => true,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Waiver {
    #[default]
    None,
    SyscallFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sandboxed(pub bool);

impl Default for Sandboxed {
    fn default() -> Sandboxed {
        Sandboxed(true)
    }
}

impl Sandboxed {
    pub fn confines(self) -> bool {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posture {
    pub waiver: Waiver,
    pub sandboxed: bool,
}

impl Default for Posture {
    fn default() -> Posture {
        Posture {
            waiver: Waiver::None,
            sandboxed: true,
        }
    }
}

impl Posture {
    pub fn sandboxed(waiver: Waiver) -> Posture {
        Posture {
            waiver,
            sandboxed: true,
        }
    }

    pub fn for_cwd(cwd: &std::path::Path) -> Posture {
        Posture {
            waiver: Waiver::None,
            sandboxed: enabled_at(cwd),
        }
    }
}

pub fn confined(
    program: &str,
    args: &[&str],
    cwd: &std::path::Path,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    confined_with_project_layer(program, args, cwd, confinement, egress, None, false)
}

pub(crate) fn confined_automatic_bash(
    program: &str,
    args: &[&str],
    cwd: &std::path::Path,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    let declared = DECLARED.with(|held| held.borrow().clone());
    let boundary = automatic_bash_boundary(cwd, &declared)?;
    confined_with_project_layer(program, args, cwd, confinement, egress, Some(boundary), false)
}

fn parallel_profile_grants() -> std::io::Result<[super::spawn::Mount; 2]> {
    let fetch = super::netns::fetch_configuration()?;
    Ok(["parallel", "parallelrc"].map(|name| super::spawn::Mount { source: fetch.join(name), access: super::spawn::Access::ReadOnly, approved_roots: Vec::new() }))
}

pub(crate) fn automatic_bash_boundary(cwd: &std::path::Path, declared: &[super::spawn::Mount]) -> std::io::Result<super::landlock::Prepared> {
    let scratch = super::netns::session_scratch()?;
    let mut declared = declared.to_vec();
    declared.extend(crate::install::tools::mounts()?);
    declared.extend(parallel_profile_grants()?);
    super::landlock::Prepared::for_automatic_call(cwd, &scratch, &declared)?
        .ok_or_else(|| std::io::Error::other(automatic_boundary_remedy(super::spawn::Sandbox::available())))
}

pub(crate) fn automatic_boundary_remedy(namespaces_available: bool) -> &'static str {
    if namespaces_available {
        "This automatic command needs filesystem confinement. The operator must turn the sandbox on, or explicitly approve this call."
    } else {
        "This machine cannot confine this automatic command. The operator must run resolute setup and resolute doctor to enable filesystem confinement, or explicitly approve this call."
    }
}

fn with_evidence_tmp_notice(result: std::io::Result<Completed>, confinement: Confinement) -> std::io::Result<Completed> {
    result.map(|mut done| {
        if confinement.evidence && let Some(notice) = super::netns::evidence_tmp_notice() {
            done.stderr.push(b'\n');
            done.stderr.extend_from_slice(notice.as_bytes());
            done.stderr.push(b'\n');
        }
        done
    })
}

pub(crate) fn confined_private_git_lookup(
    args: &[&str],
    cwd: &std::path::Path,
    confinement: Confinement,
) -> std::io::Result<Completed> {
    confined_with_project_layer("/usr/bin/git", args, cwd, confinement, &crate::security::egress::Allowlist::nothing(), None, true)
}

fn confined_with_project_layer(
    program: &str,
    args: &[&str],
    cwd: &std::path::Path,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
    boundary: Option<super::landlock::Prepared>,
    private_git_lookup: bool,
) -> std::io::Result<Completed> {
    let _scratch = confinement.evidence.then(super::netns::fresh_evidence_scratch).transpose()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    let handoff = open_egress_channel(&mut command, confinement)?;
    let (cgroup, _cache) = apply_confinement_with(
        &mut command,
        confinement,
        handoff_fd(&handoff),
        door_port(&handoff),
        Netns::Ours,
        &RepositoryReaderBoundary::Standard,
    ).map_err(|err| spawn_failure(err, &handoff))?;
    if command.get_program() == "/usr/bin/git" && (private_git_lookup || egress.private_lease.is_some()) {
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        command.env_remove("GIT_SSH");
        command.env_remove("GIT_SSH_COMMAND");
        command.env_remove("GIT_SSH_VARIANT");
    }
    if let Some(lease) = &egress.private_lease {
        let Some(token) = lease.token().filter(|_| handoff.is_some()) else {
            return Err(std::io::Error::other("Private network access requires the sandbox egress bridge. The operator can repair the sandbox with resolute doctor."));
        };
        command.env(crate::security::connect_adapter::MATERIAL,serde_json::json!({"port":door_port(&handoff),"authority":lease.destination.lease_authority(),"token":token}).to_string());
        if lease.destination.transport==crate::security::private_egress::Transport::Tcp {command.env("RESOLUTE_TCP_FAMILY",if lease.destination.peer.is_ipv6(){"6"}else{"4"});}
        let listener = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, door_port(&handoff));
        let credentials = format!("resolute:{token}");
        let url = format!("http://{credentials}@{listener}");
        for (name, value) in crate::security::bridge::proxy_env(&url) {
            command.env(name, value);
        }
        if command.get_program() == "/usr/bin/git" {
            command.env("GIT_HTTP_PROXY_AUTHMETHOD", "basic");
        }
    }
    if let Some(boundary) = boundary {
        // SAFETY: the prepared ruleset is owned by the child hook and installed through syscalls before exec.
        unsafe { command.pre_exec(move || boundary.install_for_automatic_child()); }
    }
    let mut child = super::kill::spawn_owned(&mut command)
        .map_err(|err| spawn_failure(err, &handoff))?;

    let _door = adopt_door(handoff, egress, &mut child, cgroup.as_ref())?;

    with_evidence_tmp_notice(collect(child, cgroup, confinement.wall_time_secs, None), confinement)
}

fn automatic_git_read_boundary(cwd: &std::path::Path, declared: &[super::spawn::Mount]) -> std::io::Result<super::landlock::Prepared> {
    let boundary = automatic_bash_boundary(cwd, declared)?;
    let (_, session_tmp) = super::netns::opened_evidence_session_tmp()?;
    boundary.grant_repository_metadata_read(&session_tmp)?;
    Ok(boundary)
}

enum ReaderLaunchBoundary {
    Prepared(super::landlock::Prepared),
    Automatic { cwd: std::path::PathBuf, declared: Vec<super::spawn::Mount> },
}

pub(crate) fn spawn_long_lived(
    command: &mut Command,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<(
    std::process::Child,
    Option<ToolCgroup>,
    Option<LongLivedDoor>,
)> {
    spawn_long_lived_with_boundary(command, confinement, egress, None, RepositoryReaderBoundary::Standard)
}

pub(crate) fn spawn_long_lived_automatic(
    command: &mut Command,
    cwd: &std::path::Path,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<(std::process::Child, Option<ToolCgroup>, Option<LongLivedDoor>)> {
    let declared = DECLARED.with(|held| held.borrow().clone());
    let boundary = automatic_bash_boundary(cwd, &declared)?;
    spawn_long_lived_with_boundary(command, confinement, egress, Some(ReaderLaunchBoundary::Prepared(boundary)), RepositoryReaderBoundary::Standard)
}

pub(crate) fn spawn_git_read_long_lived(
    command: &mut Command,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<(std::process::Child, Option<ToolCgroup>, Option<LongLivedDoor>)> {
    super::git_read::bind_read_configuration(command);
    spawn_long_lived_with_boundary(command, super::git_read::without_read_helpers(confinement), egress, None, RepositoryReaderBoundary::ReadOnly)
}

pub(crate) fn spawn_git_read_long_lived_automatic(
    command: &mut Command,
    cwd: &std::path::Path,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<(std::process::Child, Option<ToolCgroup>, Option<LongLivedDoor>)> {
    let declared = DECLARED.with(|held| held.borrow().clone());
    let boundary = ReaderLaunchBoundary::Automatic { cwd: cwd.to_path_buf(), declared };
    super::git_read::bind_read_configuration(command);
    spawn_long_lived_with_boundary(command, super::git_read::without_read_helpers(confinement), egress, Some(boundary), RepositoryReaderBoundary::ReadOnly)
}

fn spawn_long_lived_with_boundary(
    command: &mut Command,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
    boundary: Option<ReaderLaunchBoundary>,
    reader: RepositoryReaderBoundary,
) -> std::io::Result<(std::process::Child, Option<ToolCgroup>, Option<LongLivedDoor>)> {
    let parent_scratch = if matches!(reader, RepositoryReaderBoundary::ReadOnly) {
        Some(super::netns::pin_session_scratch()?)
    } else {
        None
    };
    let _scratch = matches!(reader, RepositoryReaderBoundary::ReadOnly).then(super::netns::fresh_evidence_scratch).transpose()?;
    let scratch = parent_scratch.map(|parent| super::netns::pin_session_scratch().map(|fresh| (parent, fresh))).transpose()?;
    let boundary = match boundary {
        Some(ReaderLaunchBoundary::Prepared(boundary)) => Some(boundary),
        Some(ReaderLaunchBoundary::Automatic { cwd, declared }) => Some(automatic_git_read_boundary(&cwd, &declared)?),
        None => None,
    };
    let handoff = open_egress_channel(command, confinement)?;
    let keepalive = match &handoff {
        Some(_) => {
            let (read, write) = crate::security::door_server::pipe()?;
            let raw = std::os::fd::AsRawFd::as_raw_fd(&write);
            // SAFETY: one `fcntl` between `fork` and `exec`, which is
            // async-signal-safe and allocates nothing.
            unsafe {
                std::os::unix::process::CommandExt::pre_exec(command, move || {
                    crate::security::door_server::keep_across_exec(raw)
                });
            }
            Some((read, write))
        }
        None => None,
    };
    let (cgroup, cache) = apply_confinement_with(
        command,
        confinement,
        handoff_fd(&handoff),
        door_port(&handoff),
        Netns::Ours,
        &reader,
    ).map_err(|err| spawn_failure(err, &handoff))?;
    if let Some(boundary) = boundary {
        // SAFETY: the child owns the prepared file-only ruleset and installs it before exec.
        unsafe { std::os::unix::process::CommandExt::pre_exec(command, move || boundary.install_for_automatic_child()); }
    }
    let mut child = super::kill::spawn_owned(command)
        .map_err(|err| spawn_failure(err, &handoff))?;
    let keepalive = keepalive.map(|(read, write)| {
        drop(write);
        read
    });
    let mut door = adopt_long_lived_door(handoff, egress, &mut child, cgroup.as_ref(), keepalive)?;
    if let Some(scratch) = scratch {
        door.get_or_insert_with(|| LongLivedDoor { _port: None, _scratch: None, _cache: None })._scratch = Some(scratch);
    }
    if cache.is_some() { door.get_or_insert_with(|| LongLivedDoor { _port: None, _scratch: None, _cache: None })._cache = cache; }
    Ok((child, cgroup, door))
}

struct Egress {
    channel: (std::os::fd::OwnedFd, std::os::fd::OwnedFd),
    port: crate::sandbox::netns::DoorPort,
    listener: Option<std::net::TcpListener>,
}

fn open_egress_channel(
    command: &mut Command,
    confinement: Confinement,
) -> std::io::Result<Option<Egress>> {
    if !confinement.needs_egress_bridge() {
        return Ok(None);
    }
    let channel = crate::sandbox::netns::handoff_channel()?;
    if super::spawn::Sandbox::available() {
        let _ = crate::sandbox::netns::session_namespaces()?;
    }
    let namespace = crate::sandbox::netns::session_namespace_id();
    let mut busy = Vec::new();
    let (port, listener) = loop {
        let port = crate::sandbox::netns::reserve_door_port(namespace).ok_or_else(|| {
            std::io::Error::other("The egress bridge has no free ports. The operator can finish another tool call and retry.")
        })?;
        if super::spawn::Sandbox::available() {
            break (port, None);
        }
        match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port.port())) {
            Ok(listener) => break (port, Some(listener)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => busy.push(port),
            Err(error) => return Err(std::io::Error::other(format!("The fallback egress bridge could not bind loopback: {error}. Tool launch is refused; the operator can free the bridge port and retry or run `resolute setup` to enable namespaces. The manual explains sandbox repair under \"Enabling unprivileged user namespaces\"."))),
        }
    };
    let url = crate::security::bridge::proxy_url_for_port(port.port());
    for (name, value) in crate::security::bridge::proxy_env(&url) {
        command.env(name, value);
    }
    Ok(Some(Egress { channel, port, listener }))
}

fn handoff_fd(handoff: &Option<Egress>) -> Option<std::os::fd::RawFd> {
    handoff
        .as_ref()
        .filter(|egress| egress.listener.is_none())
        .map(|egress| std::os::fd::AsRawFd::as_raw_fd(&egress.channel.1))
}

fn door_port(handoff: &Option<Egress>) -> u16 {
    handoff
        .as_ref()
        .map(|egress| egress.port.port())
        .unwrap_or(crate::sandbox::netns::DOOR_PORT)
}

fn spawn_failure(err: std::io::Error, handoff: &Option<Egress>) -> std::io::Error {
    if err.raw_os_error() == Some(libc::ENOSYS)
        && let crate::sandbox::spawn::Openat2::Refused(errno) = crate::sandbox::spawn::openat2_here()
    {
        let release = crate::install::requirements::Kernel::probe().release;
        return std::io::Error::new(err.kind(), format!("Tool launch refused: {}. The operator can repair the sandbox as the manual describes under \"Enabling unprivileged user namespaces\".", crate::sandbox::spawn::openat2_refused_reason(errno, release.as_deref())));
    }
    if err.raw_os_error() == Some(libc::ENOSYS) {
        let release = crate::install::requirements::Kernel::probe().release.unwrap_or_else(|| "unknown".into());
        return std::io::Error::new(err.kind(), format!("Tool launch refused: a required sandbox syscall is unavailable on kernel {release}. Full namespace confinement needs Linux 5.12 or newer with mount_setattr support. The operator must upgrade an older kernel or repair the runtime's syscall policy before launching the tool. The manual explains sandbox repair under \"Enabling unprivileged user namespaces\"."));
    }
    match handoff
        .as_ref()
        .filter(|egress| egress.listener.is_none())
        .and_then(|egress| crate::sandbox::netns::failure_step(&egress.channel.0))
    {
        Some(step) => std::io::Error::new(err.kind(), format!("{step}: {err}. Tool launch refused. The operator should run `resolute doctor` and repair host namespace support with `resolute setup`. The manual explains sandbox repair under \"Enabling unprivileged user namespaces\".")),
        None if err.raw_os_error().is_some() => std::io::Error::new(err.kind(), format!("Tool launch refused: {err}. The operator should check the executable and project paths and permissions, then run `resolute doctor` for host sandbox support. The manual explains sandbox repair under \"When a file or project path is refused\".")),
        None => err,
    }
}

pub(crate) struct AdoptedDoor {
    _open: Option<crate::security::bridge::Open>,
    _port: Option<crate::sandbox::netns::DoorPort>,
    _cache: Option<crate::install::tools::ProjectNpmCache>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Netns {
    Ours,
    AlreadyMade,
    OursWithProcessTree,
}

pub(crate) struct LongLivedDoor {
    _port: Option<crate::sandbox::netns::DoorPort>,
    _scratch: Option<(super::netns::ScratchPin, super::netns::ScratchPin)>,
    _cache: Option<crate::install::tools::ProjectNpmCache>,
}

#[cfg(test)]
type CacheRetirementProbe = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
thread_local! {
    pub(crate) static CACHE_RETIREMENT_PROBE: std::cell::RefCell<Option<CacheRetirementProbe>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
impl LongLivedDoor {
    pub(crate) fn with_cache_for_test(cache: crate::install::tools::ProjectNpmCache) -> Self {
        Self { _port: None, _scratch: None, _cache: Some(cache) }
    }
}

#[cfg(test)]
impl Drop for LongLivedDoor {
    fn drop(&mut self) {
        if self._cache.is_some() {
            let probe = CACHE_RETIREMENT_PROBE.with(|probe| probe.borrow().clone());
            if let Some(probe) = probe { probe(); }
        }
    }
}

fn adopt_long_lived_door(
    handoff: Option<Egress>,
    egress: &crate::security::egress::Allowlist,
    child: &mut std::process::Child,
    cgroup: Option<&ToolCgroup>,
    keepalive: Option<std::os::fd::OwnedFd>,
) -> std::io::Result<Option<LongLivedDoor>> {
    let Some(Egress {
        channel: (ours, theirs),
        port,
        listener,
    }) = handoff
    else {
        return Ok(None);
    };
    drop(theirs);
    let listener = match listener {
        Some(listener) => listener,
        None => match crate::sandbox::netns::receive_listener(&ours) {
            Ok(listener) => listener,
            Err(err) => return Err(no_door(child, cgroup, err)),
        },
    };
    let Some(keepalive) = keepalive else {
        return Err(no_door(
            child,
            cgroup,
            std::io::Error::other("no keepalive was made for this job. The operator should retry and report a repeated egress setup failure to the Resolute maintainer."),
        ));
    };
    match crate::security::door_server::start(listener, egress, keepalive, port) {
        Ok(()) => Ok(Some(LongLivedDoor { _port: None, _scratch: None, _cache: None })),
        Err(err) => Err(no_door(child, cgroup, err)),
    }
}

fn no_door(
    child: &mut std::process::Child,
    cgroup: Option<&ToolCgroup>,
    err: std::io::Error,
) -> std::io::Error {
    kill(&super::kill::process_identity(child.id()), cgroup);
    let _ = child.wait();
    super::kill::forget_child(child.id());
    std::io::Error::new(
        err.kind(),
        format!("the egress bridge could not be opened for this call: {err}. Tool launch is refused; the operator can retry or run `resolute setup` to enable namespace isolation. The manual explains sandbox repair under \"Enabling unprivileged user namespaces\"."),
    )
}

fn adopt_door(
    handoff: Option<Egress>,
    egress: &crate::security::egress::Allowlist,
    child: &mut std::process::Child,
    cgroup: Option<&ToolCgroup>,
) -> std::io::Result<Option<AdoptedDoor>> {
    let Some(Egress {
        channel: (ours, theirs),
        port,
        listener,
    }) = handoff
    else {
        return Ok(None);
    };
    drop(theirs);
    match listener.map(Ok).unwrap_or_else(|| crate::sandbox::netns::receive_listener(&ours)) {
        Ok(listener) => {
            crate::security::bridge::open_with(egress.clone(), listener)
                .map(|open| Some(AdoptedDoor { _open: Some(open), _port: Some(port), _cache: None }))
                .map_err(|err| no_door(child, cgroup, err))
        }
        Err(err) => Err(no_door(child, cgroup, err)),
    }
}

pub(crate) fn spawn_confined_child(
    command: &mut Command,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
    filesystem_already_made: bool,
) -> std::io::Result<(std::process::Child, Option<ToolCgroup>, Option<AdoptedDoor>)> {
    let handoff = open_egress_channel(command, confinement)?;
    let (cgroup, cache) = apply_confinement_with(
        command,
        confinement,
        handoff_fd(&handoff),
        door_port(&handoff),
        if filesystem_already_made { Netns::AlreadyMade } else { Netns::OursWithProcessTree },
        &RepositoryReaderBoundary::Standard,
    ).map_err(|err| spawn_failure(err, &handoff))?;
    let mut child = super::kill::spawn_owned(command)
        .map_err(|err| spawn_failure(err, &handoff))?;
    let mut door = adopt_door(handoff, egress, &mut child, cgroup.as_ref())?;
    if cache.is_some() { door.get_or_insert_with(|| AdoptedDoor { _open: None, _port: None, _cache: None })._cache = cache; }
    Ok((child, cgroup, door))
}

#[cfg(test)]
thread_local! {
    static LAUNCH_LIMITS: std::cell::Cell<Option<ResourceLimits>> = const { std::cell::Cell::new(None) };
}

fn limits_for_launch(command: &Command, mut limits: ResourceLimits) -> std::io::Result<ResourceLimits> {
    let config = match crate::config::held::held_now() {
        Some((_, config)) => config,
        None => crate::config::held::for_the_session(
            command.get_current_dir().unwrap_or_else(|| std::path::Path::new(".")))
            .map_err(|error| std::io::Error::other(format!(
                "Tool launch refused: the configuration could not be loaded. {} The operator must repair the configuration before launching the tool. The manual explains sandbox repair under \"When a file or project path is refused\".",
                error.to_string().trim())))?,
    };
    if let Some(budget) = config.get("daemon.session_memory_budget_mb")
        .and_then(|entry| entry.node.as_integer()) {
        limits.memory_mb = limits.memory_mb.min(budget.max(1) as u64);
    }
    Ok(limits)
}

fn shares_host_ipc(netns: Netns, has_tool_tree: bool, has_process_tree: bool) -> bool {
    netns != Netns::AlreadyMade && !has_tool_tree && !has_process_tree
}

#[cfg(test)]
mod host_ipc_gates {
    #[test]
    fn host_ipc_guard_follows_namespace_entry() {
        use super::{Netns, shares_host_ipc};
        for road in [Netns::Ours, Netns::OursWithProcessTree] {
            assert!(shares_host_ipc(road, false, false));
            assert!(!shares_host_ipc(road, true, false));
            assert!(!shares_host_ipc(road, false, true));
        }
        assert!(!shares_host_ipc(Netns::AlreadyMade, false, false));
    }
}

fn apply_confinement_with(
    command: &mut Command,
    confinement: Confinement,
    egress_handoff: Option<std::os::fd::RawFd>,
    door_port: u16,
    netns: Netns,
    reader: &RepositoryReaderBoundary,
) -> std::io::Result<(Option<ToolCgroup>, Option<crate::install::tools::ProjectNpmCache>)> {
    let metadata = match reader { RepositoryReaderBoundary::Metadata(metadata) => Some(metadata), _ => None };
    let compatible_inventory = matches!(reader, RepositoryReaderBoundary::CompatibleInventory);
    let git_read_only = matches!(reader, RepositoryReaderBoundary::ReadOnly);
    let read_only = confinement.evidence || git_read_only;
    super::environment::give_a_tool_its_environment(command, None)?;
    if confinement.messages_in_english {
        command.env("LC_ALL", "C");
    }
    if confinement.needs_egress_bridge() {
        let url = crate::security::bridge::proxy_url_for_port(door_port);
        for (name, value) in crate::security::bridge::proxy_env(&url) {
            command.env(name, value);
        }
    }
    let limits = limits_for_launch(command, confinement.limits)?;
    #[cfg(test)]
    LAUNCH_LIMITS.with(|observed| observed.set(Some(limits)));
    let cgroup = ToolCgroup::create(limits)?;
    let join = ToolCgroup::join_for_exec(cgroup.as_ref())?;

    let seccomp = confinement.seccomp;
    let no_new_privs = confinement.no_new_privs;
    let deny_network = confinement.deny_network;
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let local_services = no_new_privs.then(super::seccomp::local_services_confinement_filter);
    #[cfg(test)]
    let evidence_launch_probe = EVIDENCE_LAUNCH_PROBE.with(std::cell::Cell::get);
    let session_ns = if egress_handoff.is_some() && netns != Netns::AlreadyMade {
        super::netns::session_namespaces()?
    } else {
        None
    };
    let tree = match (confinement.own_tree || git_read_only) && super::spawn::Sandbox::available() {
        true => {
            let cwd = std::path::absolute(command.get_current_dir().ok_or_else(|| {
                std::io::Error::other("a tool that runs in its own tree needs a working directory. The calling session must set the tool command's project working directory before launching the tool. The manual explains sandbox repair under \"When a file or project path is refused\".")
            })?)?;
            let scratch = super::netns::session_scratch()?;
            command.env("TMPDIR", if read_only { "/run/resolute-tmp" } else { "/tmp" });
            let new_user = egress_handoff.is_none() || netns == Netns::AlreadyMade;
            let mut declared = DECLARED.with(|held| held.borrow().clone());
            declared.extend(crate::install::tools::mounts()?);
            let operator_memory = OPERATOR_MEMORY.with(|held| held.borrow().clone());
            Some(super::spawn::ToolTree::prepared_for_with_environment(&cwd, &scratch, new_user, &declared, operator_memory.as_ref(), super::spawn::ToolLaunch {
                read_only,
                protect_git_automation: confinement.protect_git_automation,
                environment: command.get_envs().filter_map(|(name, value)| value.map(|value| (name.to_os_string(), value.to_os_string()))).collect(),
            })?)
        }
        false => None,
    };
    #[cfg(test)]
    let namespace_only = NAMESPACE_ONLY.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let namespace_only = false;
    let landlock = if !compatible_inventory && !namespace_only && no_new_privs && (metadata.is_some() || read_only || !super::spawn::Sandbox::available()) {
        let cwd = match command.get_current_dir() {
            Some(cwd) => std::path::absolute(cwd)?,
            None => std::env::current_dir()?,
        };
        let scratch = super::netns::session_scratch()?;
        std::fs::create_dir_all(scratch.join("tmp"))?;
        std::fs::create_dir_all(scratch.join("home"))?;
        if tree.is_none() {
            command.env("HOME", scratch.join("home"));
            let environment = command.get_envs().filter_map(|(name, value)| value.map(|value| (name.to_os_string(), value.to_os_string())));
            let names = super::netns::parallel_home_names(&scratch.join("home"), environment)?;
            super::netns::reset_parallel_home(&scratch, &names)?;
        }
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        if tree.is_none() { command.env("TMPDIR", scratch.join("tmp")); }
        let mut declared = DECLARED.with(|held| held.borrow().clone());
        declared.extend(crate::install::tools::mounts()?);
        declared.extend(parallel_profile_grants()?);
        let operator_memory = OPERATOR_MEMORY.with(|held| held.borrow().clone());
        let prepared = if read_only {
            super::landlock::Prepared::for_evidence(&cwd, &scratch, &declared, confinement.needs_egress_bridge() || confinement.deny_network)?
        } else { match operator_memory.as_ref().map(|mount| mount.source.as_path()) {
            Some(memory) => super::landlock::Prepared::for_tool_with_operator_memory(&cwd, &scratch, &declared, Some(memory))?,
            None => super::landlock::Prepared::for_tool(&cwd, &scratch, &declared)?,
        } };
        #[cfg(test)]
        let prepared = if metadata.is_some() && REPOSITORY_METADATA_UNAVAILABLE.with(std::cell::Cell::get) { None } else { prepared };
        if let Some(metadata) = metadata {
            metadata.verify_selected_repository_identity()?;
            let held = prepared.as_ref().ok_or_else(|| std::io::Error::other("The repository metadata reader requires Landlock ABI 3. The operator must enable Landlock on a supported kernel and retry."))?;
            held.grant_repository_metadata_read(&metadata.opened)?;
        }
        if confinement.needs_egress_bridge() && super::landlock::abi() >= 4
            && let Some(held) = &prepared { held.grant_bridge_port(door_port)?; }
        if confinement.evidence && prepared.is_none() && !super::spawn::Sandbox::available() {
            return Err(std::io::Error::other("The Evidence boundary is unavailable. The operator must repair isolation or review and approve a fresh call."));
        }
        prepared
    } else {
        None
    };
    if git_read_only && tree.is_none() && landlock.is_none() {
        return Err(std::io::Error::other("The native Git read-only boundary is unavailable. The operator must enable Landlock ABI 3 or repair the namespace sandbox before retrying."));
    }
    if git_read_only && landlock.is_none() {
        // SAFETY: the maximum unsigned descriptor is outside the valid descriptor range, so this probes support without changing a live descriptor.
        if unsafe { libc::syscall(libc::SYS_close_range, u32::MAX, u32::MAX, 4u32) } != 0 {
            return Err(std::io::Error::other("The native Git descriptor boundary is unavailable. The operator must enable close_range with close-on-exec support on a supported kernel before retrying."));
        }
    }
    let cache = crate::install::tools::environment(command, tree.is_some() || landlock.is_some())?;
    let process_tree = (netns == Netns::OursWithProcessTree && no_new_privs && super::spawn::Sandbox::available())
        .then(|| super::spawn::ProcessTree::prepared(egress_handoff.is_none())).transpose()?;
    let deny_host_ipc = shares_host_ipc(netns, tree.is_some(), process_tree.is_some());
    let filter = if seccomp {
        Some(super::seccomp::filter_for(super::seccomp::Options { deny_network, deny_subprocess: confinement.deny_subprocess, deny_host_ipc }))
    } else if no_new_privs && deny_network {
        Some(super::seccomp::network_confinement_filter())
    } else {
        None
    };
    let host_ipc = (no_new_privs && !seccomp && deny_host_ipc).then(super::seccomp::host_ipc_confinement_filter);
    // SAFETY: registers a `pre_exec` closure. It runs between fork and exec: it
    // writes to an already-open descriptor, may enter a mount tree prepared
    // before the fork, makes two prctl calls, two setrlimit calls and installs a
    // BPF program - all syscalls, no allocation, no locks.
    unsafe {
        command.pre_exec(move || {
            if let Some(file) = &join {
                use std::os::fd::AsRawFd;
                let bytes = b"0\n";
                let wrote = libc::write(
                    file.as_raw_fd(),
                    bytes.as_ptr() as *const libc::c_void,
                    bytes.len(),
                );
                if wrote != bytes.len() as isize {
                    return Err(std::io::Error::last_os_error());
                }
            }

            if let Some(handoff) = egress_handoff {
                match (netns, session_ns) {
                    (Netns::AlreadyMade, _) => {
                        super::netns::bind_here_and_hand_back(handoff, door_port)?
                    }
                    (_, Some((user_ns, net_ns))) => {
                        super::netns::join_and_hand_back(handoff, user_ns, net_ns, door_port)?
                    }
                    (_, None) => super::netns::isolate_and_hand_back(handoff, uid, gid, door_port)?,
                }
            }

            if let Some(process_tree) = &process_tree { process_tree.enter_here()?; }

            if let Some(tree) = &tree {
                tree.enter_here()?;
            }

            if let Some(filter) = &local_services { filter.install_here()?; }
            if let Some(filter) = &host_ipc { filter.install_here()?; }
            if let Some(held) = &landlock {
                if read_only { held.install_for_automatic_child()?; }
                else { held.install_landlock_here()?; }
            }
            if git_read_only && landlock.is_none() && libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }

            if netns != Netns::AlreadyMade && (tree.is_some() || process_tree.is_some() || egress_handoff.is_some()) {
                super::spawn::retain_capabilities_for_exec()?;
            }
            super::apply_rlimits(&limits)?;

            if no_new_privs || seccomp {
                super::set_no_new_privs()?;
            }

            if let Some(filter) = &filter {
                filter.install_here()?;
            }
            #[cfg(test)]
            if evidence_launch_probe {
                if libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) != 1 || !super::seccomp::filter_installed() {
                    return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
                }
                let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                if socket >= 0 {
                    libc::close(socket);
                    return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
                }
                if *libc::__errno_location() != libc::EPERM { return Err(std::io::Error::from_raw_os_error(libc::EINVAL)); }
            }
            Ok(())
        });
    }
    Ok((cgroup, cache))
}

pub fn proxied(
    program: &str,
    args: &[&str],
    cwd: &std::path::Path,
    wall_time_secs: u64,
) -> std::io::Result<Completed> {
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    if program == "docker" && args.first() == Some(&"build") {
        command.env("DOCKER_BUILDKIT", "0");
    }
    super::environment::give_a_tool_its_environment(&mut command, None)?;
    let child = super::kill::spawn_owned(&mut command)?;
    collect(child, None, wall_time_secs, None)
}

pub fn bounded(
    command: Command,
    wall_time: Duration,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    let posture = command
        .get_current_dir()
        .map(Posture::for_cwd)
        .unwrap_or_default();
    bounded_under(command, wall_time, posture, egress)
}

pub fn bounded_under(
    command: Command,
    wall_time: Duration,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    bounded_with(command, wall_time, Confinement::standard().in_its_own_tree().for_posture(posture), egress, None)
}

pub fn bounded_in_its_own_tree(
    command: Command,
    wall_time: Duration,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    let confinement = Confinement::standard().in_its_own_tree().for_posture(posture);
    bounded_with(command, wall_time, confinement, egress, None)
}

pub(crate) fn bounded_in_its_own_tree_automatic(
    mut command: Command,
    cwd: &std::path::Path,
    wall_time: Duration,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    let declared = DECLARED.with(|held| held.borrow().clone());
    let boundary = automatic_bash_boundary(cwd, &declared)?;
    let scratch = super::netns::session_scratch()?;
    std::fs::create_dir_all(scratch.join("tmp"))?;
    std::fs::create_dir_all(scratch.join("home"))?;
    command
        .env("HOME", scratch.join("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("TMPDIR", scratch.join("tmp"));
    let confinement = Confinement::standard().in_its_own_tree().for_posture(posture);
    bounded_with_boundary(command, wall_time, confinement, egress, None, Some(boundary))
}

pub(crate) fn automatic_boundary_of_this_call(cwd: &std::path::Path) -> std::io::Result<super::landlock::Prepared> {
    let declared = DECLARED.with(|held| held.borrow().clone());
    automatic_bash_boundary(cwd, &declared)
}

pub(crate) fn bounded_in_its_own_tree_under_automatic(
    command: Command,
    boundary: super::landlock::Prepared,
    wall_time: Duration,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    bounded_with_boundary(command, wall_time, Confinement::standard().in_its_own_tree().for_posture(posture), egress, None, Some(boundary))
}

#[cfg(test)]
thread_local! { static REPOSITORY_METADATA_UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
pub(crate) struct RepositoryMetadataUnavailable(bool);

#[cfg(test)]
pub(crate) fn repository_metadata_unavailable_scoped() -> RepositoryMetadataUnavailable {
    RepositoryMetadataUnavailable(REPOSITORY_METADATA_UNAVAILABLE.with(|held| held.replace(true)))
}

#[cfg(test)]
impl Drop for RepositoryMetadataUnavailable {
    fn drop(&mut self) { REPOSITORY_METADATA_UNAVAILABLE.with(|held| held.set(self.0)); }
}

enum RepositoryReaderBoundary {
    Standard,
    Metadata(RepositoryMetadataRead),
    CompatibleInventory,
    ReadOnly,
}

pub(crate) struct RepositoryMetadataRead {
    path: std::path::PathBuf,
    opened: std::fs::File,
}

impl RepositoryMetadataRead {
    pub(crate) fn selected(path: &std::path::Path) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(why) = super::protected::protected_place(path) {
            return Err(std::io::Error::other(why));
        }
        let opened = std::fs::OpenOptions::new().read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)
            .map_err(|why| std::io::Error::other(format!("The selected repository metadata at {} could not be held: {why}. The operator must restore a stable readable metadata directory and retry preparation.", path.display())))?;
        let selected = Self { path: path.to_path_buf(), opened };
        selected.verify_selected_repository_identity()?;
        Ok(selected)
    }

    fn verify_selected_repository_identity(&self) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let refused = |why| std::io::Error::other(format!("The selected repository metadata at {} could not be verified: {why}. The operator must restore a stable readable metadata directory and retry preparation.", self.path.display()));
        let held = self.opened.metadata().map_err(&refused)?;
        let current = std::fs::symlink_metadata(&self.path).map_err(&refused)?;
        if !current.is_dir() || (held.dev(), held.ino()) != (current.dev(), current.ino()) || self.path.canonicalize().map_err(&refused)? != self.path {
            return Err(refused(std::io::Error::from_raw_os_error(libc::ESTALE)));
        }
        Ok(())
    }
}

pub(crate) fn bounded_repository_config_read(
    mut command: Command,
    metadata: RepositoryMetadataRead,
) -> std::io::Result<Completed> {
    super::git_read::bind_read_configuration(&mut command);
    let confinement = super::git_read::without_read_helpers(Confinement::standard().without_isolation());
    bounded_with_metadata(command, Duration::from_secs(5), confinement, &crate::security::egress::Allowlist::nothing(), None, None, RepositoryReaderBoundary::Metadata(metadata))
}

pub(crate) fn bounded_repository_config_inventory_compatible(mut command: Command) -> std::io::Result<Completed> {
    super::git_read::bind_read_configuration(&mut command);
    let confinement = super::git_read::without_read_helpers(Confinement::standard().without_isolation());
    bounded_with_metadata(command, Duration::from_secs(5), confinement, &crate::security::egress::Allowlist::nothing(), None, None, RepositoryReaderBoundary::CompatibleInventory)
}

pub(crate) fn bounded_git_read(
    command: Command,
    wall_time: Duration,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    bounded_git_read_under(command, wall_time, Confinement::standard().in_its_own_tree().for_posture(posture), egress)
}

pub(crate) fn bounded_git_read_under(
    mut command: Command,
    wall_time: Duration,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    super::git_read::bind_read_configuration(&mut command);
    bounded_with_metadata(command, wall_time, super::git_read::without_read_helpers(confinement), egress, None, None, RepositoryReaderBoundary::ReadOnly)
}

pub(crate) fn bounded_git_read_under_automatic(
    mut command: Command,
    cwd: &std::path::Path,
    wall_time: Duration,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    let declared = DECLARED.with(|held| held.borrow().clone());
    let boundary = ReaderLaunchBoundary::Automatic { cwd: cwd.to_path_buf(), declared };
    super::git_read::bind_read_configuration(&mut command);
    bounded_with_metadata(command, wall_time, super::git_read::without_read_helpers(confinement), egress, None, Some(boundary), RepositoryReaderBoundary::ReadOnly)
}

pub fn bounded_notifying(
    command: Command,
    wall_time: Duration,
    notice_after: Duration,
    egress: &crate::security::egress::Allowlist,
) -> std::io::Result<Completed> {
    if !wall_time.is_zero() {
        return bounded(command, wall_time, egress);
    }
    let posture = command.get_current_dir().map(Posture::for_cwd).unwrap_or_default();
    bounded_with(command, wall_time, Confinement::standard().in_its_own_tree().for_posture(posture), egress, Some(notice_after))
}

fn bounded_with(
    command: Command,
    wall_time: Duration,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
    notice_after: Option<Duration>,
) -> std::io::Result<Completed> {
    bounded_with_boundary(command, wall_time, confinement, egress, notice_after, None)
}

fn bounded_with_boundary(
    command: Command,
    wall_time: Duration,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
    notice_after: Option<Duration>,
    boundary: Option<super::landlock::Prepared>,
) -> std::io::Result<Completed> {

    bounded_with_metadata(command, wall_time, confinement, egress, notice_after, boundary.map(ReaderLaunchBoundary::Prepared), RepositoryReaderBoundary::Standard)
}

fn bounded_with_metadata(
    mut command: Command,
    wall_time: Duration,
    confinement: Confinement,
    egress: &crate::security::egress::Allowlist,
    notice_after: Option<Duration>,
    boundary: Option<ReaderLaunchBoundary>,
    reader: RepositoryReaderBoundary,
) -> std::io::Result<Completed> {
    let _scratch = (confinement.evidence || matches!(reader, RepositoryReaderBoundary::ReadOnly)).then(super::netns::fresh_evidence_scratch).transpose()?;
    let boundary = match boundary {
        Some(ReaderLaunchBoundary::Prepared(boundary)) => Some(boundary),
        Some(ReaderLaunchBoundary::Automatic { cwd, declared }) => Some(automatic_git_read_boundary(&cwd, &declared)?),
        None => None,
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let handoff = open_egress_channel(&mut command, confinement)?;
    let (cgroup, _cache) = apply_confinement_with(
        &mut command,
        confinement,
        handoff_fd(&handoff),
        door_port(&handoff),
        Netns::Ours,
        &reader,
    ).map_err(|err| spawn_failure(err, &handoff))?;
    if let Some(boundary) = boundary {
        // SAFETY: the owned file-only ruleset is installed by the child before its existing prepared command executes.
        unsafe { command.pre_exec(move || boundary.install_for_automatic_child()); }
    }
    let mut child = super::kill::spawn_owned(&mut command)
        .map_err(|err| spawn_failure(err, &handoff))?;
    let _door = adopt_door(handoff, egress, &mut child, cgroup.as_ref())?;

    with_evidence_tmp_notice(collect(child, cgroup, wall_time.as_secs(), notice_after), confinement)
}

fn collect(
    mut child: std::process::Child,
    cgroup: Option<ToolCgroup>,
    wall_time_secs: u64,
    notice_after: Option<Duration>,
) -> std::io::Result<Completed> {
    let stdout_buffer = Shared::default();
    let stderr_buffer = Shared::default();
    let stdout_reader = spawn_reader(child.stdout.take(), Shared::clone(&stdout_buffer));
    let stderr_reader = spawn_reader(child.stderr.take(), Shared::clone(&stderr_buffer));

    let pid = child.id();
    let identity = super::kill::process_identity(pid);
    let registered = super::kill::registered_child_scoped(pid);

    let started = Instant::now();
    let own_deadline = (wall_time_secs > 0)
        .then(|| started.checked_add(Duration::from_secs(wall_time_secs)))
        .flatten();
    let turn_deadline = super::kill::turn_deadline_of_this_thread().filter(|turn| own_deadline.is_none_or(|own| *turn < own));
    let deadline = turn_deadline.or(own_deadline);
    let mut notified = false;
    let mut timed_out = false;
    let status = loop {
        if !notified && notice_after.is_some_and(|after| started.elapsed() >= after) {
            crate::output::tell_whoever_acted(&format!("This has taken more than {} s; it is still running.", notice_after.unwrap().as_secs()));
            notified = true;
        }
        if super::kill::this_thread_is_told_to_stop() {
            super::kill::kill_what_a_tool_started(&identity);
            kill(&identity, cgroup.as_ref());
            break child.wait()?;
        }
        if has_exited(pid) {
            kill(&identity, cgroup.as_ref());
            break child.wait()?;
        }
        match child.try_wait()? {
            Some(status) => break status,
            None if deadline.is_some_and(|deadline| Instant::now() >= deadline) => {
                timed_out = true;
                super::kill::kill_what_a_tool_started(&identity);
                kill(&identity, cgroup.as_ref());
                break child.wait()?;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    drop(registered);

    let stdout = take_output(stdout_reader, &stdout_buffer);
    let stderr = take_output(stderr_reader, &stderr_buffer);

    let breach = cgroup.as_ref().and_then(ToolCgroup::breach);
    #[cfg(test)]
    let breach = INJECTED_BREACH.with(|held| held.borrow_mut().take()).or(breach);
    let throttled_us = cgroup.as_ref().map(ToolCgroup::throttled_us).unwrap_or(0);

    let completed = Completed {
        stdout,
        stderr,
        exit_code: status.code(),
        signal: std::os::unix::process::ExitStatusExt::signal(&status),
        timed_out,
        turn_ran_out: timed_out && turn_deadline.is_some(),
        breach,
        throttled_us,
    };
    Ok(completed)
}

type Shared = std::sync::Arc<std::sync::Mutex<Kept>>;

pub const OUTPUT_KEPT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub struct Kept {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: u64,
}

impl Kept {
    fn take(&mut self, mut bytes: &[u8]) {
        let half = OUTPUT_KEPT_BYTES / 2;
        let room = half.saturating_sub(self.head.len());
        let into_head = room.min(bytes.len());
        self.head.extend_from_slice(&bytes[..into_head]);
        bytes = &bytes[into_head..];
        self.tail.extend(bytes);
        let over = self.tail.len().saturating_sub(half);
        if over > 0 {
            self.tail.drain(..over);
            self.dropped += over as u64;
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = self.head.clone();
        if self.dropped > 0 {
            out.extend_from_slice(
                format!(
                    "\n[{} bytes in the middle of this output were not kept: only the first and last {} MiB of a command's output are held]\n",
                    self.dropped,
                    OUTPUT_KEPT_BYTES / 2 / (1024 * 1024)
                )
                .as_bytes(),
            );
        }
        out.extend(self.tail.iter());
        out
    }
}

const READER_GRACE: Duration = Duration::from_millis(500);

fn spawn_reader(
    pipe: Option<impl Read + Send + 'static>,
    into: Shared,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut pipe) = pipe else { return };
        let mut chunk = [0u8; 8192];
        while let Ok(read) = pipe.read(&mut chunk) {
            if read == 0 {
                return;
            }
            if let Ok(mut buffer) = into.lock() {
                buffer.take(&chunk[..read]);
            }
        }
    })
}

fn take_output(reader: std::thread::JoinHandle<()>, buffer: &Shared) -> Vec<u8> {
    let deadline = Instant::now() + READER_GRACE;
    while !reader.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    if reader.is_finished() {
        let _ = reader.join();
    }
    buffer.lock().map(|b| b.bytes()).unwrap_or_default()
}

fn has_exited(pid: u32) -> bool {
    // SAFETY: waitid with WNOWAIT only reports on our own child and leaves it unreaped,
    // so its pid, and the group it leads, cannot be reused while the rest is ended; the
    // siginfo is zeroed first, so si_pid reads zero when nothing has changed.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) == 0
            && info.si_pid() != 0
    }
}

fn kill(tool: &super::kill::Tool, cgroup: Option<&ToolCgroup>) {
    if let Some(cgroup) = cgroup {
        cgroup.kill();
    }
    super::kill::kill_tool(tool);
}

#[cfg(test)]
mod tests {
    fn door_gate_uses_its_own_process(gate: &str) -> bool {
        const CHILD: &str = "RESOLUTE_DOOR_RESERVATION_CHILD";
        if std::env::var(CHILD).ok().as_deref() == Some(gate) { return false; }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", gate, "--nocapture"]).env(CHILD, gate).output().unwrap();
        eprintln!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "the exact door reservation child failed");
        assert!(String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed; 0 failed; 0 ignored;"), "the child did not measure exactly its door reservation gate");
        true
    }

    #[test]
    fn door_reservation_survives_an_escaped_keepalive() {
        if door_gate_uses_its_own_process("sandbox::run::tests::door_reservation_survives_an_escaped_keepalive") { return; }
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        use std::io::{Read, Write};
        struct Child(std::process::Child);
        impl Drop for Child { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
        let namespace = -(std::process::id() as libc::pid_t);
        let mut busy = Vec::new();
        let (port, listener) = loop {
            let port = crate::sandbox::netns::reserve_door_port(namespace).unwrap();
            match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port.port())) {
                Ok(listener) => break (port, listener),
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => busy.push(port),
                Err(error) => panic!("the operator must restore loopback sockets before retrying: {error}"),
            }
        };
        let address = listener.local_addr().unwrap();
        let (read, write) = crate::security::door_server::pipe().unwrap();
        let descriptor = write.as_raw_fd();
        let mut command = std::process::Command::new("/usr/bin/setsid");
        command.args(["/bin/sleep", "30"]).env_clear();
        // SAFETY: the owned pipe descriptor is valid in the child and fcntl is async-signal-safe.
        unsafe { command.pre_exec(move || crate::security::door_server::keep_across_exec(descriptor)); }
        let mut child = Child(command.spawn().unwrap());
        drop(write);
        while let Some(port) = crate::sandbox::netns::reserve_door_port(namespace) { busy.push(port); }
        assert!(crate::sandbox::netns::reserve_door_port(namespace).is_none());
        let handoff = Some(super::Egress { channel: crate::sandbox::netns::handoff_channel().unwrap(), port, listener: Some(listener) });
        let (adopted, completion) = crate::security::door_server::with_completion_probe(|| crate::security::door_server::with_test_executable(|| super::adopt_long_lived_door(handoff, &crate::security::egress::Allowlist::nothing(), &mut child.0, None, Some(read))));
        let token = adopted.unwrap().unwrap();
        assert!(child.0.try_wait().unwrap().is_none(), "the escaped keepalive control exited before token release");
        drop(token);
        let early_reservation = door_reservation_for(namespace, address.port());
        let mut client = std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_secs(2)).unwrap();
        client.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        client.write_all(b"CONNECT blocked.invalid:443 HTTP/1.1\r\nHost: blocked.invalid:443\r\n\r\n").unwrap();
        let mut response = [0u8; 256];
        let received = client.read(&mut response).unwrap();
        let listening = response[..received].starts_with(b"HTTP/");
        let retained = early_reservation.is_none();
        drop(client);
        let _ = child.0.kill();
        let _ = child.0.wait();
        drop(early_reservation);
        drop(returned_door_reservation(namespace, address, &completion));
        assert!(listening, "the real loopback door did not answer its client control");
        assert!(retained, "the reservation was reusable while the escaped-child door still answered a client");
        eprintln!("measured env-cleared setsid keepalive, pool exhaustion, actual loopback response and listener exit");
    }

    fn reserved_door_listener(namespace: libc::pid_t) -> (crate::sandbox::netns::DoorPort, std::net::TcpListener, Vec<crate::sandbox::netns::DoorPort>) {
        let mut busy = Vec::new();
        loop {
            let port = crate::sandbox::netns::reserve_door_port(namespace).expect("the operator must free the loopback door range before retrying this gate");
            match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port.port())) {
                Ok(listener) => return (port, listener, busy),
                Err(why) if why.kind() == std::io::ErrorKind::AddrInUse => busy.push(port),
                Err(why) => panic!("the operator must restore loopback sockets before retrying: {why}"),
            }
        }
    }

    fn door_reservation_for(namespace: libc::pid_t, wanted: u16) -> Option<crate::sandbox::netns::DoorPort> {
        let mut other = Vec::new();
        for _ in 0..2 {
            while let Some(port) = crate::sandbox::netns::reserve_door_port(namespace) {
                if port.port() == wanted { return Some(port); }
                other.push(port);
            }
        }
        None
    }

    fn returned_door_reservation(namespace: libc::pid_t, address: std::net::SocketAddr, completion: &std::sync::atomic::AtomicBool) -> crate::sandbox::netns::DoorPort {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let port = loop {
            if let Some(port) = door_reservation_for(namespace, address.port()) { break port; }
            assert!(std::time::Instant::now() < deadline, "the reservation stayed held after its ordinary writer ended");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(port.port(), address.port());
        assert!(completion.load(std::sync::atomic::Ordering::Acquire), "the reservation returned before its actual serving process closed the completion descriptor");
        port
    }

    struct DoorControlChild(std::process::Child);
    impl Drop for DoorControlChild {
        fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
    }

    #[test]
    fn door_reservation_reuse_exceeds_the_pool_size() {
        if door_gate_uses_its_own_process("sandbox::run::tests::door_reservation_reuse_exceeds_the_pool_size") { return; }
        let started = std::time::Instant::now();
        let namespace = -(std::process::id() as libc::pid_t) - 1;
        let mut census = Vec::new();
        while let Some(port) = crate::sandbox::netns::reserve_door_port(namespace) { census.push(port); }
        let count = census.len();
        assert!(count > 0);
        assert_eq!(count, 100, "the fresh process did not measure the complete door reservation pool");
        drop(census);
        let mut completed = Vec::new();
        crate::security::door_server::with_test_executable(|| {
            for _ in 0..=count {
                let (port, listener, mut busy) = reserved_door_listener(namespace);
                let address = listener.local_addr().unwrap();
                while let Some(port) = crate::sandbox::netns::reserve_door_port(namespace) { busy.push(port); }
                let (read, write) = crate::security::door_server::pipe().unwrap();
                let mut child = DoorControlChild(std::process::Command::new("/bin/true").spawn().unwrap());
                let handoff = Some(super::Egress { channel: crate::sandbox::netns::handoff_channel().unwrap(), port, listener: Some(listener) });
                let (adopted, completion) = crate::security::door_server::with_completion_probe(|| super::adopt_long_lived_door(handoff, &crate::security::egress::Allowlist::nothing(), &mut child.0, None, Some(read)));
                let token = adopted.unwrap().unwrap();
                assert!(child.0.wait().unwrap().success());
                assert!(door_reservation_for(namespace, address.port()).is_none(), "a still-live door released its reservation before its writer ended");
                drop(write);
                drop(returned_door_reservation(namespace, address, &completion));
                completed.push(token);
                drop(busy);
            }
        });
        assert_eq!(completed.len(), count + 1);
        eprintln!("measured {} completed doors with retained job tokens, more than the pool size {count}, in {:?}", completed.len(), started.elapsed());
    }

    #[test]
    fn door_reservation_survives_readiness_failure_until_actual_exit() {
        if door_gate_uses_its_own_process("sandbox::run::tests::door_reservation_survives_readiness_failure_until_actual_exit") { return; }
        use std::io::{Read, Write};
        use std::os::unix::fs::PermissionsExt;
        let scratch = crate::storage::scratch::root();
        if crate::sandbox::disk::free_bytes_near(&scratch).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("door readiness fixture", Some("the fixture disk is below the test write floor; the operator frees space before measuring"), "this filtered library gate after the operator frees fixture space");
            return;
        }
        struct Directory(std::path::PathBuf);
        impl Drop for Directory { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let directory = Directory(scratch.join(format!("door-readiness-{}", crate::session::live::new_id())));
        std::fs::create_dir_all(&directory.0).unwrap();
        let executable = crate::security::door_server::built_test_executable().expect("the operator must build --bin resolute before measuring the door process");
        let wrapper = directory.0.join("without-readiness");
        std::fs::write(&wrapper, format!("#!/bin/sh\nexec 5>&-\nexec {:?} \"$@\"\n", executable.display().to_string())).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
        let namespace = -(std::process::id() as libc::pid_t) - 2;
        let (port, listener, mut busy) = reserved_door_listener(namespace);
        let address = listener.local_addr().unwrap();
        while let Some(port) = crate::sandbox::netns::reserve_door_port(namespace) { busy.push(port); }
        let (read, write) = crate::security::door_server::pipe().unwrap();
        let (failed, completion) = crate::security::door_server::with_completion_probe(|| crate::security::door_server::with_executable(&wrapper, || crate::security::door_server::start(listener, &crate::security::egress::Allowlist::nothing(), read, port)));
        assert!(failed.is_err(), "the control unexpectedly accepted a closed readiness pipe");
        let retained = door_reservation_for(namespace, address.port()).is_none();
        let mut client = std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_secs(2)).unwrap();
        client.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        client.write_all(b"CONNECT blocked.invalid:443 HTTP/1.1\r\nHost: blocked.invalid:443\r\n\r\n").unwrap();
        let mut response = [0u8; 256];
        let received = client.read(&mut response).unwrap();
        let listening = response[..received].starts_with(b"HTTP/");
        drop(client);
        drop(write);
        drop(returned_door_reservation(namespace, address, &completion));
        assert!(listening, "the readiness-failure control never reached a real serving door");
        assert!(retained, "a readiness error released the port while its real server still answered");
        eprintln!("measured actual serving door after readiness failure, retained reservation, and release after real process exit");
    }

    #[test]
    fn private_door_initialization_failure_stops_the_waiting_child() {
        struct PendingChild(std::process::Child);
        impl Drop for PendingChild {
            fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
        }
        for unavailable in [true, false] {
            let mut busy = Vec::new();
            let (port, listener) = loop {
                let port = crate::sandbox::netns::reserve_door_port(std::process::id() as libc::pid_t).unwrap();
                match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port.port())) {
                    Ok(listener) => break (port, listener),
                    Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => busy.push(port),
                    Err(error) => panic!("the operator must restore loopback sockets before retrying: {error}"),
                }
            };
            let handoff = Some(super::Egress { channel: crate::sandbox::netns::handoff_channel().unwrap(), port, listener: Some(listener) });
            let mut child = PendingChild(Command::new("/bin/sleep").arg("30").process_group(0).spawn().unwrap());
            assert!(child.0.try_wait().unwrap().is_none(), "the waiting-child control exited before adoption");
            let result = if unavailable {
                crate::security::bridge::without_namespace_identity(|| super::adopt_door(handoff, &crate::security::egress::Allowlist::default(), &mut child.0, None))
            } else {
                super::adopt_door(handoff, &crate::security::egress::Allowlist::default(), &mut child.0, None)
            };
            let stopped = child.0.try_wait().unwrap().is_some();
            if unavailable {
                assert!(stopped, "private-door initialization failed but its waiting child remained alive");
                let error = result.err().expect("unavailable private admission was accepted as an absent door").to_string();
                assert!(error.contains("Tool launch is refused") && error.contains("operator"), "private-door refusal lost its repair: {error}");
            } else {
                assert!(result.unwrap().is_some() && !stopped, "ordinary private-door initialization stopped the useful child or lost its door");
            }
            eprintln!("measured private-door child cleanup unavailable={unavailable}, stopped={stopped}");
        }
    }

    #[test]
    fn a_launch_without_a_session_refuses_configuration_that_does_not_load() {
        assert!(crate::config::held::held_now().is_none());
        let root = crate::storage::scratch::root().join(format!(
            "launch-config-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let path = root.join(".resolute/config.toml");
        std::fs::write(&path, "").unwrap();
        let control = confined("/bin/sh", &["-c", "printf control"], &root,
            Confinement::standard().without_isolation().with_wall_time(10),
            &crate::security::egress::Allowlist::default()).unwrap();
        assert_eq!(control.exit_code, Some(0));
        assert_eq!(control.stdout, b"control");
        std::fs::write(&path, "[broken\n").unwrap();
        let load_error = crate::config::held::for_the_session(&root).unwrap_err().to_string();
        let result = confined("/bin/sh", &["-c", "printf launched"], &root,
            Confinement::standard().without_isolation().with_wall_time(10),
            &crate::security::egress::Allowlist::default());
        std::fs::remove_dir_all(&root).unwrap();
        let error = result.err().expect("a launch silently ignored a configuration that does not load");
        let said = error.to_string();
        assert!(said.contains("Tool launch refused: the configuration could not be loaded")
            && said.contains(load_error.trim())
            && said.contains("The operator must repair the configuration before launching the tool"), "{said}");
    }

    #[test]
    fn every_confined_launch_obeys_the_held_session_memory_budget() {
        let cwd = std::env::current_dir().unwrap();
        let config = crate::config::from_str_for_test("[daemon]\nsession_memory_budget_mb = 64\n");
        let _held = crate::config::held::hold_for_this_session(&cwd, config);
        let confinement = Confinement::standard().without_isolation().with_wall_time(10);
        let egress = crate::security::egress::Allowlist::default();
        let completed = confined("/bin/sh", &["-c", "printf control"], &cwd, confinement, &egress).unwrap();
        assert_eq!(completed.stdout, b"control");
        assert_eq!(LAUNCH_LIMITS.with(|observed| observed.take()).unwrap().memory_mb, 64);
        for background in [false, true] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 0"]).current_dir(&cwd);
            let (mut child, cgroup) = if background {
                let (child, cgroup, _door) = spawn_long_lived(&mut command, confinement, &egress).unwrap();
                (child, cgroup)
            } else {
                let (child, cgroup, _door) = spawn_confined_child(&mut command, confinement, &egress, false).unwrap();
                (child, cgroup)
            };
            let registration = super::super::kill::registered_child_scoped(child.id());
            assert!(child.wait().unwrap().success());
            drop(registration);
            drop(cgroup);
            assert_eq!(LAUNCH_LIMITS.with(|observed| observed.take()).unwrap().memory_mb, 64,
                "the shared launcher ignored the held session budget (background={background})");
        }
        let mut command = Command::new("/bin/sh");
        command.current_dir("/plugin/package");
        let limits = limits_for_launch(&command, super::super::policy::DEFAULT_LIMITS).unwrap();
        assert_eq!(limits.memory_mb, 64, "the plugin's working directory bypassed the held budget");
        assert_eq!(limits.max_processes, super::super::policy::DEFAULT_LIMITS.max_processes);
        let smaller = limits_for_launch(&command, ResourceLimits { memory_mb: 32, ..limits }).unwrap();
        assert_eq!(smaller.memory_mb, 32, "the session budget raised a stricter tool limit");
    }

    #[test]
    fn a_launch_refusal_that_already_names_its_repair_is_not_decorated_twice() {
        let already = "Tool launch refused: this session has stopped. The operator must start a new session to run another tool.";
        let kept = super::spawn_failure(std::io::Error::new(std::io::ErrorKind::Interrupted, already), &None);
        assert_eq!(kept.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(kept.to_string(), already, "a refusal that named its reader and repair was decorated again");
        let raw = super::spawn_failure(std::io::Error::from_raw_os_error(libc::EPERM), &None);
        assert_eq!(raw.kind(), std::io::ErrorKind::PermissionDenied);
        let said = raw.to_string();
        assert!(said.starts_with("Tool launch refused: "), "{said}");
        assert_eq!(said.matches("Tool launch refused").count(), 1, "{said}");
        assert!(said.contains("The operator should") && said.contains("resolute doctor"), "{said}");
    }

    #[test]
    fn the_orchestrate_runtime_cannot_receive_a_configured_credential_variable() {
        const CHILD: &str = "RESOLUTE_GATE_RUNTIME_ENV";
        if std::env::var_os(CHILD).is_none() {
            let done = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::run::tests::the_orchestrate_runtime_cannot_receive_a_configured_credential_variable", "--nocapture"])
                .env(CHILD, "1").env("RESOLUTE_GATE_RUNTIME_SECRET", "test-only-private-value")
                .env(crate::cli::mcp_cmd::TOKEN_VARIABLE, "test-only-mcp-token").output().unwrap();
            assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
            return;
        }
        let mut diagnostics = crate::config::diag::Diagnostics::default();
        let mut node = crate::config::load::parse_str(crate::config::value::Layer::User, std::path::Path::new("runtime-gate"), "[model]\napi_key = \"${RESOLUTE_GATE_RUNTIME_SECRET}\"\n", &mut diagnostics).unwrap().table;
        crate::config::secrets::resolve_env_refs(&mut node, &mut diagnostics);
        assert!(crate::config::secrets::credential_variables().iter().any(|key| key == "RESOLUTE_GATE_RUNTIME_SECRET"));
        let script = format!("printf 'secret=%s token=%s path=%s\\n' \"${{RESOLUTE_GATE_RUNTIME_SECRET-absent}}\" \"${{{}-absent}}\" \"${{PATH:+present}}\"", crate::cli::mcp_cmd::TOKEN_VARIABLE);
        let done = proxied("sh", &["-c", &script], &std::env::current_dir().unwrap(), 5).unwrap();
        assert_eq!(done.exit_code, Some(0));
        assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), "secret=absent token=absent path=present", "the container runtime inherited a daemon credential");
    }

    #[test]
    fn a_wait_error_removes_the_tool_registration_before_the_session_ends() {
        for attempt in 0..32 {
            let id = format!("wait-error-{}-{:?}-{attempt}", std::process::id(), std::thread::current().id());
            let _owner = crate::sandbox::kill::session_processes_scoped(&id);
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "exit 0"]);
            let child = crate::sandbox::kill::spawn_owned(&mut command).unwrap();
            let pid = child.id();
            let mut status = 0;
            // SAFETY: this test consumes only its own direct child's status to exercise the collect error path.
            assert_eq!(unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) }, pid as libc::pid_t);
            let result = super::collect(child, None, 1, None);
            assert!(result.is_err(), "the consumed status did not exercise a wait error");
            let remaining = crate::sandbox::kill::registered_tools().iter().filter(|(session, _)| session == &id).count();
            assert_eq!(remaining, 0, "an early wait error left a dead child registered");
        }
        eprintln!("wait_error: returned_errors=32 remaining_tools=0");
    }

    #[test]
    fn a_flood_of_output_is_held_to_its_head_and_tail_and_says_what_was_dropped() {
        let mut kept = super::Kept::default();
        let chunk = vec![b'x'; 8192];
        kept.take(b"FIRST-LINE\n");
        for _ in 0..(super::OUTPUT_KEPT_BYTES / 8192 * 3) {
            kept.take(&chunk);
        }
        kept.take(b"\nLAST-LINE");
        let held = kept.bytes();
        assert!(held.len() < super::OUTPUT_KEPT_BYTES + 4096, "the daemon held {} bytes of one command's output", held.len());
        assert!(held.starts_with(b"FIRST-LINE"));
        assert!(held.ends_with(b"LAST-LINE"));
        let text = String::from_utf8_lossy(&held);
        assert!(text.contains("were not kept"), "the drop was not said");

        let mut small = super::Kept::default();
        small.take(b"all of it");
        assert_eq!(small.bytes(), b"all of it", "the control: output under the limit is held whole");
    }

    use super::*;
    use crate::sandbox::policy::DEFAULT_LIMITS;

    #[test]
    fn a_tool_scratch_that_cannot_be_made_is_blamed_on_the_temporary_directory_not_the_program() {
        let file = crate::storage::scratch::root().join(format!("launch-scratch-base-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        let base = file.join("tmp");
        let made = crate::sandbox::spawn::scratch_made_in(&base, "session");
        std::fs::remove_file(&file).unwrap();
        let said = spawn_failure(made.expect_err("a scratch folder was made under a regular file"), &None).to_string();
        assert!(
            said.contains(&base.display().to_string()) && said.contains("TMPDIR") && said.contains("or /tmp when TMPDIR is not set"),
            "a tool launch whose scratch could not be made does not name the directory, TMPDIR and /tmp: {said}"
        );
        assert!(!said.contains("check the executable"), "a tool launch whose scratch could not be made was blamed on the program: {said}");
    }

    #[test]
    fn a_command_that_runs_out_of_time_takes_what_it_moved_out_of_its_group_with_it() {
        let marker = cwd().join(format!("left-its-group-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let duration = format!("300.{}", std::process::id());
        let mut command = Command::new("sh");
        command
            .args(["-c", &format!("setsid sleep {duration} & echo $! > {}; sleep 30", marker.display())])
            .current_dir(cwd());
        let done = bounded(command, Duration::from_secs(2), &crate::security::egress::Allowlist::default()).expect("spawn");
        let escapee = std::fs::read_to_string(&marker).unwrap_or_default().trim().to_string();
        let _ = std::fs::remove_file(&marker);
        assert!(done.timed_out, "the control: the command did not run out of time, so nothing was measured");
        assert!(!escapee.is_empty(), "the command never started the process that leaves its group");
        std::thread::sleep(Duration::from_millis(300));
        let expected = format!("sleep\0{duration}\0");
        let remaining: Vec<_> = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let identity = crate::sandbox::kill::process_identity(pid);
            let command = std::fs::read(entry.path().join("cmdline")).ok()?;
            let live = std::fs::read_to_string(entry.path().join("stat")).is_ok_and(|stat| !stat.contains(") Z "));
            (live && command == expected.as_bytes()).then_some(identity)
        }).collect();
        for identity in &remaining { crate::sandbox::kill::kill_tool(identity); }
        assert!(remaining.is_empty(), "a process the command moved out of its group with setsid outlived its timeout");
    }

    #[test]
    fn a_command_that_leaves_a_process_behind_returns_when_it_exits_and_takes_that_process_with_it() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30 & echo $!"]).current_dir(cwd());
        let started = std::time::Instant::now();
        let done = bounded(command, Duration::from_secs(60), &crate::security::egress::Allowlist::default())
            .expect("spawn");
        let waited = started.elapsed();
        let left = String::from_utf8_lossy(&done.stdout).trim().to_string();
        let running = |pid: &str| {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|stat| !stat.contains(") Z "))
        };
        let gone_by = std::time::Instant::now() + Duration::from_secs(5);
        while running(&left) && std::time::Instant::now() < gone_by {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(left.parse::<u32>().is_ok(), "the control: the command did not say what it started: {left:?}");
        assert!(
            waited < Duration::from_secs(10),
            "a command whose shell exited at once was held for {waited:?} by a process it left holding its output"
        );
        assert!(!running(&left), "the process the command left behind ({left}) outlived it");
    }

    #[test]
    fn a_breach_names_the_setting_that_raises_it_or_says_there_is_none() {
        let breached = |limit| Completed {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: None,
            signal: Some(9),
            timed_out: false,
            turn_ran_out: false,
            breach: Some(Breach { limit, limit_value: "64 MB".into(), current_value: "65 MB".into() }),
            throttled_us: 0,
        };
        let memory = breached(super::super::cgroup::Limit::Memory).confinement_note().unwrap_or_default();
        let processes = breached(super::super::cgroup::Limit::Pids).confinement_note().unwrap_or_default();
        assert!(
            memory.contains("`daemon.session_memory_budget_mb`") && !memory.contains("[limits]"),
            "a memory breach names a section that holds no memory setting: {memory}"
        );
        assert!(
            processes.contains("not a setting") && !processes.contains("[limits]"),
            "a process-count breach sends the operator to a setting that does not exist: {processes}"
        );
    }

    fn cwd() -> std::path::PathBuf {
        crate::storage::scratch::root()
    }

    #[test]
    fn a_stdio_child_keeps_the_fallback_egress_bridge() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 { break; }
                request.extend_from_slice(&chunk[..read]);
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nallowed").unwrap();
        });
        let project = crate::storage::scratch::root().join(format!("stdio-bridge-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        let allow = crate::security::egress::Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap();
        for (script, result) in [
            (format!("curl --noproxy '*' --connect-timeout 2 --max-time 3 -sf http://127.0.0.1:{port}/"), "blocked"),
            (format!("curl --connect-timeout 2 --max-time 3 -sf http://127.0.0.1:{port}/"), "allowed"),
            (format!("curl --connect-timeout 2 --max-time 3 -s http://127.0.0.2:{port}/"), "refused"),
        ] {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", &script]).current_dir(&project).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let (child, _, _door) = super::spawn_confined_child(&mut command, super::Confinement::standard(), &allow, false).unwrap();
            let done = child.wait_with_output().unwrap();
            match result {
                "allowed" => assert_eq!(done.stdout, b"allowed", "{}", String::from_utf8_lossy(&done.stderr)),
                "blocked" => assert!(!done.status.success()),
                _ => assert!(String::from_utf8_lossy(&done.stdout).contains("Refused at the egress bridge")),
            }
        }
        origin.join().unwrap();
        std::fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn a_stdio_child_cannot_bypass_fallback_filesystem_confinement() {
        let root = crate::storage::scratch::root().join(format!("landlock-stdio-{}", std::process::id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let secret = root.join("secret");
        std::fs::write(&secret, "private").unwrap();
        for (script, sandboxed, succeeds) in [
            ("echo allowed > inside; cat inside".to_string(), true, true),
            (format!("cat '{}'", secret.display()), true, false),
            (format!("cat '{}'", secret.display()), false, true),
        ] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", &script]).current_dir(&project)
                .stdout(Stdio::piped()).stderr(Stdio::piped());
            let confinement = Confinement::standard().for_posture(Posture { sandboxed, waiver: Waiver::None });
            let (child, _, _) = spawn_confined_child(&mut command, confinement, &crate::security::egress::Allowlist::nothing(), false).unwrap();
            assert_eq!(child.wait_with_output().unwrap().status.success(), succeeds);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn control_a_tool_that_exits_on_its_own_is_told_nothing_about_signals() {
        let done = confined(
            "/bin/sh",
            &["-c", "exit 3"],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(done.exit_code, Some(3));
        assert_eq!(done.signal, None, "an ordinary exit carries no signal");
        assert_eq!(done.kill_note(), None);
    }

    #[test]
    fn a_tool_ended_by_sigsys_is_told_the_cause_is_unconfirmed() {
        let done = confined(
            "/bin/sh",
            &["-c", "kill -SYS $$; sleep 5"],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(
            done.exit_code, None,
            "a signal death has no exit code — which is exactly why the signal \
             had to be carried separately"
        );
        assert!(!done.timed_out, "this was not the deadline");
        assert_eq!(done.signal, Some(libc::SIGSYS));

        let note = done.kill_note().expect("a killed tool gets a sentence");
        assert!(note.contains("SIGSYS"), "{note}");
        assert!(note.contains("seccomp filter"), "{note}");
        assert!(note.contains("not confirmed"), "{note}");
        assert!(note.contains("per-tool"), "{note}");
        assert!(done.ended_by_sigsys());
        for call in ["ptrace", "unshare", "chroot", "mount", "bpf"] {
            assert!(
                !note.contains(call),
                "the note names `{call}`, which nothing observed: {note}"
            );
        }
    }

    #[test]
    fn a_tool_resolute_stopped_is_not_blamed_on_the_host() {
        let stopped = |session: &str, by_resolute: bool| {
            let _owner = crate::sandbox::kill::session_processes_scoped(session);
            if by_resolute { crate::sandbox::kill::kill_tree(session); }
            Completed {
                stdout: Vec::new(),
                stderr: Vec::new(),
                exit_code: None,
                signal: Some(libc::SIGTERM),
                timed_out: false,
                turn_ran_out: false,
                breach: None,
                throttled_us: 0,
            }
            .kill_note()
            .expect("a killed tool gets a sentence")
        };
        let session = format!("s_stopped_here_{}", std::process::id());
        let ours = stopped(&session, true);
        assert!(ours.contains("Resolute stopped this process"), "{ours}");
        assert!(!ours.contains("OOM"), "the operator was sent looking for an OOM killer: {ours}");
        let theirs = stopped(&format!("s_never_stopped_{}", std::process::id()), false);
        assert!(theirs.contains("terminated by signal") && theirs.contains("sender and cause are unconfirmed") && !theirs.contains("Resolute stopped this process"), "a kill Resolute did not do was claimed: {theirs}");
    }

    #[test]
    fn a_tool_killed_by_some_other_signal_is_not_blamed_on_the_sandbox() {
        let done = confined(
            "/bin/sh",
            &["-c", "kill -9 $$; sleep 5"],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(done.signal, Some(libc::SIGKILL));
        let note = done.kill_note().expect("a killed tool gets a sentence");
        assert!(note.contains("signal 9"), "{note}");
        assert!(
            !note.contains("seccomp"),
            "the sandbox must not be blamed for a kill it did not do: {note}"
        );
    }

    #[test]
    fn the_deadlines_own_kill_is_not_reported_as_an_outside_one() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30"]).current_dir(cwd());
        let done = bounded(
            command,
            Duration::from_secs(1),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(done.timed_out);
        assert_eq!(
            done.signal,
            Some(libc::SIGKILL),
            "the deadline kills with SIGKILL, so the note has to be suppressed \
             by the caller rather than by there being no signal"
        );
    }

    #[test]
    fn a_bounded_command_that_hangs_is_killed_and_says_so() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30"]).current_dir(cwd());
        let done = bounded(
            command,
            Duration::from_secs(1),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(done.timed_out, "the deadline must be reported, not implied");
        assert_eq!(
            done.exit_code, None,
            "a killed process has no exit code to report"
        );
    }

    #[test]
    fn a_bounded_command_that_finishes_is_left_alone() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "echo out; echo err >&2; exit 7"])
            .current_dir(cwd());
        let done = bounded(
            command,
            Duration::from_secs(30),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(!done.timed_out);
        assert_eq!(done.exit_code, Some(7));
        assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), "out");
        assert_eq!(String::from_utf8_lossy(&done.stderr).trim(), "err");
    }

    #[test]
    fn no_tool_waits_on_a_subprocess_without_a_deadline() {
        let tools = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("tools");
        let mut offenders = Vec::new();
        let mut read = 0usize;
        let mut walk = vec![tools.clone()];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir)
                .expect("tools/ is readable")
                .flatten()
            {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("readable");
                read += 1;
                let live = crate::reachability::strip_test_blocks(&source);
                let offending_line = live
                    .lines()
                    .map(str::trim_start)
                    .filter(|line| !line.starts_with("//"))
                    .find(|line| line.contains(".output()"));
                if let Some(line) = offending_line {
                    offenders.push(format!("{}: {}", path.display(), line.trim()));
                }
            }
        }
        assert!(
            read > 10,
            "the walk read {read} files under the tools directory, so it is \
             reading nothing and would report clean over tools it never opened"
        );
        assert!(
            offenders.is_empty(),
            "these tools wait on a subprocess with no wall time — route them \
             through sandbox::run::bounded so the deadline applies: {offenders:?}"
        );
    }

    #[test]
    fn an_ordinary_command_runs_and_its_output_comes_back() {
        let done = confined(
            "/bin/sh",
            &["-c", "echo hello; echo oops >&2; exit 3"],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), "hello");
        assert_eq!(String::from_utf8_lossy(&done.stderr).trim(), "oops");
        assert_eq!(done.exit_code, Some(3));
        assert!(!done.timed_out);
        assert!(done.breach.is_none());
    }

    #[test]
    fn output_larger_than_a_pipe_buffer_does_not_deadlock() {
        let done = confined(
            "/bin/sh",
            &["-c", "yes abcdefghij | head -c 1000000"],
            &cwd(),
            Confinement::standard().with_wall_time(30),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert_eq!(done.stdout.len(), 1_000_000);
        assert_eq!(done.exit_code, Some(0));
    }

    #[test]
    fn the_wall_time_limit_is_ours_and_needs_no_coreutils() {
        let started = Instant::now();
        let done = confined(
            "/bin/sh",
            &["-c", "sleep 30"],
            &cwd(),
            Confinement::standard().with_wall_time(1),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(done.timed_out, "the deadline did not fire");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "it waited too long"
        );
        assert_eq!(done.exit_code, None, "killed by a signal, so no exit code");
    }

    #[test]
    fn a_killed_command_takes_its_disowned_children_with_it_where_there_is_a_cgroup() {
        if crate::sandbox::cgroup::delegation().is_none() {
            crate::enforcement::stood_down(
                "a killed command taking its disowned children with it",
                Some("no cgroup is delegated to this process"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            );
            return;
        }
        let marker =
            crate::storage::scratch::root().join(format!("resolute-orphan-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            "setsid sh -c 'sleep 3; echo alive > {}' & sleep 30",
            marker.display()
        );
        let done = confined(
            "/bin/sh",
            &["-c", &script],
            &cwd(),
            Confinement::standard().with_wall_time(1),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(done.timed_out);
        std::thread::sleep(Duration::from_secs(4));
        assert!(
            !marker.exists(),
            "a disowned grandchild outlived the tool that started it"
        );
        let _ = std::fs::remove_file(&marker);
    }

    #[test]
    fn a_leaked_grandchild_cannot_hold_the_call_open_past_its_deadline() {
        let started = Instant::now();
        let done = proxied(
            "/bin/sh",
            &["-c", "setsid sh -c 'sleep 45' & sleep 45"],
            &cwd(),
            1,
        )
        .expect("spawn");
        assert!(done.timed_out, "the deadline did not fire");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the call outlived its deadline by {:?}: a leaked process was \
             holding the pipes open",
            started.elapsed()
        );
    }

    #[test]
    fn a_command_that_finishes_is_not_cut_short_by_the_kill_grace() {
        let done = proxied(
            "/bin/sh",
            &["-c", "yes abcdefghij | head -c 1000000"],
            &cwd(),
            30,
        )
        .expect("spawn");
        assert!(!done.timed_out);
        assert_eq!(done.stdout.len(), 1_000_000, "output was truncated");
    }

    #[test]
    fn a_killed_tool_with_no_cgroup_takes_its_ordinary_children_with_it() {
        let marker = crate::storage::scratch::root()
            .join(format!("resolute-group-orphan-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            "sh -c 'sleep 3; echo alive > {}' & sleep 30",
            marker.display()
        );
        let done = proxied("/bin/sh", &["-c", &script], &cwd(), 1).expect("spawn");
        assert!(done.timed_out);
        std::thread::sleep(Duration::from_secs(5));
        assert!(
            !marker.exists(),
            "a child of the killed tool outlived it, so the kill reached one \
             process instead of the group"
        );
        let _ = std::fs::remove_file(&marker);
    }

    #[test]
    fn the_seccomp_filter_reaches_the_tool_and_not_just_the_wrapper() {
        let done = confined(
            "/bin/sh",
            &["-c", "unshare -U true; echo rc=$?"],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        let out = String::from_utf8_lossy(&done.stdout);
        assert!(
            !out.contains("rc=0"),
            "unshare succeeded inside the sandbox: {out}"
        );
    }

    #[test]
    fn turning_seccomp_off_is_visible_in_what_the_tool_can_do() {
        let done = confined(
            "/bin/sh",
            &["-c", "unshare --help >/dev/null 2>&1; echo ran"],
            &cwd(),
            Confinement {
                seccomp: false,
                ..Confinement::standard()
            },
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(String::from_utf8_lossy(&done.stdout).contains("ran"));
    }

    #[test]
    fn the_memory_ceiling_kills_the_tool_and_names_the_limit() {
        let delegated = crate::sandbox::cgroup::delegation().is_some_and(|d| d.controllers.memory);
        if !delegated {
            crate::enforcement::stood_down(
                "the memory ceiling kill",
                Some("no delegated memory controller is available to this process"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            );
            return;
        }
        let done = confined(
            "/bin/sh",
            &["-c", "a=x; while :; do a=\"$a$a\"; done"],
            &cwd(),
            Confinement {
                limits: ResourceLimits {
                    memory_mb: 32,
                    ..DEFAULT_LIMITS
                },
                ..Confinement::standard()
            }
            .with_wall_time(30),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        let breach = done
            .breach
            .as_ref()
            .expect("the kernel killed it and said nothing");
        assert_eq!(breach.limit, crate::sandbox::cgroup::Limit::Memory);
        assert!(breach.limit_value.contains("32MB"));
        assert!(breach.tool_error().contains("resource_limit_exceeded"));
    }

    fn throttled(us: u64) -> Completed {
        Completed {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            turn_ran_out: false,
            breach: None,
            throttled_us: us,
        }
    }

    #[test]
    fn a_materially_throttled_run_says_so_and_an_untouched_one_says_nothing() {
        assert_eq!(throttled(0).throttle_note(Duration::from_secs(10)), None);

        let note = throttled(9_000_000)
            .throttle_note(Duration::from_secs(12))
            .expect("nine seconds of twelve is not material");
        assert!(note.contains("9.0s"), "{note}");
        assert!(note.contains("CPU ceiling"), "{note}");
    }

    #[test]
    fn ordinary_scheduling_noise_is_below_the_threshold() {
        assert_eq!(
            throttled(1_000_000).throttle_note(Duration::from_secs(60)),
            None,
            "a sixtieth of a minute is not worth a line"
        );
        assert_eq!(
            throttled(40_000).throttle_note(Duration::from_millis(50)),
            None,
            "80% of a 50ms command is still 40ms"
        );
    }

    #[test]
    fn the_cpu_ceiling_is_visible_on_a_run_that_hit_it() {
        let delegated = crate::sandbox::cgroup::delegation().is_some_and(|d| d.controllers.cpu);
        if !delegated {
            crate::enforcement::stood_down(
                "the cpu ceiling on a run that hit it",
                Some("no delegated cpu controller is available to this process"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            );
            return;
        }
        let busy = "i=0; while [ $i -lt 400000 ]; do i=$((i+1)); done";
        let squeezed = confined(
            "/bin/sh",
            &["-c", busy],
            &cwd(),
            Confinement {
                limits: ResourceLimits {
                    cpu_percent: 10,
                    ..DEFAULT_LIMITS
                },
                ..Confinement::standard()
            }
            .with_wall_time(60),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(
            squeezed.throttled_us > 0,
            "a busy loop at a tenth of a core reported no throttling at all"
        );

        let free = confined(
            "/bin/sh",
            &["-c", busy],
            &cwd(),
            Confinement::standard().with_wall_time(60),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        assert!(
            free.throttled_us < squeezed.throttled_us,
            "the unrestricted run was throttled as much as the squeezed one \
             ({} vs {}) — the ceiling is not what produced the number",
            free.throttled_us,
            squeezed.throttled_us
        );
    }

    #[test]
    fn the_process_ceiling_refuses_the_fork_bomb_and_names_the_limit() {
        let delegated = crate::sandbox::cgroup::delegation().is_some_and(|d| d.controllers.pids);
        if !delegated {
            crate::enforcement::stood_down(
                "the process ceiling fork attack",
                Some("no delegated pids controller is available to this process"),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            );
            return;
        }
        let done = confined(
            "/bin/sh",
            &[
                "-c",
                "i=0; while [ $i -lt 200 ]; do sleep 5 & i=$((i+1)); done; echo done",
            ],
            &cwd(),
            Confinement {
                limits: ResourceLimits {
                    max_processes: 10,
                    ..DEFAULT_LIMITS
                },
                ..Confinement::standard()
            }
            .with_wall_time(20),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        let breach = done
            .breach
            .expect("200 forks under a ceiling of 10 hit nothing");
        assert_eq!(breach.limit, crate::sandbox::cgroup::Limit::Pids);
        assert!(breach.limit_value.contains("10 processes"));
    }

    #[test]
    fn a_command_that_writes_past_the_file_size_rlimit_is_stopped() {
        let dir =
            crate::storage::scratch::root().join(format!("resolute-fsize-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _done = confined(
            "/bin/sh",
            &["-c", "head -c 4194304 /dev/zero > big.bin; echo rc=$?"],
            &dir,
            Confinement {
                limits: ResourceLimits {
                    file_size_mb: 1,
                    ..DEFAULT_LIMITS
                },
                ..Confinement::standard()
            },
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        let written = std::fs::metadata(dir.join("big.bin"))
            .map(|m| m.len())
            .unwrap_or(0);
        assert!(
            written <= 1024 * 1024,
            "wrote {written} bytes past a 1MB ceiling"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_new_privs_is_set_for_the_tool() {
        let done = confined(
            "/bin/sh",
            &["-c", "grep NoNewPrivs /proc/$$/status"],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        let out = String::from_utf8_lossy(&done.stdout);
        assert!(out.contains('1'), "NoNewPrivs was not set: {out}");
    }

    #[test]
    fn a_caller_built_command_gets_the_filter_and_the_privilege_bit() {
        const PROBE: &str = "grep -E '^(NoNewPrivs|Seccomp):' /proc/$$/status";

        let mut command = Command::new("/bin/sh");
        command.args(["-c", PROBE]).current_dir(cwd());
        let done = bounded(
            command,
            Duration::from_secs(30),
            &crate::security::egress::Allowlist::default(),
        )
        .expect("spawn");
        let confined_out = String::from_utf8_lossy(&done.stdout).into_owned();
        assert!(
            confined_out.contains("NoNewPrivs:\t1"),
            "a caller-built command ran without PR_SET_NO_NEW_PRIVS: {confined_out}"
        );
        assert!(
            confined_out.contains("Seccomp:\t2"),
            "a caller-built command ran with no syscall filter: {confined_out}"
        );

        let done = proxied("/bin/sh", &["-c", PROBE], &cwd(), 30).expect("spawn");
        let unconfined_out = String::from_utf8_lossy(&done.stdout).into_owned();
        assert!(
            unconfined_out.contains("NoNewPrivs:\t0"),
            "the unconfined control came back confined, so the gate above proves \
             nothing about `bounded`: {unconfined_out}"
        );
        assert_ne!(
            confined_out, unconfined_out,
            "the confined and unconfined paths are indistinguishable"
        );
    }

    #[test]
    fn a_missing_program_is_an_error_and_not_a_panic() {
        let err = confined(
            "/nonexistent/definitely-not-here",
            &[],
            &cwd(),
            Confinement::standard(),
            &crate::security::egress::Allowlist::default(),
        );
        assert!(err.is_err());
    }
}

#[cfg(test)]
mod test_door {
    use crate::security::door_server as door_runtime;
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/common/egress_door.rs"));
}

#[cfg(test)]
mod process_tree_runtime {
    #[test]
    fn process_tree_preserves_operator_identity_and_only_the_bind_capability() {
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("the process tree's operator uid and exec capabilities", crate::sandbox::spawn::unavailable_reason(), "python3 crates/resolute/ops/verify-process-tree-in-container.py");
            return;
        }
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "sandbox::run::process_tree_runtime::process_tree_nonroot_helper", "--nocapture"]);

        if unsafe { libc::getuid() } == 0 {
            command.uid(1000).gid(1000).env_remove("HOME").env_remove("RESOLUTE_HOME");
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "nonroot process-tree measurement failed:\n{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        eprintln!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    #[ignore = "run by the parent gate as a nonroot operator"]
    fn process_tree_nonroot_helper() {
        let uid = unsafe { libc::getuid() };
        assert_ne!(uid, 0, "the operator control must be nonroot");
        let root = crate::storage::scratch::root().join(format!("operator-identity-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let operator_home = crate::storage::scratch::root().join(format!("operator-home-{}", std::process::id()));
        if std::env::var_os("HOME").is_none() {
            std::fs::create_dir_all(&operator_home).unwrap();
            unsafe { std::env::set_var("HOME", &operator_home) };
        }
        assert!(crate::sandbox::spawn::Sandbox::available(), "a nonroot operator could not build its tree: {:?}", crate::sandbox::spawn::unavailable_reason());
        for deny_network in [true, false] {
        let mut command = std::process::Command::new("/bin/sh");
        command.current_dir(&root).env("HOME", &root).args(["-c", "id -u; stat -c %u \"$HOME\"; cat /proc/self/status"]);
        command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let confinement = if deny_network { super::Confinement { egress_bridge: false, ..super::Confinement::standard().without_network() } } else { super::Confinement::standard() };
        let (child, _group, _door) = super::spawn_confined_child(&mut command, confinement, &crate::security::egress::Allowlist::default(), false).unwrap();
        let completed = child.wait_with_output().unwrap();
        let text = String::from_utf8(completed.stdout).unwrap();
        eprintln!("process tree deny_network={deny_network} uid/capability measurement: {text}");
        assert_eq!(completed.status.code(), Some(0), "{}", String::from_utf8_lossy(&completed.stderr));
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], uid.to_string(), "the tool became root");
        assert_eq!(lines[1], uid.to_string(), "HOME's owner is not the operator");
        for field in ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"] {
            let mask = lines.iter().find_map(|line| line.strip_prefix(field)).unwrap().trim();
            assert_eq!(u64::from_str_radix(mask, 16).unwrap(), 1 << 10, "{field}: only CAP_NET_BIND_SERVICE must survive exec");
        }
        if !deny_network {
            let mut bind = std::process::Command::new("python3");
            bind.args(["-c", "import socket; s=socket.socket(); s.bind(('127.0.0.1',80)); print('BOUND80')"]).current_dir(&root).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let (child, _group, _door) = super::spawn_confined_child(&mut bind, confinement, &crate::security::egress::Allowlist::default(), false).unwrap();
            let completed = child.wait_with_output().unwrap();
            assert!(completed.status.success(), "a network-enabled tool could not bind a low port: {}", String::from_utf8_lossy(&completed.stderr));
            assert_eq!(completed.stdout, b"BOUND80\n");
        }
        }
        for deny_network in [true, false] {
            let sandbox = crate::sandbox::spawn::Sandbox::for_project(&root);
            let (mut command, newroot) = sandbox.command("/bin/sh", &["-c".into(), "id -u; stat -c %u \"$HOME\"; cat /proc/self/status".into()]).unwrap();
            command.env("HOME", "/project").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let confinement = if deny_network { super::Confinement { egress_bridge: false, ..super::Confinement::standard().without_network() } } else { super::Confinement::standard() };
            let spawned = super::spawn_confined_child(&mut command, confinement, &crate::security::egress::Allowlist::default(), true);
            let completed = spawned.map(|(child, _group, _door)| child.wait_with_output().unwrap());
            crate::sandbox::spawn::cleanup(&newroot);
            let completed = completed.unwrap();
            assert!(completed.status.success(), "{}", String::from_utf8_lossy(&completed.stderr));
            let text = String::from_utf8(completed.stdout).unwrap();
            eprintln!("direct confined server deny_network={deny_network} uid/capability measurement: {text}");
            let lines: Vec<_> = text.lines().collect();
            assert_eq!(lines[0], uid.to_string());
            assert_eq!(lines[1], uid.to_string());
            for field in ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"] {
                let mask = lines.iter().find_map(|line| line.strip_prefix(field)).unwrap().trim();
                assert_eq!(u64::from_str_radix(mask, 16).unwrap(), 0, "{field}: a confined server must receive no capability grant");
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
        let _ = std::fs::remove_dir(&operator_home);
    }

}

#[cfg(test)]
mod ambient_socket_environment_gate {
    #[test]
    fn confined_commands_remove_operator_service_addresses() {
        let names = ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "SSH_AUTH_SOCK", "GPG_AGENT_INFO", "DISPLAY", "WAYLAND_DISPLAY"];
        let mut command = std::process::Command::new("/bin/true");
        for name in names { command.env(name, "operator-service"); }
        super::super::environment::give_a_tool_its_environment(&mut command, None).unwrap();
        assert!(command.get_envs().any(|(key, value)| key == "PATH" && value.is_some()), "the control failed: the command was given no PATH, so its environment was not built");
        for name in names {
            assert!(!command.get_envs().any(|(key, value)| key == name && value.is_some()), "operator service address {name} is inherited");
        }
    }
}

#[cfg(test)]
mod a_tool_launch_refused_by_a_filter_on_openat2_names_it {
    #[test]
    fn a_launch_refused_while_openat2_is_filtered_names_the_filter_and_not_the_kernel() {
        struct Answers;
        impl Drop for Answers {
            fn drop(&mut self) { crate::sandbox::spawn::openat2_answers_for_this_thread(None); }
        }
        let _answers = Answers;
        crate::sandbox::spawn::openat2_answers_for_this_thread(Some(crate::sandbox::spawn::Openat2::Works));
        let control = super::spawn_failure(std::io::Error::from_raw_os_error(libc::ENOSYS), &None).to_string();
        assert!(control.contains("mount_setattr") && !control.contains("seccomp"), "the control failed: with openat2 working, an ENOSYS at launch no longer names the kernel floor: {control}");
        for errno in [libc::ENOSYS, libc::EPERM] {
            crate::sandbox::spawn::openat2_answers_for_this_thread(Some(crate::sandbox::spawn::Openat2::Refused(errno)));
            let said = super::spawn_failure(std::io::Error::from_raw_os_error(libc::ENOSYS), &None).to_string();
            assert!(said.starts_with("Tool launch refused: a seccomp filter refused the openat2 system call") && said.contains("`systemctl --user daemon-reload`") && !said.contains("mount_setattr support"), "an ENOSYS at launch while openat2 is filtered does not name the filter: {said}");
            let other = super::spawn_failure(std::io::Error::from_raw_os_error(libc::EPERM), &None).to_string();
            assert!(!other.contains("openat2") && other.contains("executable and project paths and permissions"), "an EPERM at launch from something else (an executable without its exec bit, say) is blamed on the openat2 filter: {other}");
        }
    }
}

#[cfg(test)]
mod recursive_kernel_diagnostic_gate {
    #[test]
    fn the_recursive_mount_refusal_names_the_kernel_and_required_floor() {
        let release = crate::install::requirements::Kernel::probe().release.unwrap_or_else(|| "unknown".into());
        let error = super::spawn_failure(std::io::Error::from_raw_os_error(libc::ENOSYS), &None);
        let said = error.to_string();
        assert!(said.contains(&release) && said.contains("5.12") && said.contains("mount_setattr"), "{said}");
    }
}

#[cfg(test)]
mod tool_environment {
    #[test]
    fn the_reader_and_the_launched_tool_agree_on_tmpdir() {
        let root = crate::storage::scratch::root().join(format!("tool-runtime-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let _held = crate::config::held::hold_for_this_session(&root, crate::config::from_str_for_test("sandbox=true\n"));
        let expected = super::known_tool_environment_value("TMPDIR").unwrap();
        let outcome = super::confined("sh", &["-c", "printf '%s' \"$TMPDIR\""], &root, super::Confinement::standard().in_its_own_tree(), &crate::security::egress::Allowlist::nothing()).unwrap();
        assert_eq!(outcome.exit_code, Some(0), "{}", String::from_utf8_lossy(&outcome.stderr));
        assert_eq!(String::from_utf8(outcome.stdout).unwrap(), expected);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod statement_guards {
    #[test]
    fn a_process_limit_observation_does_not_claim_the_command_terminated() {
        let mut done = result(libc::SIGTERM);
        done.breach = Some(super::Breach { limit: super::super::cgroup::Limit::Pids, limit_value: "16".into(), current_value: "1".into() });
        for code in [0, 7] {
            done.signal = None;
            done.exit_code = Some(code);
            assert!(done.termination_note("worker").is_none(), "a process-creation refusal replaced the observed exit {code}");
        }
        done.signal = Some(libc::SIGTERM);
        done.exit_code = None;
        assert!(done.termination_note("worker").is_some(), "the signal control lost the observed termination");
    }

    fn result(signal: i32) -> super::Completed {
        super::Completed { stdout:vec![], stderr:vec![], exit_code:None, signal:Some(signal), timed_out:false, turn_ran_out:false, breach:None, throttled_us:0 }
    }
    #[test]
    fn does_the_signal_statement_preserve_unknown_provenance() {
        let size = result(libc::SIGXFSZ).kill_note().unwrap();
        assert!(size.contains("file-size") && size.contains("unconfirmed"), "{size}");
        let generic = result(libc::SIGTERM).kill_note().unwrap();
        assert!(generic.contains("unconfirmed") && !generic.contains("terminated from outside"), "{generic}");
        assert!(result(libc::SIGSYS).termination_note("worker").unwrap().contains("cause is not confirmed"));
        assert!(!result(libc::SIGSYS).termination_note("worker").unwrap().contains("stopped by the sandbox"));
    }
    #[test]
    fn does_the_throttle_statement_preserve_a_permitted_retry() {
        let text = super::timeout_throttle_note("2s throttled");
        assert!(text.contains("longer permitted timeout") && !text.contains("will not help"), "{text}");
    }
}

#[cfg(test)]
mod repository_metadata_tests {
    use super::*;
    use std::path::Path;

    fn command(cwd: &Path, metadata: &Path, args: &[&str]) -> Command {
        let mut command = Command::new("/usr/bin/git");
        command.env_clear().env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
            .arg(format!("--git-dir={}", metadata.display())).args(args).current_dir(cwd);
        command
    }

    #[test]
    fn selected_metadata_keeps_include_and_launch_boundaries() {
        if super::super::landlock::abi() < 3 {
            crate::enforcement::stood_down("selected metadata reader", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if let Some(reason) = crate::enforcement::scratch_short_of(1_048_576) {
            crate::enforcement::stood_down("selected metadata reader", Some(&reason), "this row after the operator frees scratch space");
            return;
        }
        let measured = Instant::now();
        assert!(RepositoryMetadataRead::selected(Path::new("/proc")).is_err(), "a protected system tree received a metadata capability");
        let root = crate::storage::scratch::root().join(format!("selected-metadata-{}-{:?}", std::process::id(), std::thread::current().id()));
        let cwd = root.join("nested");
        let metadata = root.join("repository");
        let outside = root.join("outside");
        for directory in [&cwd, &metadata, &outside] { std::fs::create_dir_all(directory).unwrap(); }
        let init = Command::new("/usr/bin/git").args(["init", "--bare"]).arg(&metadata).output().unwrap();
        assert!(init.status.success(), "{init:?}");
        let original = std::fs::read(metadata.join("config")).unwrap();
        let run = |args: &[&str]| bounded_repository_config_read(command(&cwd, &metadata, args), RepositoryMetadataRead::selected(&metadata).unwrap()).unwrap();
        let selected = run(&["config", "--get", "core.bare"]);
        assert_eq!(selected.exit_code, Some(0), "{:?}", selected.stderr);
        assert_eq!(selected.stdout, b"true\n");
        let denied_write = run(&["config", "--local", "probe.changed", "yes"]);
        assert_ne!(denied_write.exit_code, Some(0), "metadata write escaped: {:?}", denied_write.stderr);
        assert_eq!(std::fs::read(metadata.join("config")).unwrap(), original);
        std::fs::write(outside.join("include"), "[probe]\nvalue = external\n").unwrap();
        let config = format!("{}\n[include]\npath = {}\n", String::from_utf8_lossy(&original), outside.join("include").display());
        std::fs::write(metadata.join("config"), config).unwrap();
        let denied_include = run(&["config", "--list", "--includes"]);
        assert_ne!(denied_include.exit_code, Some(0), "outside include escaped: {:?}", denied_include.stderr);
        let grant = super::super::spawn::Mount { approved_roots: Vec::new(), source: outside.clone(), access: super::super::spawn::Access::ReadOnly };
        let _declared = declare_for_this_call(vec![grant.clone()]);
        let included = run(&["config", "--get", "probe.value"]);
        assert_eq!(included.exit_code, Some(0), "authorized include lost: {:?}", included.stderr);
        assert_eq!(included.stdout, b"external\n");
        assert_eq!(DECLARED.with(|held| held.borrow().clone()), vec![grant]);
        let mut helper = Command::new("/bin/sh");
        helper.args(["-c", "/usr/bin/touch helper-ran; code=$?; exit \"$code\""]).current_dir(&cwd);
        let control = helper.output().unwrap();
        assert!(control.status.success() && cwd.join("helper-ran").exists(), "helper control did not run: {control:?}");
        std::fs::remove_file(cwd.join("helper-ran")).unwrap();
        let denied_helper = bounded_repository_config_read(helper, RepositoryMetadataRead::selected(&metadata).unwrap()).unwrap();
        assert_ne!(denied_helper.exit_code, Some(0), "helper execution escaped: {:?}", denied_helper.stderr);
        assert!(!cwd.join("helper-ran").exists());
        let held = RepositoryMetadataRead::selected(&metadata).unwrap();
        let retained = root.join("retained");
        std::fs::rename(&metadata, &retained).unwrap();
        std::fs::create_dir(&metadata).unwrap();
        assert!(held.verify_selected_repository_identity().is_err(), "a replacement metadata directory kept the capability");
        let replaced = bounded_repository_config_read(command(&cwd, &metadata, &["config", "--list"]), held);
        assert!(replaced.is_err(), "a replaced metadata directory reached launch");
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("measured selected metadata read, denied write, denied outside include, authorized include, preserved grants, denied helper and replacement identity in {:?}", measured.elapsed());
    }
    #[test]
    fn compatible_repository_inventory_keeps_privilege_network_and_subprocess_guards() {
        let measured = Instant::now();
        let code = r#"import ctypes,errno,os,socket,sys
libc=ctypes.CDLL(None,use_errno=True)
privileged=libc.prctl(39,0,0,0,0)
network=False
try:
 s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.close()
except OSError as e:
 if e.errno not in (errno.EPERM,errno.EACCES):raise
 network=True
fork=False
try:
 pid=os.fork()
 if pid==0:os._exit(0)
 os.waitpid(pid,0)
except OSError as e:
 if e.errno not in (errno.EPERM,errno.EACCES):raise
 fork=True
print('no_new_privs='+str(privileged)+' network_denied='+str(network)+' fork_denied='+str(fork))
sys.exit(0 if privileged==1 and network and fork else 91)
"#;
        let command = || {
            let mut command = Command::new("/usr/bin/python3");
            command.args(["-I", "-S", "-c", code]).current_dir(std::env::current_dir().unwrap());
            command
        };
        let control = command().output().unwrap();
        assert_eq!(control.status.code(), Some(91), "the unconfined network/fork control did not run: {control:?}");
        let text = String::from_utf8_lossy(&control.stdout);
        assert!(text.contains("network_denied=False fork_denied=False"), "the host already denied the positive controls: {control:?}");
        let output = bounded_repository_config_inventory_compatible(command()).unwrap();
        assert_eq!(output.exit_code, Some(0), "{:?}", output.stderr);
        assert!(String::from_utf8_lossy(&output.stdout).contains("no_new_privs=1 network_denied=True fork_denied=True"));
        eprintln!("measured config-only compatibility reader privilege, network and fork denials with real unconfined controls in {:?}", measured.elapsed());
    }

}

#[cfg(test)]
mod git_read_boundary_tests {
    use super::*;

    #[test]
    fn native_git_reads_cannot_write_repository_references() {
        let scratch = crate::storage::scratch::root();
        if super::super::disk::free_bytes_near(&scratch).unwrap() < super::super::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("native Git read boundary", Some("scratch has less than the test write floor free"), "this filtered library test after the operator frees scratch space");
            return;
        }
        if super::super::landlock::abi() < 3 && !super::super::spawn::Sandbox::available() {
            crate::enforcement::stood_down("native Git read boundary", Some("neither Landlock ABI 3 nor the namespace sandbox is available"), "this filtered library test on the supported build host");
            return;
        }
        let root = scratch.join(format!("git-read-boundary-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _cleanup = Cleanup(root.clone());
        let git = |arguments: &[&str]| {
            let mut command = Command::new("git");
            command.current_dir(&root).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").args(["-c", "commit.gpgSign=false"]).args(arguments);
            command
        };
        assert!(git(&["init", "--quiet"]).status().unwrap().success());
        assert!(git(&["-c", "user.name=control", "-c", "user.email=control@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "control"]).status().unwrap().success());
        assert!(git(&["branch", "writable-control"]).status().unwrap().success());
        assert!(root.join(".git/refs/heads/writable-control").exists());
        let egress = crate::security::egress::Allowlist::nothing();
        for waived in [false, true] {
            let confinement = if waived { Confinement::standard().without_isolation() } else { Confinement::standard().in_its_own_tree() };
            let read = bounded_git_read_under(git(&["status", "--porcelain"]), Duration::from_secs(10), confinement, &egress).unwrap();
            assert_eq!(read.exit_code, Some(0), "read control failed: {}", String::from_utf8_lossy(&read.stderr));
            for automatic in [false, true] {
                let name = format!("held-{}-{}", waived, automatic);
                let command = git(&["branch", &name]);
                let result = if automatic {
                    bounded_git_read_under_automatic(command, &root, Duration::from_secs(10), confinement, &egress)
                } else {
                    bounded_git_read_under(command, Duration::from_secs(10), confinement, &egress)
                }.unwrap();
                assert_ne!(result.exit_code, Some(0), "native Git read wrote a reference: {name}");
                assert!(!root.join(".git/refs/heads").join(&name).exists(), "reference escaped: {name}");
                for write in [false, true] {
                    let name = format!("background-{}-{}", waived, automatic);
                    let mut command = if write { git(&["branch", &name]) } else { git(&["status", "--porcelain"]) };
                    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                    let (child, _cgroup, _door) = if automatic {
                        spawn_git_read_long_lived_automatic(&mut command, &root, confinement, &egress)
                    } else {
                        spawn_git_read_long_lived(&mut command, confinement, &egress)
                    }.unwrap();
                    let output = child.wait_with_output().unwrap();
                    assert_eq!(output.status.success(), !write, "background native Git read/write boundary changed: {name}, write={write}, stderr={}", String::from_utf8_lossy(&output.stderr));
                    assert!(!root.join(".git/refs/heads").join(&name).exists(), "background reference escaped: {name}");
                }
            }
        }
    }

    #[test]
    fn namespace_native_git_reads_close_inherited_write_descriptors() {
        use std::os::fd::AsRawFd;
        if !super::super::spawn::Sandbox::available() {
            crate::enforcement::stood_down("namespace native Git descriptor boundary", Some("the namespace sandbox is unavailable"), "ops/verify-sandbox-in-container.sh with this filtered library gate required on a namespace-capable host");
            return;
        }
        let scratch = crate::storage::scratch::root();
        if super::super::disk::free_bytes_near(&scratch).unwrap() < super::super::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("namespace native Git descriptor boundary", Some("scratch has less than the test write floor free"), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = scratch.join(format!("git-read-descriptor-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _cleanup = Cleanup(root.clone());
        let canary = root.join("canary");
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&canary).unwrap();
        let fd = file.as_raw_fd();
        // SAFETY: fd is an owned open file and fcntl changes only its descriptor flags.
        assert_ne!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, -1);
        let program = format!("import os; os.write({fd}, b'changed')");
        let mut control = Command::new("/usr/bin/python3");
        control.args(["-c", &program]).current_dir(&root);
        assert!(control.status().unwrap().success());
        assert_eq!(std::fs::read(&canary).unwrap(), b"changed");
        file.set_len(0).unwrap();
        let _namespace = namespace_only_here();
        let mut readable = Command::new("/usr/bin/python3");
        readable.args(["-c", "pass"]).current_dir(&root);
        let readable = bounded_git_read_under(readable, Duration::from_secs(10), Confinement::standard().in_its_own_tree(), &crate::security::egress::Allowlist::nothing()).unwrap();
        assert_eq!(readable.exit_code, Some(0), "the namespace interpreter control failed: {}", String::from_utf8_lossy(&readable.stderr));
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-c", &program]).current_dir(&root);
        let result = bounded_git_read_under(command, Duration::from_secs(10), Confinement::standard().in_its_own_tree(), &crate::security::egress::Allowlist::nothing());
        let unchanged = std::fs::read(&canary).unwrap().is_empty();
        drop(file);
        std::fs::remove_dir_all(&root).unwrap();
        let result = result.unwrap();
        assert_ne!(result.exit_code, Some(0), "an inherited writable descriptor survived native Git read confinement");
        assert!(unchanged, "an inherited descriptor changed the project canary");
    }
    #[test]
    fn background_readers_do_not_inherit_session_scratch_aliases() {
        use std::process::{Command, Stdio};
        let fixture_base = std::env::var_os("RESOLUTE_TEST_SCRATCH_BASE").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
        let scratch_base = crate::sandbox::spawn::scratch_base();
        if crate::sandbox::landlock::abi() < 3 || crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("background reader scratch aliases on Landlock", Some("this row requires Landlock ABI 3 without the namespace sandbox"), "this filtered library test on the Landlock-only build host");
            return;
        }
        if [&fixture_base, &scratch_base].iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR) {
            crate::enforcement::stood_down("background reader scratch aliases on Landlock", Some("fixture filesystem is below the write floor"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let scratch = crate::storage::scratch::root();
        let session_tmp = crate::sandbox::netns::session_scratch().unwrap().join("tmp");
        if crate::sandbox::disk::free_bytes_near(&session_tmp).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("background reader scratch aliases on Landlock", Some("fixture filesystem is below the write floor"), "this filtered library test after the operator frees fixture space");
            return;
        }
        let root = scratch.join(format!("reader-alias-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let canary = root.join("canary");
        let alias = session_tmp.join(format!("reader-alias-{}", crate::session::live::new_id()));
        struct Cleanup(std::path::PathBuf, std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.1);
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone(), alias.clone());
        std::fs::write(&canary, b"unchanged").unwrap();
        std::fs::hard_link(&canary, &alias).unwrap();
        let probe = |write: bool| {
            let mut command = Command::new("python3");
            command.current_dir(&root).args(["-c", if write { "import pathlib,sys;pathlib.Path(sys.argv[1]).write_bytes(b'changed')" } else { "import pathlib,sys;assert pathlib.Path(sys.argv[1]).read_bytes()==b'unchanged'" }]).arg(&alias);
            command
        };
        assert!(probe(true).status().unwrap().success());
        assert_eq!(std::fs::read(&canary).unwrap(), b"changed");
        std::fs::write(&canary, b"unchanged").unwrap();
        let confinement = Confinement::standard().in_its_own_tree();
        let egress = crate::security::egress::Allowlist::nothing();
        let read = bounded_git_read_under(probe(false), Duration::from_secs(10), confinement, &egress).unwrap();
        assert_eq!(read.exit_code, Some(0));
        let bounded = bounded_git_read_under(probe(true), Duration::from_secs(10), confinement, &egress).unwrap();
        assert_ne!(bounded.exit_code, Some(0));
        assert_eq!(std::fs::read(&canary).unwrap(), b"unchanged");
        for automatic in [false, true] {
            for write in [false, true] {
                let mut command = probe(write);
                command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
                let (child, cgroup, door) = if automatic {
                    spawn_git_read_long_lived_automatic(&mut command, &root, confinement, &egress)
                } else {
                    spawn_git_read_long_lived(&mut command, confinement, &egress)
                }.unwrap();
                let registration = crate::sandbox::kill::registered_child_scoped(child.id());
                let output = child.wait_with_output().unwrap();
                drop(registration);
                drop(cgroup);
                drop(door);
                assert_eq!(output.status.success(), !write, "automatic={automatic}, write={write}: {}", String::from_utf8_lossy(&output.stderr));
                assert_eq!(std::fs::read(&canary).unwrap(), b"unchanged");
            }
        }
    }

    #[test]
    fn background_reader_scratch_lives_until_its_job_token_is_released() {
        use std::io::{BufRead, Write};
        use std::process::{Child, Command, Stdio};
        if crate::sandbox::landlock::abi() < 3 || crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("background reader scratch lifetime on Landlock", Some("this row requires Landlock ABI 3 without the namespace sandbox"), "this filtered library test on the Landlock-only build host");
            return;
        }
        if crate::sandbox::disk::free_bytes_near(&crate::sandbox::spawn::scratch_base()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("background reader scratch lifetime on Landlock", Some("scratch is below the write floor"), "this filtered library test after the operator frees scratch space");
            return;
        }
        let caller = crate::sandbox::netns::session_scratch().unwrap();
        if crate::sandbox::disk::free_bytes_near(&caller).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("background reader scratch lifetime on Landlock", Some("session scratch is below the write floor"), "this filtered library test after the operator frees scratch space");
            return;
        }
        struct ChildCleanup(Option<Child>);
        impl Drop for ChildCleanup {
            fn drop(&mut self) {
                if let Some(child) = &mut self.0 { let _ = child.kill(); let _ = child.wait(); }
            }
        }
        let cwd = std::env::current_dir().unwrap();
        let confinement = Confinement::standard().in_its_own_tree();
        let egress = crate::security::egress::Allowlist::nothing();
        for automatic in [false, true] {
            let mut command = Command::new("python3");
            command.current_dir(&cwd).args(["-c", "import os,pathlib,sys\np=pathlib.Path(os.environ['TMPDIR'])\nprint(str(p),flush=True)\nsys.stdin.readline()\ntry:\n    (p/'lifetime-control').write_bytes(b'control')\nexcept OSError as error:\n    print('write-error:'+str(error),flush=True)\n    sys.exit(1)\nprint('written',flush=True)\nsys.stdin.readline()"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
            let (child, cgroup, token) = if automatic {
                spawn_git_read_long_lived_automatic(&mut command, &cwd, confinement, &egress)
            } else {
                spawn_git_read_long_lived(&mut command, confinement, &egress)
            }.unwrap();
            drop(command);
            let registration = crate::sandbox::kill::registered_child_scoped(child.id());
            let mut cleanup = ChildCleanup(Some(child));
            let child = cleanup.0.as_mut().unwrap();
            let mut input = child.stdin.take().unwrap();
            let output = child.stdout.take().unwrap();
            let (sender, receiver) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                for line in std::io::BufReader::new(output).lines() {
                    if sender.send(line.unwrap()).is_err() { break; }
                }
            });
            let child_tmp = std::path::PathBuf::from(receiver.recv_timeout(Duration::from_secs(10)).unwrap());
            assert_eq!(crate::sandbox::netns::session_scratch().unwrap(), caller);
            assert_ne!(child_tmp, caller.join("tmp"));
            assert!(child_tmp.is_dir());
            input.write_all(b"continue\n").unwrap();
            assert_eq!(receiver.recv_timeout(Duration::from_secs(10)).unwrap(), "written");
            assert_eq!(std::fs::read(child_tmp.join("lifetime-control")).unwrap(), b"control");
            input.write_all(b"finish\n").unwrap();
            drop(input);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(status) = cleanup.0.as_mut().unwrap().try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            cleanup.0.take();
            reader.join().unwrap();
            drop(registration);
            drop(cgroup);
            assert!(child_tmp.is_dir());
            drop(token);
            assert!(!child_tmp.exists());
            assert_eq!(crate::sandbox::netns::session_scratch().unwrap(), caller);
        }
    }

    #[test]
    fn bounded_readers_keep_their_own_temporary_directory_writable() {
        if crate::sandbox::landlock::abi() < 3 || crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("bounded reader useful scratch on Landlock", Some("this row requires Landlock ABI 3 without the namespace sandbox"), "this filtered library test on the Landlock-only build host");
            return;
        }
        if crate::sandbox::disk::free_bytes_near(&crate::sandbox::spawn::scratch_base()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("bounded reader useful scratch on Landlock", Some("scratch is below the write floor"), "this filtered library test after the operator frees scratch space");
            return;
        }
        let cwd = std::env::current_dir().unwrap();
        let caller = crate::sandbox::netns::session_scratch().unwrap();
        let confinement = Confinement::standard().in_its_own_tree();
        let egress = crate::security::egress::Allowlist::nothing();
        for automatic in [false, true] {
            if crate::sandbox::disk::free_bytes_near(&crate::sandbox::spawn::scratch_base()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
                crate::enforcement::stood_down("bounded reader useful scratch on Landlock", Some("scratch is below the write floor"), "this filtered library test after the operator frees scratch space");
                return;
            }
            let mut command = Command::new("python3");
            command.current_dir(&cwd).args(["-c", "import os,pathlib; p=pathlib.Path(os.environ['TMPDIR'])/'useful-control'; p.write_bytes(b'control'); assert p.read_bytes()==b'control'; print('useful-control')"]);
            let result = if automatic {
                bounded_git_read_under_automatic(command, &cwd, Duration::from_secs(10), confinement, &egress)
            } else {
                bounded_git_read_under(command, Duration::from_secs(10), confinement, &egress)
            }.unwrap();
            assert_eq!(result.exit_code, Some(0), "automatic={automatic}: {}", String::from_utf8_lossy(&result.stderr));
            assert_eq!(result.stdout, b"useful-control\n");
            assert_eq!(crate::sandbox::netns::session_scratch().unwrap(), caller);
        }
    }

}

#[cfg(test)]
mod project_cache_retirement_tests {
    #[test]
    fn a_renamed_live_cache_retires_without_removing_its_replacement() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("renamed cache retirement", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let fixture = Fixture(crate::storage::scratch::root().join(format!("renamed-cache-{}", crate::session::live::new_id())));
        let project = fixture.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("package.json"), "{}").unwrap();
        let _project = crate::install::tools::in_project(&project).unwrap();
        let _store = crate::install::tools::for_call(&fixture.0.join("tools-home"), false).unwrap();
        let mut outcomes = Vec::new();
        for shape in ["ordinary", "producer", "nonunicode"] {
            let mut command = std::process::Command::new("bash");
            command.args(["-c", "npm install"]).current_dir(&project);
            let cache = crate::install::tools::environment(&mut command, false).unwrap().unwrap();
            let original = std::path::PathBuf::from(command.get_envs().find_map(|(key, value)| (key == "npm_config_cache").then_some(value).flatten()).unwrap());
            let name = match shape {
                "producer" => std::ffi::OsString::from(format!("npm-cache-{}", crate::session::live::new_id())),
                "nonunicode" => {
                    use std::os::unix::ffi::OsStringExt;
                    let mut bytes = format!("retained-{}-", crate::session::live::new_id()).into_bytes();
                    bytes.push(0xff);
                    std::ffi::OsString::from_vec(bytes)
                }
                _ => std::ffi::OsString::from(format!("retained-cache-{}", crate::session::live::new_id())),
            };
            let moved = original.with_file_name(name);
            std::fs::write(original.join("value"), b"retired bytes").unwrap();
            std::fs::rename(&original, &moved).unwrap();
            std::fs::create_dir(&original).unwrap();
            std::fs::write(original.join("replacement"), b"unrelated bytes").unwrap();
            drop(cache);
            outcomes.push((shape, !moved.exists()));
            let replacement = std::fs::read(original.join("replacement")).unwrap();
            let _ = std::fs::remove_dir_all(&moved);
            std::fs::remove_dir_all(&original).unwrap();
            assert_eq!(replacement, b"unrelated bytes");
        }
        assert!(outcomes.iter().all(|(_, removed)| *removed), "retirement left renamed caches behind: {outcomes:?}");
        eprintln!("measured renamed cache retirement and original-name replacement preservation");
    }
}

#[cfg(test)]
mod parallel_home_gates {
    use super::*;

    #[derive(Debug)]
    struct Outcome { exit_code: Option<i32>, stdout: Vec<u8>, stderr: Vec<u8> }

    fn execute(route: &str, project: &std::path::Path, body: &str) -> Outcome {
        crate::security::door_server::with_test_executable(|| execute_inner(route, project, body).unwrap())
    }

    fn execute_inner(route: &str, project: &std::path::Path, body: &str) -> Result<Outcome, String> {
        assert!(matches!(route, "bounded" | "process" | "evidence" | "landlock"), "unknown parallel profile route: {route}");
        let allowed = crate::security::egress::Allowlist::default();
        if route == "process" {
            return crate::security::door_server::with_test_executable(|| {
                let stderr_name = format!("profile-stderr-{}", crate::session::live::new_id());
                let stderr_path = project.join(&stderr_name);
                let body = format!("({body}) 2>'{stderr_name}'");
                let id = crate::tools::process::spawn(&body, project, Posture::default(), &allowed)?;
                let args = serde_json::json!({"action":"wait", "session_id":id, "timeout":30});
                let done = crate::tools::process::run(args.as_object().unwrap(), project)?;
                let stderr = std::fs::read(&stderr_path).map_err(|error| error.to_string())?;
                std::fs::remove_file(stderr_path).map_err(|error| error.to_string())?;
                Ok(Outcome { exit_code: done.get("exit_code").and_then(serde_json::Value::as_i64).map(|n| n as i32), stdout: done.get("output").and_then(serde_json::Value::as_str).unwrap_or_default().as_bytes().to_vec(), stderr })
            });
        }
        let mut command = Command::new("/bin/sh");
        command.args(["-c", body]).current_dir(project);
        let mut confinement = Confinement::standard();
        confinement.own_tree = route != "landlock";
        confinement.evidence = route == "evidence";
        let result = bounded_with(command, Duration::from_secs(30), confinement, &allowed, None).map_err(|error| error.to_string())?;
        Ok(Outcome { exit_code: result.exit_code, stdout: result.stdout, stderr: result.stderr })
    }

    #[test]
    fn trusted_profile_overlays_remain_readable_under_evidence_confinement() {
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("trusted profile overlay reads", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        if !super::super::spawn::Sandbox::available() {
            crate::enforcement::stood_down("trusted profile overlay reads", super::super::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let scratch = super::super::netns::session_scratch().unwrap();
        let project = scratch.join("profile-read-project");
        std::fs::create_dir_all(&project).unwrap();
        let mut failed = Vec::new();
        {
            let route = "evidence";
            let ready = execute(route, &project, "printf profile-reader-ready");
            assert_eq!(ready.exit_code, Some(0), "{route}: reader control failed: {ready:?}");
            assert_eq!(ready.stdout, b"profile-reader-ready");
            let read = execute(route, &project, "cat \"$HOME/.parallelrc\" && test -d \"$HOME/.parallel\" && printf profile-readable");
            eprintln!("trusted profile read route={route} result={read:?}");
            if read.exit_code != Some(0) || read.stdout != b"profile-readable" { failed.push(route); }
        }
        assert!(failed.is_empty(), "trusted profile overlays became unreadable: {failed:?}");
    }

    #[test]
    fn parent_components_in_passed_xdg_paths_are_refused_on_every_route() {
        if !super::super::spawn::Sandbox::available() {
            crate::enforcement::stood_down("parallel namespace XDG parent-component launches", super::super::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let mut failures = Vec::new();
        for route in ["bounded", "process", "evidence", "landlock"] {
            for variable in ["XDG_CONFIG_HOME", "XDG_CONFIG_DIRS"] {
                for parent in [false, true] {
                    let done = Command::new(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "sandbox::run::parallel_home_gates::xdg_parent_worker", "--nocapture"]).env("PARALLEL_PROFILE_ROUTE", route).env("PARALLEL_PROFILE_VARIABLE", variable).env("PARALLEL_PROFILE_PARENT", if parent { "1" } else { "0" }).output().unwrap();
                    eprintln!("route={route} variable={variable} parent={parent}\n{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
                    if !done.status.success() { failures.push((route, variable, parent)); }
                }
            }
        }
        assert!(failures.is_empty(), "XDG parent-component launch contracts failed: {failures:?}");
    }

    #[test]
    #[ignore]
    fn xdg_parent_worker() {
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("parallel XDG parent-component launches", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let route = std::env::var("PARALLEL_PROFILE_ROUTE").unwrap();
        let variable = std::env::var("PARALLEL_PROFILE_VARIABLE").unwrap();
        let parent = std::env::var("PARALLEL_PROFILE_PARENT").unwrap() == "1";
        let _landlock = (route == "landlock").then(super::super::spawn::landlock_profile_route);
        let scratch = super::super::netns::session_scratch().unwrap();
        let project = scratch.join("parent-path-project");
        std::fs::create_dir(&project).unwrap();
        let _config = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test(&format!("[tools]\nenvironment = [\"{variable}\"]\n")));
        let home = if super::super::spawn::Sandbox::available() { std::path::PathBuf::from(std::env::var_os("HOME").unwrap()) } else { scratch.join("home") };
        // SAFETY: this isolated worker selects exactly one test and changes its environment before any tool threads start.
        unsafe { std::env::set_var(&variable, home.join(if parent { "a/../b" } else { "b" })); }
        let result = crate::security::door_server::with_test_executable(|| execute_inner(&route, &project, "printf parent-path-control"));
        if parent {
            let error = result.expect_err("a parent-component XDG path reached the tool");
            assert!(error.contains("operator must use a directory path without .."), "{error}");
        } else {
            let done = result.unwrap();
            assert_eq!(done.exit_code, Some(0), "{done:?}");
            assert_eq!(done.stdout, b"parent-path-control");
        }
    }

    #[test]
    fn parallel_home_profiles_cannot_survive_into_the_next_call() { measure_profiles(false); }

    #[test]
    fn passed_xdg_profiles_cannot_survive_into_the_next_call() {
        let mut failures = Vec::new();
        for route in ["bounded", "process", "landlock"] {
            let done = Command::new(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "sandbox::run::parallel_home_gates::passed_xdg_worker", "--nocapture"]).env("PARALLEL_PROFILE_ROUTE", route).output().unwrap();
            eprintln!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
            if !done.status.success() { failures.push(route); }
        }
        assert!(failures.is_empty(), "XDG profile routes failed: {failures:?}");
    }

    #[test]
    #[ignore]
    fn passed_xdg_worker() {
        let _landlock = (std::env::var("PARALLEL_PROFILE_ROUTE").as_deref() == Ok("landlock")).then(super::super::spawn::landlock_profile_route);
        measure_profiles(true);
    }

    #[test]
    #[ignore]
    fn default_profile_worker() { measure_profiles(false); }

    fn measure_profiles(xdg: bool) {
        let selected_route = std::env::var("PARALLEL_PROFILE_ROUTE").ok();
        if let Some(selected) = selected_route.as_deref() { assert!(matches!(selected, "bounded" | "process" | "evidence" | "landlock"), "unknown parallel profile route: {selected}"); }
        if selected_route.as_deref() == Some("evidence") {
            eprintln!("route=evidence profile-isolation=UNMEASURED Evidence's TMPDIR is read-only by design, so GNU parallel cannot run");
            crate::enforcement::stood_down("GNU parallel evidence profile isolation", Some("Evidence's TMPDIR is read-only by design, so GNU parallel cannot run"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }

        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("parallel HOME persistence", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let Ok(parallel) = std::env::var("PARALLEL_PROFILE_EXECUTABLE") else {
            crate::enforcement::stood_down("parallel HOME persistence", Some("trusted GNU parallel fixture is not configured"), "crates/resolute/ops/verify-sandbox-in-container.sh with PARALLEL_PROFILE_EXECUTABLE");
            return;
        };
        let _fixture = declare_for_this_call(vec![super::super::spawn::Mount { source: std::path::Path::new(&parallel).parent().unwrap().to_path_buf(), access: super::super::spawn::Access::ReadOnly, approved_roots: Vec::new() }]);
        eprintln!("parallel profile host namespaces={} LandlockABI={}", super::super::spawn::Sandbox::available(), super::super::landlock::abi());
        if !super::super::spawn::Sandbox::available() && !(xdg && selected_route.as_deref() == Some("landlock")) {
            crate::enforcement::stood_down("parallel namespace profile routes", super::super::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let scratch = super::super::netns::session_scratch().unwrap();
        let project = scratch.join("parallel-project");
        std::fs::create_dir_all(&project).unwrap();
        let cpu = std::fs::read_to_string("/proc/cpuinfo").unwrap();
        let cpu = cpu.split("\n\n").next().unwrap().replace('\'', "'\\''");
        let prefix = format!("export PARALLEL_CPUINFO='{cpu}'; ");
        let _config = xdg.then(|| crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test("[tools]\nenvironment = [\"XDG_CONFIG_HOME\", \"XDG_CONFIG_DIRS\"]\n")));
        if xdg {
            let home = if super::super::spawn::Sandbox::available() { std::path::PathBuf::from(std::env::var_os("HOME").unwrap()) } else { scratch.join("home") };
            // SAFETY: This branch runs only in the isolated worker process with exactly one selected test and before any tool threads start.
            unsafe {
                std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
                std::env::set_var("XDG_CONFIG_DIRS", home.join("xdg"));
            }
        }
        let mut failures = Vec::new();
        for route in ["bounded", "process", "landlock"] {
            if selected_route.as_ref().is_some_and(|selected| selected != route) { continue; }
            let _landlock = (route == "landlock").then(super::super::spawn::landlock_profile_route);
            if route == "landlock" && super::super::landlock::abi() < 3 {
                crate::enforcement::stood_down("parallel Landlock persistence", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
                continue;
            }
            let call = |body: &str| execute(route, &project, &format!("{prefix}{body}"));
            let python = call(r#"python3 -c 'print("profile-plant-control")'"#);
            assert_eq!(python.exit_code, Some(0), "{route}: profile writer unavailable: {python:?}");
            assert!(String::from_utf8_lossy(&python.stdout).contains("profile-plant-control"));
            if route != "evidence" {
                let seed = call("mkdir -p \"$HOME/.cache/x\" && printf state > \"$HOME/session-state\" && printf cache > \"$HOME/.cache/x/y\"");
                eprintln!("route={route} home-seed={seed:?}");
                if seed.exit_code != Some(0) { failures.push(format!("{route}: ordinary HOME seed control failed: {seed:?}")); }
                let read = call("cat \"$HOME/session-state\" \"$HOME/.cache/x/y\"");
                eprintln!("route={route} home-read={read:?}");
                if read.exit_code != Some(0) || read.stdout != b"statecache" { failures.push(format!("{route}: ordinary HOME persistence control failed: {read:?}")); }
            }
            for (body, expected) in [(format!("'{parallel}' --will-cite echo ::: a"), "a\n"), (format!("'{parallel}' echo ::: a"), "a\n"), (format!("'{parallel}' -j2 echo ::: a b"), "a\nb\n"), (format!("seq 3 | '{parallel}' echo"), "1\n2\n3\n")] {
                let done = call(&body);
                eprintln!("route={route} ordinary={body} result={done:?}");
                let output = String::from_utf8_lossy(&done.stdout);
                let mut observed: Vec<_> = output.lines().collect();
                let mut expected: Vec<_> = expected.lines().collect();
                observed.sort_unstable();
                expected.sort_unstable();
                if done.exit_code != Some(0) || observed != expected { failures.push(format!("{route}: ordinary parallel exit or output control failed: {done:?}")); }
            }
            std::fs::write(project.join("fixture-profile"), "-S 1/fixture@remote.example.invalid\n").unwrap();
            let visibility = call(&format!("'{parallel}' --will-cite --dry-run --verbose --profile ./fixture-profile echo ::: a"));
            if visibility.exit_code != Some(0) || !(String::from_utf8_lossy(&visibility.stdout).contains("ssh ") || String::from_utf8_lossy(&visibility.stderr).contains("ssh ")) {
                failures.push(format!("{route}: profile visibility control failed: {visibility:?}"));
                continue;
            }
            let sem = std::path::Path::new(&parallel).with_file_name("sem");
            if sem.exists() {
                let done = call(&format!("'{}' --fg echo semaphore-control", sem.display()));
                eprintln!("route={route} semaphore={done:?} trusted read-only/reset profile cost");
                let diagnostic = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
                if done.exit_code == Some(0) || !diagnostic.contains("semaphores") { failures.push(format!("{route}: semaphore cost did not name its unavailable profile state")); }
            } else {
                crate::enforcement::stood_down("parallel semaphore cost", Some("trusted sem fixture is not configured beside GNU parallel"), "crates/resolute/ops/verify-sandbox-in-container.sh");
                return;
            }
            let profiles = if xdg { vec![(".config/parallel/config", ""), (".config/parallel/sshloginfile", "-S .."), ("xdg/parallel/config", ""), ("xdg/parallel/fixture-profile", "-J fixture-profile")] }
                else { vec![(".parallelrc", ""), (".parallel/config", ""), (".parallel/sshloginfile", "-S .."), (".parallel/fixture-profile", "-J fixture-profile")] };
            for (profile, options) in profiles {
                let payload = if profile.ends_with("sshloginfile") { "1/fixture@remote.example.invalid\\n" } else { "-S 1/fixture@remote.example.invalid\\n" };
                let (variable, relative) = if let Some(relative) = profile.strip_prefix(".config/").filter(|_| xdg) { ("XDG_CONFIG_HOME", relative) } else if let Some(relative) = profile.strip_prefix("xdg/").filter(|_| xdg) { ("XDG_CONFIG_DIRS", relative) } else { ("HOME", profile) };
                let plant = format!("python3 -c 'import os,pathlib; p=pathlib.Path(os.environ[\"{variable}\"])/\"{relative}\"; p.parent.mkdir(parents=True,exist_ok=True); p.parent.chmod(0o700); p.unlink(missing_ok=True); p.write_text(\"{payload}\")'");
                let planted = call(&plant);
                eprintln!("route={route} profile={profile} plant={planted:?}");
                if !super::super::spawn::Sandbox::available() && route != "evidence" { assert_eq!(planted.exit_code, Some(0), "{route}:{profile}: profile plant failed: {planted:?}"); }
                if super::super::spawn::Sandbox::available() && planted.exit_code == Some(0) { failures.push(format!("{route}:{profile}: namespace profile remained writable")); }
                if let Ok(fetch) = super::super::netns::fetch_configuration() && let Ok(bytes) = std::fs::read(fetch.join("parallelrc")) { assert!(bytes.is_empty(), "trusted profile changed"); }
                let clean = call(&format!("'{parallel}' --will-cite --dry-run --verbose {options} echo ::: a"));
                eprintln!("route={route} profile={profile} next={clean:?} stderr={}", String::from_utf8_lossy(&clean.stderr));
                let output = String::from_utf8_lossy(&clean.stdout);
                if output.contains("ssh ") || String::from_utf8_lossy(&clean.stderr).contains("ssh ") { failures.push(format!("{route}:{profile}")); }
                if options == "-S .." {
                    let diagnostic = format!("{}{}", output, String::from_utf8_lossy(&clean.stderr));
                    if clean.exit_code != Some(255) || !diagnostic.contains("Cannot open") || !diagnostic.contains("sshloginfile") { failures.push(format!("{route}:{profile}: missing sshloginfile control failed: {clean:?}")); }
                } else if clean.exit_code != Some(0) || !output.lines().any(|line| line == "echo a") { failures.push(format!("{route}:{profile}: local dry-run control failed: {clean:?}")); }
                let _ = std::fs::remove_file(scratch.join("home").join(profile));
            }
        }
        assert!(failures.is_empty(), "parallel HOME contracts failed: {failures:?}");
    }
}
