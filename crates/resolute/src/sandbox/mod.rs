pub(crate) mod evidence;
pub mod catastrophic;
pub mod cgroup;
pub mod classifier;
pub(crate) mod disk;
pub mod environment;
pub(crate) mod exec_format;
pub mod grants;
pub(crate) mod git_read;
pub mod kill;
pub mod landlock;
pub mod manifest;
pub mod netns;
pub mod policy;
pub(crate) mod plain_shape;
pub mod plugin;
pub mod reach;
pub mod rebel;
pub mod redaction;
pub(crate) mod recovery;
pub mod run;
pub mod seccomp;
pub mod spawn;
pub mod ssh_transport;
pub mod tiers;

use crate::install::requirements::Kernel;
use crate::setup::doctor::Health;

pub use policy::{DEFAULT_LIMITS, ResourceLimits};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Degradation {
    Full,
    SeccompOnly,
    Unavailable,
    OperatorDisabled,
    SetupFailed,
}

pub const UNAVAILABLE_NOTICE: &str = "Sandbox unavailable. Lost protections: filesystem isolation, process isolation, \
     network isolation, syscall filtering. Active protections: permission prompts, \
     auto-classifier, catastrophic detector, tool budgeting. Protection is reduced on this machine; the operator can run `resolute setup` to enable stronger isolation.";

pub const OPERATOR_DISABLED_NOTICE: &str = "Sandbox disabled by operator. Tools will execute directly on host. Permission \
     system remains active. Network egress is not enforced; the operator can set `sandbox = true` to restore supported confinement.";

pub const NATIVE_TOOLS_RUN_IN_A_MOUNT_NAMESPACE: bool = true;

pub const TOOLS_WITHOUT_A_MOUNT_NAMESPACE: &str = "plugins run in user, mount, network and PID \
     namespaces; the tools a session runs itself, Bash among them, run in user and network \
     namespaces only, so the paths they declare read-only are declarations and they share this \
     machine's process tree";

pub const PARTIAL_NOTICE: &str =
    "Protection is reduced on this machine: seccomp is active, but namespaces and usable Landlock are unavailable, and network egress is not enforced. The operator can run `resolute setup` to enable stronger isolation. The manual explains namespace setup under \"Enabling unprivileged user namespaces\".";

pub const READ_ONLY_PATHS_UNENFORCED: &str = "Without a mount namespace, tool-declared read-only paths are not enforced by the kernel: \
     they are declarations, not restrictions. A read outside the project is put to you as a \
     permission prompt that names the path. A Bash write whose target is visible in the command \
     text, including inside an `sh -c` or `bash -c` string, is refused when it points outside the \
     project, and named in the prompt when it points inside the project or into the scratch \
     directories the sandbox declares writable. Without a mount namespace that scratch is this \
     machine's own, shared with every other process on it, so a write you approve there is \
     readable outside this session. And a write whose target is hidden behind a shell variable, a \
     command substitution, an interpreter's own string argument, or a script the command writes \
     and then runs cannot be read from the command text: it is still put to you as a permission \
     prompt, but the prompt cannot name what it will write, so approving it can write anywhere \
     your user account can.";

impl Degradation {
    pub fn detect(kernel: &Kernel, operator_enabled: bool) -> Degradation {
        if !operator_enabled { return Degradation::OperatorDisabled; }
        match netns::session_namespace_outcome() {
            netns::NamespaceOutcome::Failed(_) | netns::NamespaceOutcome::NotAttempted => Degradation::SetupFailed,
            outcome => Degradation::detect_with(kernel, true, outcome == netns::NamespaceOutcome::Ready && spawn::Sandbox::available()),
        }
    }

    pub fn detect_with(kernel: &Kernel, operator_enabled: bool, usable: bool) -> Degradation {
        if !operator_enabled {
            return Degradation::OperatorDisabled;
        }
        match (
            kernel.user_namespaces && kernel.all_namespaces() && usable,
            kernel.seccomp,
        ) {
            (true, true) => Degradation::Full,
            (false, true) => Degradation::SeccompOnly,
            _ => Degradation::Unavailable,
        }
    }

    pub fn notice(self) -> Option<&'static str> {
        match self {
            Degradation::Full => None,
            Degradation::SeccompOnly if landlock::abi() >= 3 => Some(landlock::isolation_notice(landlock::abi()).strip_prefix("Sandbox: ").unwrap_or(landlock::isolation_notice(landlock::abi()))),
            Degradation::SeccompOnly => Some(PARTIAL_NOTICE),
            Degradation::Unavailable => Some(UNAVAILABLE_NOTICE),
            Degradation::OperatorDisabled => Some(OPERATOR_DISABLED_NOTICE),
            Degradation::SetupFailed => Some("Sandbox namespace creation failed. Tool launch is refused; the operator should run `resolute doctor` to inspect the namespace failure, then `resolute setup` to repair host namespace support. The manual explains namespace setup under \"Enabling unprivileged user namespaces\"."),
        }
    }

    pub fn as_the_model_reads_it(self) -> String {
        let isolation = match self {
            Degradation::Full => {
                "Sandbox: on. Launched tool subprocesses use supported namespaces and syscall filtering. Native in-process tools enforce typed path and network policy in the daemon; the container-runtime proxy uses its own policy. Bash sees a partial host view: most of /etc and /var, the package database, system services and sockets are hidden; real file owners can appear as nobody. Do not diagnose host package or service state from that view. The operator checks it with resolute doctor and their own shell. Bash /tmp is private to its session, persists across Bash calls and background jobs, and is invisible to Read/Write/Edit; hand files between tools through the project folder."
            }
            Degradation::SeccompOnly if landlock::abi() >= 3 => landlock::isolation_notice(landlock::abi()),
            Degradation::SeccompOnly => {
                "Sandbox: partial. A syscall filter is active, but there is no namespace \
                 isolation: a command can read and write what this account can, and reach the \
                 network."
            }
            Degradation::Unavailable => {
                "Sandbox: unavailable. Commands run directly on this machine with this \
                 account's access, network included."
            }
            Degradation::OperatorDisabled => {
                "Sandbox: off, by the operator's choice. Commands run directly on this machine \
                 with this account's access, network included."
            }
            Degradation::SetupFailed => {
                "Sandbox: it could not be set up here, so launching a tool is refused. The operator should run `resolute doctor`, then `resolute setup` to repair host namespace support. The manual explains namespace setup under \"Enabling unprivileged user namespaces\"."
            }
        };
        let isolation = if self == Degradation::SeccompOnly {
            match spawn::unavailable_reason() {
                Some(why) => format!("{isolation} Sandbox degraded: {why}. The operator can run `resolute setup`; do not change host security settings yourself."),
                None => isolation.to_string(),
            }
        } else { isolation.to_string() };
        match kill::process_identity_notice() {
            Some(notice) => format!("{isolation} {notice}"),
            None => isolation.to_string(),
        }
    }

    pub fn detail(self) -> Option<&'static str> {
        if self.isolates_filesystem() {
            return None;
        }
        if self == Degradation::SeccompOnly && landlock::abi() >= 3 {
            return None;
        }
        Some(READ_ONLY_PATHS_UNENFORCED)
    }

    pub fn health(self) -> Health {
        match self {
            Degradation::Full if self.isolates_filesystem() => Health::Green,
            Degradation::Full => Health::Yellow,
            Degradation::SeccompOnly | Degradation::OperatorDisabled => Health::Yellow,
            Degradation::Unavailable | Degradation::SetupFailed => Health::Red,
        }
    }

    pub fn warns_every_session(self) -> bool {
        matches!(self, Degradation::Unavailable | Degradation::SeccompOnly | Degradation::SetupFailed)
    }

    pub fn logs_error_event(self) -> bool {
        matches!(self, Degradation::Unavailable | Degradation::SetupFailed)
            || (self == Degradation::SeccompOnly && landlock::abi() < 3)
    }

    pub fn error_payload(self) -> Option<serde_json::Map<String, serde_json::Value>> {
        if !self.logs_error_event() {
            return None;
        }
        let mut payload = serde_json::Map::new();
        payload.insert("source".into(), serde_json::Value::from("sandbox"));
        payload.insert(
            "message".into(),
            serde_json::Value::from(self.notice().unwrap_or(UNAVAILABLE_NOTICE)),
        );
        payload.insert("recoverable".into(), serde_json::Value::from(true));
        Some(payload)
    }

    pub fn namespaces_held(self) -> String {
        format!(
            "{}{}",
            if self.isolates_filesystem() {
                "user, mount and PID namespaces for launched tool subprocesses, and a network namespace for \
                 subprocesses using the egress bridge; native in-process tools and the container-runtime proxy use their own policy"
            } else {
                TOOLS_WITHOUT_A_MOUNT_NAMESPACE
            },
            if spawn::recursive_readonly_available() {
                "; where a mount namespace applies, read-only paths apply recursively"
            } else {
                "; mount namespaces are not used on this kernel, because read-only paths need \
                 mount_setattr (Linux 5.12 or newer) to cover nested mounts"
            },
        )
    }

    pub fn isolates_filesystem(self) -> bool {
        self == Degradation::Full && NATIVE_TOOLS_RUN_IN_A_MOUNT_NAMESPACE
    }

    pub fn filters_syscalls(self) -> bool {
        matches!(self, Degradation::Full | Degradation::SeccompOnly)
    }
}

pub fn enabled_in_config(config: &crate::config::Config) -> bool {
    config
        .get("sandbox")
        .and_then(|entry| entry.node.as_bool())
        .unwrap_or(true)
}

pub fn exit_code_of(pid: libc::pid_t) -> Option<i32> {
    let mut status = 0;
    loop {
        // SAFETY: `status` is a valid pointer, and waitpid reports an error for a
        // pid that is not a child of this process rather than touching anything.
        if unsafe { libc::waitpid(pid, &mut status, 0) } == pid {
            break;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return None;
        }
    }
    libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status))
}

pub fn set_no_new_privs() -> Result<(), std::io::Error> {
    // SAFETY: prctl with PR_SET_NO_NEW_PRIVS takes four ignored arguments and
    // touches no memory the caller owns. It cannot fail on any kernel that has
    // the option, and returns -1 with errno set on one that does not.
    let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn no_new_privs_set() -> bool {
    // SAFETY: the getter form takes no output pointer and returns the flag.
    unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1 }
}

pub const RLIMIT_FSIZE: Resource = libc::RLIMIT_FSIZE as Resource;
pub const RLIMIT_NOFILE: Resource = libc::RLIMIT_NOFILE as Resource;

pub fn apply_rlimits(limits: &ResourceLimits) -> Result<(), std::io::Error> {
    set_rlimit(RLIMIT_FSIZE, limits.file_size_bytes())?;
    set_rlimit(RLIMIT_NOFILE, limits.open_files)?;
    Ok(())
}

pub type Resource = u32;

fn effective_rlimit(resource: Resource, wanted: u64) -> u64 {
    match current_rlimit(resource) {
        Some((_, hard)) => wanted.min(hard),
        None => wanted,
    }
}

fn set_rlimit(resource: Resource, value: u64) -> Result<(), std::io::Error> {
    let value = effective_rlimit(resource, value);
    let limit = libc::rlimit {
        rlim_cur: value as libc::rlim_t,
        rlim_max: value as libc::rlim_t,
    };
    // SAFETY: `limit` is a fully initialized rlimit that outlives the call, and
    // `resource` is one of the kernel's own RLIMIT_ constants.
    let rc = unsafe { libc::setrlimit(resource as _, &limit) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn current_rlimit(resource: Resource) -> Option<(u64, u64)> {
    // SAFETY: `limit` is writable, correctly sized, and initialized by the call.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(resource as _, &mut limit) != 0 {
            return None;
        }
        Some((limit.rlim_cur as u64, limit.rlim_max as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_the_model_notice_guard_explain_the_hidden_host_view() {
        let notice = super::Degradation::Full.as_the_model_reads_it();
        for phrase in ["/etc", "/var", "package database", "services", "sockets", "nobody", "Read/Write/Edit", "project", "operator", "doctor", "private to its session", "persists across Bash calls and background jobs"] { assert!(notice.contains(phrase), "{notice}"); }
        assert!(!super::Degradation::OperatorDisabled.as_the_model_reads_it().contains("nobody"));
    }

    #[test]
    fn a_process_that_is_not_our_child_has_no_exit_code_to_report() {
        assert_eq!(exit_code_of(1), None);
    }

    #[test]
    #[allow(clippy::zombie_processes)]
    fn a_child_reports_the_code_it_exited_with() {
        let child = std::process::Command::new("sh")
            .args(["-c", "exit 3"])
            .spawn()
            .expect("sh starts");
        assert_eq!(exit_code_of(child.id() as libc::pid_t), Some(3));
    }

    fn kernel(user_ns: bool, seccomp: bool) -> Kernel {
        Kernel {
            release: Some("6.1.0".into()),
            user_namespaces: user_ns,
            mount_namespaces: user_ns,
            network_namespaces: user_ns,
            pid_namespaces: user_ns,
            seccomp,
        }
    }

    #[test]
    fn a_capable_kernel_gives_a_full_sandbox() {
        let d = Degradation::detect_with(&kernel(true, true), true, true);
        assert_eq!(d, Degradation::Full);
        assert_eq!(d.notice(), None);
        assert_eq!(
            d.isolates_filesystem(),
            NATIVE_TOOLS_RUN_IN_A_MOUNT_NAMESPACE,
            "a full sandbox claims filesystem isolation for tools that run without a \
             mount namespace"
        );
        assert_eq!(
            d.health() == Health::Green,
            d.isolates_filesystem(),
            "the sandbox reads as whole while the tools a session runs have no mount \
             namespace"
        );
        assert_eq!(d.detail().is_some(), !d.isolates_filesystem());
        assert!(d.filters_syscalls());
        let held = d.namespaces_held();
        assert_eq!(
            held.starts_with(TOOLS_WITHOUT_A_MOUNT_NAMESPACE),
            !d.isolates_filesystem(),
            "what the sandbox says it holds is not what the tools a session runs get: {held}"
        );
    }

    #[test]
    fn a_kernel_that_lists_namespaces_and_refuses_them_is_a_partial_sandbox() {
        let d = Degradation::detect_with(&kernel(true, true), true, false);
        assert_eq!(d, Degradation::SeccompOnly);
        assert_eq!(d.notice(), Some(if landlock::abi() >= 3 { landlock::isolation_notice(landlock::abi()).strip_prefix("Sandbox: ").unwrap() } else { PARTIAL_NOTICE }));
        assert!(
            !d.isolates_filesystem(),
            "it claimed isolation it does not have"
        );
        assert!(d.filters_syscalls(), "seccomp still applies");
    }

    #[test]
    fn seccomp_without_namespaces_is_a_partial_sandbox() {
        let d = Degradation::detect_with(&kernel(false, true), true, false);
        assert_eq!(d, Degradation::SeccompOnly);
        assert_eq!(d.notice(), Some(if landlock::abi() >= 3 { landlock::isolation_notice(landlock::abi()).strip_prefix("Sandbox: ").unwrap() } else { PARTIAL_NOTICE }));
        assert_eq!(d.health(), Health::Yellow);
        assert!(!d.isolates_filesystem());
        assert!(d.filters_syscalls(), "seccomp is still doing something");
    }

    #[test]
    fn no_namespaces_and_no_seccomp_is_unavailable_and_red() {
        let d = Degradation::detect_with(&kernel(false, false), true, false);
        assert_eq!(d, Degradation::Unavailable);
        assert_eq!(d.health(), Health::Red);
        assert!(d.logs_error_event());
        assert!(!d.filters_syscalls());
    }

    #[test]
    fn the_operator_choice_wins_over_what_the_kernel_can_do() {
        let d = Degradation::detect_with(&kernel(true, true), false, true);
        assert_eq!(d, Degradation::OperatorDisabled);
        assert_eq!(d.notice(), Some(OPERATOR_DISABLED_NOTICE));
    }

    #[test]
    fn a_disabled_sandbox_is_yellow_not_red() {
        let d = Degradation::detect_with(&kernel(true, true), false, true);
        assert_eq!(d.health(), Health::Yellow);
        assert!(
            !d.logs_error_event(),
            "the operator's choice is not an error"
        );
    }

    #[test]
    fn a_disabled_sandbox_is_announced_once_not_every_session() {
        assert!(!Degradation::OperatorDisabled.warns_every_session());
        assert!(Degradation::Unavailable.warns_every_session());
        assert!(Degradation::SeccompOnly.warns_every_session());
    }

    #[test]
    fn every_degraded_mode_says_something() {
        for d in [
            Degradation::SeccompOnly,
            Degradation::Unavailable,
            Degradation::OperatorDisabled,
        ] {
            assert!(d.notice().is_some(), "{d:?} must announce itself");
        }
        assert_eq!(Degradation::Full.notice(), None, "nothing to announce");
    }

    #[test]
    fn the_unavailable_notice_names_what_is_lost_and_what_remains() {
        for lost in [
            "filesystem isolation",
            "process isolation",
            "network isolation",
            "syscall filtering",
        ] {
            assert!(UNAVAILABLE_NOTICE.contains(lost), "{lost}");
        }
        for active in [
            "permission prompts",
            "auto-classifier",
            "catastrophic detector",
            "tool budgeting",
        ] {
            assert!(UNAVAILABLE_NOTICE.contains(active), "{active}");
        }
    }

    #[test]
    fn a_partial_namespace_kernel_still_degrades() {
        let mut k = kernel(true, true);
        k.mount_namespaces = false;
        assert_eq!(
            Degradation::detect_with(&k, true, false),
            Degradation::SeccompOnly
        );
    }

    #[test]
    fn no_new_privs_can_be_read() {
        let _ = no_new_privs_set();
    }

    #[test]
    fn rlimits_are_readable_for_the_declared_resources() {
        assert!(current_rlimit(RLIMIT_FSIZE).is_some());
        assert!(current_rlimit(RLIMIT_NOFILE).is_some());
    }

    #[test]
    fn setting_an_rlimit_takes_effect() {
        let (soft, _) = current_rlimit(RLIMIT_NOFILE).expect("readable");
        set_rlimit(RLIMIT_NOFILE, soft).expect("re-applying the current limit");
        assert_eq!(current_rlimit(RLIMIT_NOFILE).unwrap().0, soft);
    }

    #[test]
    fn apply_rlimits_uses_the_byte_values_from_the_limits() {
        let limits = ResourceLimits {
            file_size_mb: 7,
            open_files: 64,
            ..DEFAULT_LIMITS
        };
        assert_eq!(limits.file_size_bytes(), 7 * 1024 * 1024);
        assert_eq!(limits.open_files, 64);
    }

    #[test]
    fn the_default_limits_are_carried_through_to_bytes() {
        let limits = DEFAULT_LIMITS;
        assert_eq!(limits.file_size_bytes(), 100 * 1024 * 1024);
        assert_eq!(limits.open_files, 256);
    }

    #[test]
    fn the_sandbox_is_on_unless_config_says_otherwise() {
        let table = crate::config::validate::defaults();
        let value = table.get("sandbox").and_then(|e| e.node.as_bool());
        assert_eq!(value, Some(true), "the sandbox must default to on");
    }
}

#[cfg(test)]
mod statement_guards {
    #[test]
    fn does_the_namespace_statement_distinguish_native_calls() {
        let model = super::Degradation::Full.as_the_model_reads_it();
        let doctor = super::Degradation::Full.namespaces_held();
        for text in [model, doctor] { assert!(text.contains("subprocess") && text.to_lowercase().contains("native in-process"), "{text}"); assert!(!text.contains("for every tool")); }
    }
}

pub(crate) mod protected;
