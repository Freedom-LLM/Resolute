pub static BLOCKED_SYSCALLS: &[(&str, &str)] = &[
    (
        "ptrace",
        "Process inspection/manipulation. Can read other processes' memory.",
    ),
    (
        "mount",
        "Filesystem mounting. Can remount to escape isolation.",
    ),
    (
        "umount",
        "Filesystem mounting. Can remount to escape isolation.",
    ),
    (
        "umount2",
        "Filesystem mounting. Can remount to escape isolation.",
    ),
    ("reboot", "System reboot."),
    ("kexec_load", "Kernel replacement."),
    ("kexec_file_load", "Kernel replacement."),
    ("init_module", "Kernel module manipulation."),
    ("finit_module", "Kernel module manipulation."),
    ("delete_module", "Kernel module manipulation."),
    ("setns", "Join another namespace. Escape mechanism."),
    (
        "unshare",
        "Create new namespace. Escape mechanism. Blocks container creation inside \
         the sandbox (use the Orchestrate tool instead).",
    ),
    ("keyctl", "Kernel keyring manipulation. Credential theft."),
    ("add_key", "Kernel keyring manipulation. Credential theft."),
    (
        "request_key",
        "Kernel keyring manipulation. Credential theft.",
    ),
    ("bpf", "eBPF programs. Kernel-level code execution."),
    (
        "perf_event_open",
        "Performance monitoring. Can read kernel data.",
    ),
    (
        "lookup_dcookie",
        "Kernel debug interface. Information leak.",
    ),
    ("kcmp", "Kernel comparison. Information leak."),
    ("move_mount", "New mount API. Mount manipulation."),
    ("open_tree", "New mount API. Mount manipulation."),
    ("fsopen", "New mount API. Mount manipulation."),
    ("fsconfig", "New mount API. Mount manipulation."),
    ("fsmount", "New mount API. Mount manipulation."),
    ("fspick", "New mount API. Mount manipulation."),
    ("mount_setattr", "New mount API. Mount manipulation."),
    (
        "pivot_root",
        "Filesystem root manipulation. Escape mechanism.",
    ),
    ("chroot", "Filesystem root manipulation. Escape mechanism."),
    ("userfaultfd", "User-managed faults can bypass ordinary memory access mediation."),
    ("process_vm_readv", "Cross-process memory reads."),
    ("process_vm_writev", "Cross-process memory writes."),
    ("pidfd_getfd", "Duplicates descriptors from another process."),
    ("open_by_handle_at", "Opens filesystem objects outside path mediation."),
    ("io_uring_setup", "Asynchronous operations can bypass syscall mediation."),
    ("io_uring_enter", "Asynchronous operations can bypass syscall mediation."),
    ("io_uring_register", "Asynchronous operations can bypass syscall mediation."),
];

pub fn block_reason(syscall: &str) -> Option<&'static str> {
    BLOCKED_SYSCALLS
        .iter()
        .find(|(name, _)| *name == syscall)
        .map(|(_, why)| *why)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnViolation {
    SoftError,
    Kill,
}

pub static KILLED_SYSCALLS: &[&str] = &[
    "mount",
    "umount",
    "umount2",
    "setns",
    "unshare",
    "init_module",
    "finit_module",
    "delete_module",
    "kexec_load",
    "kexec_file_load",
    "reboot",
];

pub fn on_violation(syscall: &str) -> OnViolation {
    if KILLED_SYSCALLS.contains(&syscall) {
        OnViolation::Kill
    } else {
        OnViolation::SoftError
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountKind {
    Bind,
    Tmpfs,
    Proc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mount {
    pub path: &'static str,
    pub kind: MountKind,
    pub access: Access,
}

pub static ALWAYS_MOUNTED: &[Mount] = &[
    Mount {
        path: PROJECT_DIR,
        kind: MountKind::Bind,
        access: Access::ReadWrite,
    },
    Mount {
        path: "/tmp",
        kind: MountKind::Tmpfs,
        access: Access::ReadWrite,
    },
    Mount {
        path: "/proc",
        kind: MountKind::Proc,
        access: Access::ReadOnly,
    },
    Mount {
        path: "/dev/null",
        kind: MountKind::Bind,
        access: Access::ReadOnly,
    },
    Mount {
        path: "/dev/zero",
        kind: MountKind::Bind,
        access: Access::ReadOnly,
    },
    Mount {
        path: "/dev/urandom",
        kind: MountKind::Bind,
        access: Access::ReadOnly,
    },
];

pub const PROJECT_DIR: &str = "<project>";

pub fn the_scratch_bash_declares() -> impl Iterator<Item = &'static str> {
    ALWAYS_MOUNTED.iter().filter_map(|mount| {
        (mount.access == Access::ReadWrite && mount.path != PROJECT_DIR).then_some(mount.path)
    })
}

pub fn declared_as_scratch(resolved: &std::path::Path) -> bool {
    the_scratch_bash_declares().any(|declared| resolved.starts_with(declared))
}

pub static RUNTIME_ENVIRONMENT: &[&str] = &[
    "COLORTERM",
    "HOME",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "NO_COLOR",
    "PATH",
    "RESOLUTE_HOME",
    "SHELL",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
    "TERM",
    "TMPDIR",
    "TZ",
    "USER",
];

pub fn the_environment_a_server_receives(
    declared: &std::collections::BTreeMap<String, String>,
    works_in: Option<&std::path::Path>,
) -> std::collections::BTreeMap<String, String> {
    let pass_through = super::environment::pass_through_for(works_in);
    let mut given = std::collections::BTreeMap::new();
    for (name, value) in super::environment::given_to_a_tool(&pass_through) {
        if let (Ok(name), Ok(value)) = (name.into_string(), value.into_string()) {
            let value = if name == "PATH" { a_path_that_leaves_the_project_out(&value, works_in, std::env::var_os("HOME").as_deref().map(std::path::Path::new)) } else { value };
            given.insert(name, value);
        }
    }
    for (key, value) in declared {
        given.insert(key.clone(), value.clone());
    }
    given
}

pub fn configured_process_directory(configured: Option<&str>) -> Result<std::path::PathBuf, String> {
    let path = std::path::Path::new(configured.unwrap_or("/"));
    if !path.is_absolute() || !path.is_dir() {
        return Err(format!("The configured process was not started: working_directory `{}` must name an existing absolute directory. The operator supplies that directory in their configuration, or removes working_directory to use `/`. Manual: MCP. Manual: Hooks.", path.display()));
    }
    path.canonicalize().map_err(|why| format!("The configured process was not started: working_directory `{}` cannot be resolved: {why}. The operator repairs the directory or removes working_directory to use `/`. Manual: MCP. Manual: Hooks.", path.display()))
}

#[cfg(test)]
fn the_environment_a_configured_process_receives(
    declared: &std::collections::BTreeMap<String, String>,
    works_in: Option<&std::path::Path>,
    effective_directory: &std::path::Path,
) -> std::collections::BTreeMap<String, String> {
    the_environment_a_configured_process_receives_with_rights(declared, works_in, effective_directory, None)
}

pub(crate) fn the_environment_a_configured_process_receives_with_rights(
    declared: &std::collections::BTreeMap<String, String>,
    works_in: Option<&std::path::Path>,
    effective_directory: &std::path::Path,
    rights: Option<&crate::session::turn::SessionGrants>,
) -> std::collections::BTreeMap<String, String> {
    let grants = rights.map(crate::session::turn::SessionGrants::configured_launch_rights).unwrap_or_else(|| {
        let config = crate::config::held::held_now().map(|(_, config)| config)
            .or_else(|| crate::config::held::for_the_session(works_in.unwrap_or_else(|| std::path::Path::new("."))).ok());
        config.as_ref().map(crate::sandbox::grants::standing_from_layered).unwrap_or_default()
    });
    let tools = grants.iter().map(|grant| grant.tool.clone()).collect::<std::collections::BTreeSet<_>>();
    let mut writable = super::run::declared_writable_roots();
    for tool in tools {
        writable.extend(crate::sandbox::grants::paths_granted_to(&tool, grants.iter()).into_iter()
            .filter(|mount| mount.access == crate::sandbox::spawn::Access::ReadWrite).map(|mount| mount.source));
    }
    writable.extend(super::netns::session_scratch());
    let writable = writable.into_iter().filter_map(|path| path.canonicalize().ok()).collect::<Vec<_>>();
    let outside_writable = |path: &std::path::Path| !writable.iter().any(|root| path.starts_with(root) || root.starts_with(path));
    let mut given = the_environment_a_server_receives(declared, works_in);
    if works_in.and_then(|project| project.canonicalize().ok()).is_some_and(|project| effective_directory.starts_with(project)) {
        given.insert("PYTHONSAFEPATH".to_string(), "1".to_string());
    }
    let project = works_in.map(std::path::Path::canonicalize).transpose();
    let has_trusted_node_path = given.get_mut("NODE_PATH").is_some_and(|paths| {
        *paths = project.as_ref().map(|project| {
            let kept = std::env::split_paths(paths).filter(|entry| entry.is_absolute())
                .filter_map(|entry| entry.canonicalize().ok())
                .filter(|entry| entry.to_str().is_some() && entry.is_dir() && outside_writable(entry) && project.as_ref().is_none_or(|project| !entry.starts_with(project) && !project.starts_with(entry)));
            std::env::join_paths(kept).map(|joined| joined.to_string_lossy().into_owned()).unwrap_or_default()
        }).unwrap_or_default();
        !paths.is_empty()
    });
    let home_is_trusted = given.get("HOME").is_some_and(|home| {
        let home = std::path::Path::new(home);
        home.is_absolute() && home.is_dir() && home.canonicalize().is_ok_and(|home| outside_writable(&home)) && project.as_ref().is_ok_and(|project| {
            home.ancestors().all(|ancestor| ancestor.canonicalize().is_ok_and(|resolved| {
                project.as_ref().is_none_or(|project| !resolved.starts_with(project)) && !writable.iter().any(|root| resolved.starts_with(root))
            })) && writable.iter().all(|root| a_configured_lookup_route_stays_out_of_the_project(home, root, false)) && project.as_ref().is_none_or(|project| a_configured_lookup_route_stays_out_of_the_project(home, project, false))
                && [".node_modules", ".node_libraries"].iter().all(|name| {
                let lookup = home.join(name);
                match lookup.symlink_metadata() {
                    Err(why) if why.kind() == std::io::ErrorKind::NotFound => true,
                    Err(_) => false,
                    Ok(_) => lookup.canonicalize().is_ok_and(|resolved| {
                        outside_writable(&resolved) && writable.iter().all(|root| a_configured_lookup_route_stays_out_of_the_project(&lookup, root, false)) && project.as_ref().is_none_or(|project| !resolved.starts_with(project) && !project.starts_with(&resolved)
                            && a_configured_lookup_route_stays_out_of_the_project(&lookup, project, false))
                    }),
                }
            })
        })
    });
    if !has_trusted_node_path || !home_is_trusted {
        let options = given.entry("NODE_OPTIONS".to_string()).or_default();
        if !options.is_empty() { options.push(' '); }
        options.push_str("--no-global-search-paths");
    }
    given
}

pub fn configured_process_failure(why: String, setting: &str) -> String {
    format!("{why}. The operator can use absolute paths for installed code, or set `{setting}` to an existing absolute trusted directory in their Resolute configuration. Remove that setting to use `/`. Inherited PATH and HOME lookup routes must not follow links through the project. For Node module lookup failures, the operator supplies existing absolute NODE_PATH directories with UTF-8 resolved names outside and not containing the project, agent scratch, or any directory writable through a current grant, and an existing absolute HOME whose path does not enter those directories and whose global module folders neither enter nor contain them, and removes an explicitly declared --no-global-search-paths from NODE_OPTIONS when that lookup is intended. Otherwise global module lookup stays disabled through NODE_OPTIONS; that guard requires Node 16.10 or newer, so the operator upgrades an older configured runtime. Manual: MCP. Manual: Hooks.")
}

fn a_configured_lookup_route_stays_out_of_the_project(path: &std::path::Path, project: &std::path::Path, allow_missing: bool) -> bool {
    if !path.is_absolute() { return false; }
    let mut remaining: std::collections::VecDeque<_> = path.components().map(|part| part.as_os_str().to_os_string()).collect();
    let mut at = std::path::PathBuf::new();
    let mut links = 0;
    while let Some(part) = remaining.pop_front() {
        match part.to_str() {
            Some("/") => at = std::path::PathBuf::from("/"),
            Some("..") => { at.pop(); }
            Some(".") => continue,
            _ => at.push(part),
        }
        if at.starts_with(project) { return false; }
        let metadata = match std::fs::symlink_metadata(&at) {
            Ok(metadata) => metadata,
            Err(why) if allow_missing && why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        };
        if metadata.is_symlink() {
            if links == 40 { return false; }
            links += 1;
            let target = match std::fs::read_link(&at) { Ok(target) => target, Err(_) => return false };
            at.pop();
            for part in target.components().rev() {
                remaining.push_front(part.as_os_str().to_os_string());
            }
        } else if !metadata.is_dir() && !remaining.is_empty() {
            return false;
        }
    }
    true
}

fn a_path_that_leaves_the_project_out(path: &str, works_in: Option<&std::path::Path>, home: Option<&std::path::Path>) -> String {
    let home = home.map(|home| home.canonicalize().unwrap_or_else(|_| home.to_path_buf()));
    let project = works_in.map(|project| (project.to_path_buf(), project.canonicalize().unwrap_or_else(|_| project.to_path_buf())))
        .filter(|(_, resolved)| home.as_ref().is_none_or(|home| !home.starts_with(resolved)));
    let kept = std::env::split_paths(path).filter(|entry| entry.is_absolute()).filter(|entry| project.as_ref().is_none_or(|(written, resolved)| {
        !entry.starts_with(written) && !entry.canonicalize().unwrap_or_else(|_| entry.clone()).starts_with(resolved)
            && a_configured_lookup_route_stays_out_of_the_project(entry, resolved, true)
    }));
    std::env::join_paths(kept).map(|joined| joined.to_string_lossy().into_owned()).unwrap_or_default()
}

pub static RETAINED_CAPABILITIES: &[&str] = &["CAP_NET_BIND_SERVICE"];

pub static EXPLICITLY_DROPPED_CAPABILITIES: &[&str] = &[
    "CAP_SYS_ADMIN",
    "CAP_SYS_PTRACE",
    "CAP_NET_RAW",
    "CAP_NET_ADMIN",
    "CAP_DAC_OVERRIDE",
    "CAP_FOWNER",
    "CAP_SETUID",
    "CAP_SETGID",
];

pub fn is_retained(capability: &str) -> bool {
    RETAINED_CAPABILITIES.contains(&capability)
}

const CAPABILITY_NUMBERS: &[(&str, u32)] = &[
    ("CAP_DAC_OVERRIDE", 1),
    ("CAP_FOWNER", 3),
    ("CAP_SETGID", 6),
    ("CAP_SETUID", 7),
    ("CAP_NET_BIND_SERVICE", 10),
    ("CAP_NET_ADMIN", 12),
    ("CAP_NET_RAW", 13),
    ("CAP_SYS_PTRACE", 19),
    ("CAP_SYS_ADMIN", 21),
];

pub fn retained_capability_mask() -> u64 {
    CAPABILITY_NUMBERS
        .iter()
        .filter(|(name, _)| is_retained(name))
        .fold(0, |mask, (_, number)| mask | (1u64 << number))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceLimits {
    pub cpu_percent: u32,
    pub memory_mb: u64,
    pub wall_time_secs: u64,
    pub max_processes: u64,
    pub file_size_mb: u64,
    pub open_files: u64,
}

pub const DEFAULT_LIMITS: ResourceLimits = ResourceLimits {
    cpu_percent: 100,
    memory_mb: 512,
    wall_time_secs: super::kill::TOOL_WALL_TIME.as_secs(),
    max_processes: 100,
    file_size_mb: 100,
    open_files: 256,
};

pub const RESOURCE_LIMIT_ERROR: &str = "resource_limit_exceeded";

impl ResourceLimits {
    pub fn memory_bytes(&self) -> u64 {
        self.memory_mb * 1024 * 1024
    }

    pub fn file_size_bytes(&self) -> u64 {
        self.file_size_mb * 1024 * 1024
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_hook_or_server_finds_no_program_by_bare_name_inside_its_project_or_a_relative_folder() {
        let project = crate::storage::scratch::root().join(format!("server-path-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(project.join(".venv/bin")).unwrap();
        let outside = std::path::PathBuf::from("/usr/bin");
        let inherited = format!("{}:{}::bin:.:{}/../{}/.venv/bin", project.join(".venv/bin").display(), outside.display(), project.display(), project.file_name().unwrap().to_string_lossy());
        let kept = a_path_that_leaves_the_project_out(&inherited, Some(&project), Some(std::path::Path::new("/nonexistent-home")));
        let anywhere = a_path_that_leaves_the_project_out(&inherited, None, None);
        std::fs::remove_dir_all(&project).unwrap();
        assert_eq!(kept, outside.display().to_string(), "a hook or MCP server would look up a bare program name in its project or a relative folder, where a confined tool can plant one: {kept}");
        assert!(anywhere.contains(".venv/bin") && !anywhere.split(':').any(|entry| entry.is_empty() || !entry.starts_with('/')), "the control failed: with no project, an absolute folder was dropped or a relative one kept: {anywhere}");
        let first = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).find(|entry| entry.is_absolute() && entry.is_dir()).expect("the control failed: this test runs with no absolute PATH folder");
        let received = |works_in: Option<&std::path::Path>| the_environment_a_server_receives(&Default::default(), works_in).get("PATH").cloned().unwrap_or_default();
        assert!(std::env::split_paths(&received(None)).any(|entry| entry == first), "the control failed: the server's PATH lost {} with no project", first.display());
        assert!(!std::env::split_paths(&received(Some(&first))).any(|entry| entry.starts_with(&first)), "a server working in {} still received that folder on its PATH", first.display());
    }

    #[test]
    fn a_session_whose_project_holds_home_keeps_the_home_folders_on_a_server_path() {
        let project = crate::storage::scratch::root().join(format!("server-path-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(project.join("op/.local/bin")).unwrap();
        let home_bin = project.join("op/.local/bin");
        let inherited = format!("{}:/usr/bin", home_bin.display());
        let at_home = a_path_that_leaves_the_project_out(&inherited, Some(&project.join("op")), Some(&project.join("op")));
        let above_home = a_path_that_leaves_the_project_out(&inherited, Some(&project), Some(&project.join("op")));
        let beside_home = a_path_that_leaves_the_project_out(&inherited, Some(&project), Some(std::path::Path::new("/nonexistent-home")));
        std::fs::remove_dir_all(&project).unwrap();
        assert_eq!(beside_home, "/usr/bin", "the control failed: a folder inside a project that does not hold home was kept: {beside_home}");
        assert_eq!((at_home.as_str(), above_home.as_str()), (inherited.as_str(), inherited.as_str()), "a session working in home, or in a folder holding it, lost the operator's own program folders, so a hook or server named by bare name no longer starts");
    }

    #[test]
    fn every_syscall_declared_blocked_is_blocked() {
        for name in [
            "ptrace",
            "mount",
            "umount",
            "umount2",
            "reboot",
            "kexec_load",
            "kexec_file_load",
            "init_module",
            "finit_module",
            "delete_module",
            "setns",
            "unshare",
            "keyctl",
            "add_key",
            "request_key",
            "bpf",
            "perf_event_open",
            "lookup_dcookie",
            "kcmp",
            "move_mount",
            "open_tree",
            "fsopen",
            "fsconfig",
            "fsmount",
            "fspick",
            "mount_setattr",
            "pivot_root",
            "chroot",
        ] {
            assert!(
                block_reason(name).is_some(),
                "{name} should be blocked, with a stated reason"
            );
        }
        assert_eq!(BLOCKED_SYSCALLS.len(), 36);
    }

    #[test]
    fn the_blacklist_leaves_ordinary_work_alone() {
        for name in [
            "read",
            "write",
            "openat",
            "close",
            "mmap",
            "brk",
            "clone",
            "execve",
            "fork",
            "socket",
            "connect",
            "sendto",
            "recvfrom",
            "futex",
            "stat",
            "fstat",
            "getdents64",
            "pipe2",
            "epoll_wait",
            "rt_sigaction",
        ] {
            assert!(block_reason(name).is_none(), "{name} must not be blocked");
        }
    }

    #[test]
    fn no_syscall_is_listed_twice_with_different_reasons() {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (name, _) in BLOCKED_SYSCALLS {
            assert!(seen.insert(name), "{name} listed twice");
        }
    }

    #[test]
    fn the_escape_mechanisms_are_all_covered() {
        for name in ["setns", "unshare", "pivot_root", "chroot"] {
            assert!(
                block_reason(name).unwrap().contains("Escape mechanism"),
                "{name}"
            );
        }
    }

    #[test]
    fn the_mount_layout_matches_the_declared_table() {
        let paths: Vec<&str> = ALWAYS_MOUNTED.iter().map(|m| m.path).collect();
        assert_eq!(
            paths,
            vec![
                PROJECT_DIR,
                "/tmp",
                "/proc",
                "/dev/null",
                "/dev/zero",
                "/dev/urandom"
            ]
        );
    }

    #[test]
    fn only_the_project_directory_and_tmp_are_writable() {
        for mount in ALWAYS_MOUNTED {
            let expected = if mount.path == PROJECT_DIR || mount.path == "/tmp" {
                Access::ReadWrite
            } else {
                Access::ReadOnly
            };
            assert_eq!(mount.access, expected, "{}", mount.path);
        }
    }

    #[test]
    fn tmp_is_a_tmpfs_so_it_dies_with_the_session() {
        let tmp = ALWAYS_MOUNTED.iter().find(|m| m.path == "/tmp").unwrap();
        assert_eq!(tmp.kind, MountKind::Tmpfs);
    }

    #[test]
    fn proc_is_mounted_read_only() {
        let proc = ALWAYS_MOUNTED.iter().find(|m| m.path == "/proc").unwrap();
        assert_eq!(proc.kind, MountKind::Proc);
        assert_eq!(proc.access, Access::ReadOnly);
    }

    #[test]
    fn nothing_outside_the_layout_is_mounted() {
        for path in ["/etc", "/home", "/root", "/usr", "/var", "/dev/mem", "/sys"] {
            assert!(
                !ALWAYS_MOUNTED.iter().any(|m| m.path == path),
                "{path} must not be mounted by default"
            );
        }
    }

    #[test]
    fn exactly_one_capability_is_retained() {
        assert_eq!(RETAINED_CAPABILITIES, &["CAP_NET_BIND_SERVICE"]);
        assert!(is_retained("CAP_NET_BIND_SERVICE"));
    }

    #[test]
    fn every_declared_dangerous_capability_is_dropped() {
        for cap in [
            "CAP_SYS_ADMIN",
            "CAP_SYS_PTRACE",
            "CAP_NET_RAW",
            "CAP_NET_ADMIN",
            "CAP_DAC_OVERRIDE",
            "CAP_FOWNER",
            "CAP_SETUID",
            "CAP_SETGID",
        ] {
            assert!(!is_retained(cap), "{cap} must be dropped");
            assert!(EXPLICITLY_DROPPED_CAPABILITIES.contains(&cap));
        }
    }

    #[test]
    fn no_capability_is_both_retained_and_dropped() {
        for cap in RETAINED_CAPABILITIES {
            assert!(!EXPLICITLY_DROPPED_CAPABILITIES.contains(cap), "{cap}");
        }
    }

    #[test]
    fn the_resource_defaults_match_the_declared_table() {
        assert_eq!(DEFAULT_LIMITS.cpu_percent, 100);
        assert_eq!(DEFAULT_LIMITS.memory_mb, 512);
        assert_eq!(DEFAULT_LIMITS.wall_time_secs, 30);
        assert_eq!(DEFAULT_LIMITS.max_processes, 100);
        assert_eq!(DEFAULT_LIMITS.file_size_mb, 100);
        assert_eq!(DEFAULT_LIMITS.open_files, 256);
    }

    #[test]
    fn byte_conversions_are_mebibytes() {
        assert_eq!(DEFAULT_LIMITS.memory_bytes(), 512 * 1024 * 1024);
        assert_eq!(DEFAULT_LIMITS.file_size_bytes(), 100 * 1024 * 1024);
    }

    #[test]
    fn every_capability_this_policy_names_has_a_number_the_drop_can_use() {
        for name in RETAINED_CAPABILITIES
            .iter()
            .chain(EXPLICITLY_DROPPED_CAPABILITIES.iter())
        {
            assert!(
                CAPABILITY_NUMBERS.iter().any(|(n, _)| n == name),
                "{name} is named by the policy and has no kernel number here, so \
                 `drop_capabilities` cannot act on it"
            );
        }
        assert_eq!(retained_capability_mask(), 1 << 10);
        for name in EXPLICITLY_DROPPED_CAPABILITIES {
            let number = CAPABILITY_NUMBERS
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, number)| *number)
                .expect("checked above");
            assert!(
                retained_capability_mask() & (1u64 << number) == 0,
                "{name} survives the drop and is named as dropped"
            );
        }
    }

    #[test]
    fn the_resource_error_string_is_the_declared_one() {
        assert_eq!(RESOURCE_LIMIT_ERROR, "resource_limit_exceeded");
    }
    pub(crate) struct ConfiguredNodePaths {
        pub(crate) root: std::path::PathBuf,
    }

    impl Drop for ConfiguredNodePaths {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
    }

    impl ConfiguredNodePaths {
        pub(crate) fn new() -> Option<Self> {
            let scratch = crate::storage::scratch::root();
            let fixtures = std::env::var_os("RESOLUTE_TEST_FIXTURES").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
            if crate::sandbox::disk::free_bytes_near(&scratch).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR || crate::sandbox::disk::free_bytes_near(&fixtures).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
                crate::enforcement::stood_down("configured Node path fixtures", Some("the fixture disk is below the test write floor; the operator must free space before measuring"), "this filtered library gate after the operator frees fixture space");
                return None;
            }
            match std::process::Command::new("node").arg("--version").env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).output() {
                Ok(output) => assert!(output.status.success(), "the Node startup control failed: {output:?}"),
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {
                    crate::enforcement::stood_down("configured Node module lookup", Some("Node is not installed; the operator installs a supported Node runtime before measuring"), "this filtered library gate after the operator installs Node");
                    return None;
                }
                Err(why) => panic!("the Node startup control failed: {why}"),
            }
            let root = fixtures.join(format!("configured-node-paths-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            let fixture = Self { root: root.canonicalize().unwrap() };
            assert!(!fixture.root.starts_with(scratch.canonicalize().unwrap()));
            for directory in ["project/node_modules", "project/.node_modules", "installed/modules", "home"] {
                std::fs::create_dir_all(fixture.root.join(directory)).unwrap();
            }
            for (path, contents) in [
                ("package.json", r#"{"type":"commonjs"}"#),
                ("module-file", "module.exports = 0;"),
                ("installed/modules/configured_path_installed.js", "module.exports = 'installed';"),
                ("project/node_modules/configured_path_project.js", "module.exports = 'project';"),
                ("project/.node_modules/configured_path_home.js", "module.exports = 'home';"),
            ] {
                std::fs::write(fixture.root.join(path), contents).unwrap();
            }
            std::os::unix::fs::symlink(fixture.root.join("project/node_modules"), fixture.root.join("alias")).unwrap();
            std::os::unix::fs::symlink(fixture.root.join("project"), fixture.root.join("home-alias")).unwrap();
            std::os::unix::fs::symlink(fixture.root.join("home"), fixture.root.join("project/outside")).unwrap();
            Some(fixture)
        }

        pub(crate) fn declared(&self, paths: &[std::path::PathBuf], home: &str) -> std::collections::BTreeMap<String, String> {
            std::collections::BTreeMap::from([
                ("NODE_PATH".to_string(), std::env::join_paths(paths).unwrap().to_string_lossy().into_owned()),
                ("HOME".to_string(), self.root.join(home).display().to_string()),
                ("NODE_OPTIONS".to_string(), "--no-warnings --trace-warnings".to_string()),
            ])
        }

        pub(crate) fn check(&self, environment: &std::collections::BTreeMap<String, String>, body: &str) {
            let output = std::process::Command::new("node").args(["-e", body])
                .env_clear().envs(environment).current_dir("/").output().unwrap();
            assert!(output.status.success(), "configured Node path lookup failed: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        }
    }

    #[test]
    fn configured_node_paths_reject_modules_in_a_declared_write_mount() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let modules = fixture.root.join("installed/modules");
        let declared = fixture.declared(std::slice::from_ref(&modules), "home");
        let installed = "require('node:assert').equal(require('configured_path_installed'), 'installed');";
        let excluded = "require('node:assert').throws(() => require('configured_path_installed'), error => error.code === 'MODULE_NOT_FOUND');";
        let environment = || the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        fixture.check(&environment(), installed);
        let mount = |access| crate::sandbox::spawn::Mount { approved_roots: Vec::new(), source: modules.clone(), access };
        let read = crate::sandbox::run::declare_for_this_call(vec![mount(crate::sandbox::spawn::Access::ReadOnly)]);
        fixture.check(&environment(), installed);
        drop(read);
        let write = crate::sandbox::run::declare_for_this_call(vec![mount(crate::sandbox::spawn::Access::ReadWrite)]);
        fixture.check(&environment(), excluded);
        drop(write);
        fixture.check(&environment(), installed);
    }

    #[test]
    fn configured_node_paths_hold_scratch_and_writable_home_routes() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let modules = fixture.root.join("installed/modules");
        let scratch = crate::sandbox::netns::session_scratch().unwrap().join(format!("configured-node-writable-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&scratch).unwrap();
        let scratch_fixture = ConfiguredNodePaths { root: scratch };
        let scratch = &scratch_fixture.root;
        std::fs::copy(modules.join("configured_path_installed.js"), scratch.join("configured_path_installed.js")).unwrap();
        let installed = "require('node:assert').equal(require('configured_path_installed'), 'installed');";
        let excluded = "require('node:assert').throws(() => require('configured_path_installed'), error => error.code === 'MODULE_NOT_FOUND');";
        let declared = fixture.declared(std::slice::from_ref(scratch), "home");
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), installed);
        fixture.check(&the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/")), excluded);
        drop(scratch_fixture);
        let declared = fixture.declared(std::slice::from_ref(&modules), "home");
        let mut rights = crate::session::turn::SessionGrants::default();
        let home = fixture.root.join("home");
        rights.add_session_right(crate::sandbox::grants::Grant::session("Edit", crate::sandbox::grants::Scope::new("write", format!("{}/**", home.display())), 1, "operator"));
        fixture.check(&the_environment_a_configured_process_receives_with_rights(&declared, Some(&project), std::path::Path::new("/"), Some(&rights)), excluded);
        rights.revoke_session_right_at(0);
        std::os::unix::fs::symlink(&modules, home.join(".node_modules")).unwrap();
        rights.add_session_right(crate::sandbox::grants::Grant::session("Write", crate::sandbox::grants::Scope::new("write", format!("{}/**", modules.display())), 2, "operator"));
        fixture.check(&the_environment_a_configured_process_receives_with_rights(&declared, Some(&project), std::path::Path::new("/"), Some(&rights)), excluded);
    }

    #[test]
    fn configured_node_paths_keep_authority_when_fresh_scratch_cannot_be_created() {
        let Some(root) = std::env::var_os("RESOLUTE_NODE_SCRATCH_FAILURE_FIXTURE") else {
            let Some(fixture) = ConfiguredNodePaths::new() else { return; };
            let blocked = fixture.root.join("blocked-scratch");
            std::fs::write(&blocked, "not a directory").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::policy::tests::configured_node_paths_keep_authority_when_fresh_scratch_cannot_be_created", "--nocapture"])
                .env("RESOLUTE_NODE_SCRATCH_FAILURE_FIXTURE", &fixture.root)
                .env("TMPDIR", blocked)
                .output().unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        };
        let fixture = ConfiguredNodePaths { root: std::path::PathBuf::from(root) };
        assert!(super::super::netns::session_scratch().is_err(), "the fresh scratch allocation control unexpectedly succeeded");
        let modules = fixture.root.join("installed/modules");
        let declared = fixture.declared(std::slice::from_ref(&modules), "home");
        let project = fixture.root.join("project");
        let environment = || the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        fixture.check(&environment(), "require('node:assert').equal(require('configured_path_installed'), 'installed');");
        let write = super::super::run::declare_for_this_call(vec![super::super::spawn::Mount { approved_roots: Vec::new(), source: modules, access: super::super::spawn::Access::ReadWrite }]);
        fixture.check(&environment(), "require('node:assert').throws(() => require('configured_path_installed'), error => error.code === 'MODULE_NOT_FOUND');");
        drop(write);
        fixture.check(&environment(), "require('node:assert').equal(require('configured_path_installed'), 'installed');");
    }

    #[test]
    fn configured_node_paths_follow_live_writable_rights_across_tools() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let modules = fixture.root.join("installed/modules");
        let declared = fixture.declared(std::slice::from_ref(&modules), "home");
        let rights = crate::session::turn::SessionGrants::default();
        let inherited = rights.inherit_session_rights();
        let mut live = rights.keep_session_rights();
        let environment = || the_environment_a_configured_process_receives_with_rights(&declared, Some(&project), std::path::Path::new("/"), Some(&inherited));
        let installed = "require('node:assert').equal(require('configured_path_installed'), 'installed');";
        let excluded = "require('node:assert').throws(() => require('configured_path_installed'), error => error.code === 'MODULE_NOT_FOUND');";
        fixture.check(&environment(), installed);
        let scope = |class| crate::sandbox::grants::Scope::new(class, format!("{}/**", modules.display()));
        live.add_session_right(crate::sandbox::grants::Grant::session("Read", scope("evidence"), 1, "operator"));
        fixture.check(&environment(), installed);
        live.add_session_right(crate::sandbox::grants::Grant::session("Write", scope("write"), 2, "operator"));
        fixture.check(&environment(), excluded);
        live.revoke_session_right_at(1);
        fixture.check(&environment(), installed);
        let saved = crate::sandbox::grants::Grant::session("Edit", scope("write"), 3, "operator");
        let (folder, filesystem, inode) = saved.root_identity.as_ref().unwrap();
        let config = crate::config::from_str_for_test(&format!("[[grants]]\ntool = \"Edit\"\nscope = {:?}\nfolder_root = {:?}\nfolder_filesystem = {:?}\nfolder_inode = {:?}\n", saved.scope.as_str(), folder.display().to_string(), filesystem, inode.to_string()));
        live.configured_standing(&crate::sandbox::grants::standing_from_layered(&config));
        fixture.check(&environment(), excluded);
        live.configured_standing(&[]);
        fixture.check(&environment(), installed);
    }

    #[test]
    fn configured_node_paths_keep_declared_installed_modules() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let started = std::time::Instant::now();
        let project = fixture.root.join("project");
        let declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        let body = "require('node:assert').equal(require('configured_path_installed'), 'installed'); require('node:assert').ok(process.env.NODE_OPTIONS.split(/\\s+/).includes('--no-warnings')); require('node:assert').ok(process.env.NODE_OPTIONS.split(/\\s+/).includes('--trace-warnings'));";
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), body);
        eprintln!("Node control loaded the explicitly declared installed module");
        fixture.check(&the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/")), body);
        let mut guarded = declared.clone();
        guarded.insert("NODE_OPTIONS".to_string(), "--no-warnings --no-global-search-paths".to_string());
        fixture.check(&the_environment_a_configured_process_receives(&guarded, Some(&project), std::path::Path::new("/")), "require('node:assert').throws(() => require('configured_path_installed'), error => error.code === 'MODULE_NOT_FOUND');");
        println!("measured declared Node module lookup in {:?}", started.elapsed());
    }

    #[test]
    fn configured_node_paths_remove_project_aliases_and_relative_entries() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let started = std::time::Instant::now();
        let project = fixture.root.join("project");
        let installed = fixture.root.join("installed/modules");
        let declared = fixture.declared(&[installed.clone(), project.join("node_modules"), fixture.root.join("alias"), fixture.root.join("missing"), fixture.root.join("module-file"), ".".into(), "".into()], "home");
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_project'), 'project'); require('node:assert').equal(require('configured_path_installed'), 'installed');");
        eprintln!("Node controls loaded both the installed and project modules before the configured guard");
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        fixture.check(&given, "require('node:assert').equal(require('configured_path_installed'), 'installed'); require('node:assert').throws(() => require('configured_path_project'), error => error.code === 'MODULE_NOT_FOUND');");
        assert_eq!(given.get("NODE_PATH"), Some(&installed.display().to_string()), "configured module lookup retained a project, alias, missing, file, relative or empty entry");
        println!("measured trusted and rejected Node path entries in {:?}", started.elapsed());
    }

    #[test]
    fn configured_node_paths_keep_safe_relative_home_link_routes() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        std::os::unix::fs::symlink("../home", fixture.root.join("installed/home-route")).unwrap();
        let alias = fixture.root.join("relative-home");
        std::os::unix::fs::symlink("installed/home-route", &alias).unwrap();
        let mut declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        declared.insert("HOME".into(), alias.display().to_string());
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        fixture.check(&given, "require('node:assert').equal(require('configured_path_installed'), 'installed');");
    }

    #[test]
    fn configured_node_paths_hold_relative_home_links_through_the_project() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let vendor = project.join("vendor");
        std::os::unix::fs::symlink("../home", &vendor).unwrap();
        let alias = fixture.root.join("relative-home");
        std::os::unix::fs::symlink("project/vendor", &alias).unwrap();
        let mut declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        declared.insert("HOME".into(), alias.display().to_string());
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        std::fs::remove_file(&vendor).unwrap();
        std::os::unix::fs::symlink(".", vendor).unwrap();
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_home'), 'home');");
        fixture.check(&given, "require('node:assert').throws(() => require('configured_path_home'), error => error.code === 'MODULE_NOT_FOUND');");
    }

    #[test]
    fn configured_node_paths_keep_canonical_values_when_a_project_hop_changes() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let installed = fixture.root.join("installed/modules");
        let vendor = project.join("vendor");
        std::os::unix::fs::symlink(&installed, &vendor).unwrap();
        let alias = fixture.root.join("declared-modules");
        std::os::unix::fs::symlink(&vendor, &alias).unwrap();
        let declared = fixture.declared(&[alias], "home");
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        std::fs::remove_file(&vendor).unwrap();
        std::os::unix::fs::symlink(project.join("node_modules"), vendor).unwrap();
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_project'), 'project');");
        fixture.check(&given, "require('node:assert').equal(require('configured_path_installed'), 'installed'); require('node:assert').throws(() => require('configured_path_project'), error => error.code === 'MODULE_NOT_FOUND');");
        assert_eq!(given.get("NODE_PATH"), Some(&installed.display().to_string()));
    }

    #[test]
    fn configured_node_paths_hold_home_with_an_indirect_project_hop() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let vendor = project.join("vendor");
        std::os::unix::fs::symlink(fixture.root.join("home"), &vendor).unwrap();
        let alias = fixture.root.join("declared-home");
        std::os::unix::fs::symlink(&vendor, &alias).unwrap();
        let mut declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        declared.insert("HOME".into(), alias.display().to_string());
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        std::fs::remove_file(&vendor).unwrap();
        std::os::unix::fs::symlink(&project, vendor).unwrap();
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_home'), 'home');");
        fixture.check(&given, "require('node:assert').throws(() => require('configured_path_home'), error => error.code === 'MODULE_NOT_FOUND');");
    }

    #[test]
    fn configured_node_paths_hold_global_folders_with_an_indirect_project_hop() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        std::os::unix::fs::symlink(project.join("node_modules"), project.join("evil")).unwrap();
        let declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        for name in [".node_modules", ".node_libraries"] {
            let vendor = project.join("vendor");
            std::os::unix::fs::symlink(fixture.root.join("installed/modules"), &vendor).unwrap();
            let alias = fixture.root.join("home").join(name);
            std::os::unix::fs::symlink(&vendor, &alias).unwrap();
            let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
            std::fs::remove_file(&vendor).unwrap();
            std::os::unix::fs::symlink(project.join("evil"), &vendor).unwrap();
            fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_project'), 'project');");
            fixture.check(&given, "require('node:assert').throws(() => require('configured_path_project'), error => error.code === 'MODULE_NOT_FOUND');");
            std::fs::remove_file(alias).unwrap();
            std::fs::remove_file(vendor).unwrap();
        }
    }

    #[test]
    fn configured_node_paths_hold_inherited_program_paths_with_an_indirect_project_hop() {
        let scratch = crate::storage::scratch::root();
        if crate::sandbox::disk::free_bytes_near(&scratch).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("configured program PATH lookup", Some("the fixture disk is below the test write floor; the operator frees space before measuring"), "this filtered library gate after the operator frees fixture space");
            return;
        }
        for program in ["/bin/true", "/bin/false"] {
            assert!(std::path::Path::new(program).is_file(), "the program lookup control is unavailable: {program}");
        }
        let root = scratch.join(format!("configured-program-path-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let fixture = ConfiguredNodePaths { root: root.canonicalize().unwrap() };
        for folder in ["project/bin", "installed/bin"] { std::fs::create_dir_all(fixture.root.join(folder)).unwrap(); }
        let project = fixture.root.join("project");
        let installed = fixture.root.join("installed/bin");
        std::os::unix::fs::symlink("/bin/true", installed.join("configured_lookup_program")).unwrap();
        std::os::unix::fs::symlink("/bin/false", project.join("bin/configured_lookup_program")).unwrap();
        let vendor = project.join("vendor");
        std::os::unix::fs::symlink(&installed, &vendor).unwrap();
        let alias = fixture.root.join("declared-programs");
        std::os::unix::fs::symlink(&vendor, &alias).unwrap();
        let outside = fixture.root.join("installed-route");
        std::os::unix::fs::symlink(&installed, &outside).unwrap();
        let safe_alias = fixture.root.join("trusted-programs");
        std::os::unix::fs::symlink(outside, &safe_alias).unwrap();
        let missing = fixture.root.join("not-installed");
        let path = std::env::join_paths([alias, safe_alias.clone(), missing.clone()]).unwrap().into_string().unwrap();
        let given = a_path_that_leaves_the_project_out(&path, Some(&project), None);
        let run = |path: &str| std::process::Command::new("configured_lookup_program").env_clear().env("PATH", path).current_dir("/").status().unwrap();
        assert!(run(&path).success(), "the installed program control did not run");
        assert!(std::env::split_paths(&given).any(|entry| entry == safe_alias), "a safe outside two-link program route was dropped");
        assert!(std::env::split_paths(&given).any(|entry| entry == missing), "a safe missing outside program folder was dropped");
        std::fs::remove_file(&vendor).unwrap();
        std::os::unix::fs::symlink(project.join("bin"), vendor).unwrap();
        assert!(!run(&path).success(), "the project mutation control did not replace the program");
        assert!(run(&given).success(), "an inherited PATH lookup followed a project-controlled symlink hop");
    }

    #[test]
    fn configured_node_paths_do_not_replace_bytes_in_a_resolved_directory() {
        use std::os::unix::ffi::OsStringExt;
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let installed = fixture.root.join("installed/modules");
        let bytes = fixture.root.join("installed").join(std::ffi::OsString::from_vec(b"modules-\xff".to_vec()));
        std::fs::create_dir_all(&bytes).unwrap();
        let different = std::path::PathBuf::from(bytes.to_string_lossy().into_owned());
        std::os::unix::fs::symlink(project.join("node_modules"), &different).unwrap();
        let alias = fixture.root.join("declared-modules");
        std::os::unix::fs::symlink(&bytes, &alias).unwrap();
        let declared = fixture.declared(&[installed.clone(), alias], "home");
        let body = "require('node:assert').equal(require('configured_path_installed'), 'installed'); require('node:assert').throws(() => require('configured_path_project'), error => error.code === 'MODULE_NOT_FOUND');";
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), body);
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        fixture.check(&given, body);
        assert_eq!(given.get("NODE_PATH"), Some(&installed.display().to_string()), "a canonical directory whose bytes cannot be preserved was rewritten as a different module path");
    }

    #[test]
    fn configured_node_paths_reject_project_ancestor_search_paths() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        std::fs::write(project.join("index.js"), "module.exports = 'project';").unwrap();
        let installed = fixture.root.join("installed/modules");
        let declared = fixture.declared(&[installed.clone(), fixture.root.clone()], "home");
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('project'), 'project');");
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        fixture.check(&given, "require('node:assert').equal(require('configured_path_installed'), 'installed'); require('node:assert').throws(() => require('project'), error => error.code === 'MODULE_NOT_FOUND');");
        assert_eq!(given.get("NODE_PATH"), Some(&installed.display().to_string()), "a search root containing the project remained on NODE_PATH");
    }

    #[test]
    fn configured_node_paths_reject_project_ancestor_home_globals() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        std::fs::write(project.join("index.js"), "module.exports = 'project';").unwrap();
        let declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        for name in [".node_modules", ".node_libraries"] {
            let alias = fixture.root.join("home").join(name);
            std::os::unix::fs::symlink(&fixture.root, &alias).unwrap();
            fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('project'), 'project');");
            let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
            fixture.check(&given, "require('node:assert').throws(() => require('project'), error => error.code === 'MODULE_NOT_FOUND');");
            std::fs::remove_file(alias).unwrap();
        }
    }

    #[test]
    fn configured_node_paths_keep_home_module_aliases_out_of_the_project() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        for name in [".node_modules", ".node_libraries"] {
            let alias = fixture.root.join("home").join(name);
            std::os::unix::fs::symlink(project.join("node_modules"), &alias).unwrap();
            fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_project'), 'project');");
            let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
            fixture.check(&given, "require('node:assert').throws(() => require('configured_path_project'), error => error.code === 'MODULE_NOT_FOUND');");
            std::fs::remove_file(&alias).unwrap();
            std::os::unix::fs::symlink(fixture.root.join("installed/modules"), &alias).unwrap();
            let trusted = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
            assert!(!trusted["NODE_OPTIONS"].split_whitespace().any(|option| option == "--no-global-search-paths"), "an outside HOME module alias disabled declared installed modules");
            fixture.check(&trusted, "require('node:assert').equal(require('configured_path_installed'), 'installed');");
            std::fs::remove_file(alias).unwrap();
        }
    }

    #[test]
    fn configured_node_paths_reject_an_existing_relative_home() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let project = fixture.root.join("project");
        let mut declared = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        let home = std::path::Path::new("src");
        assert!(home.is_relative() && home.is_dir(), "the relative HOME control must name an existing directory");
        declared.insert("HOME".to_string(), home.display().to_string());
        let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
        assert!(given["NODE_OPTIONS"].split_whitespace().any(|option| option == "--no-global-search-paths"), "an existing relative HOME enabled global module lookup");
        fixture.check(&given, "require('node:assert').throws(() => require('configured_path_installed'), error => error.code === 'MODULE_NOT_FOUND');");
    }

    #[test]
    fn configured_node_paths_keep_project_home_globals_disabled() {
        let Some(fixture) = ConfiguredNodePaths::new() else { return; };
        let started = std::time::Instant::now();
        let project = fixture.root.join("project");
        let declared = fixture.declared(&[fixture.root.join("installed/modules")], "project");
        fixture.check(&the_environment_a_server_receives(&declared, Some(&project)), "require('node:assert').equal(require('configured_path_home'), 'home');");
        eprintln!("Node control loaded the project HOME global module before the configured guard");
        fixture.check(&the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/")), "require('node:assert').throws(() => require('configured_path_home'), error => error.code === 'MODULE_NOT_FOUND');");
        for home in ["home-alias", "project/outside", "missing"] {
            let declared = fixture.declared(&[fixture.root.join("installed/modules")], home);
            let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
            assert!(given["NODE_OPTIONS"].split_whitespace().any(|option| option == "--no-global-search-paths"), "HOME {home} allowed global lookup");
        }
        let mut empty_home = declared.clone();
        empty_home.insert("HOME".to_string(), String::new());
        let mut relative = declared.clone();
        relative.insert("HOME".to_string(), "home".to_string());
        let mut no_paths = fixture.declared(&[fixture.root.join("installed/modules")], "home");
        no_paths.insert("NODE_PATH".to_string(), String::new());
        for declared in [empty_home, relative, no_paths] {
            let given = the_environment_a_configured_process_receives(&declared, Some(&project), std::path::Path::new("/"));
            assert!(given["NODE_OPTIONS"].split_whitespace().any(|option| option == "--no-global-search-paths"));
        }
        println!("measured project HOME module refusal in {:?}", started.elapsed());
    }

}
