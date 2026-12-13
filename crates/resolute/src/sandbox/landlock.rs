use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[repr(C)]
struct Ruleset {
    filesystem: u64,
    network: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct Beneath {
    access: u64,
    parent: i32,
}

pub fn abi() -> u32 {
    // SAFETY: the version query takes no pointers.
    let version = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) };
    u32::try_from(version).unwrap_or(0)
}

pub struct Prepared(OwnedFd);

impl Prepared {
    pub fn for_tool(project: &Path, scratch: &Path, declared: &[super::spawn::Mount]) -> io::Result<Option<Self>> {
        Self::for_tool_with_operator_memory(project, scratch, declared, None)
    }

    pub(crate) fn for_tool_with_operator_memory(project: &Path, scratch: &Path, declared: &[super::spawn::Mount], operator_memory: Option<&Path>) -> io::Result<Option<Self>> {
        let project = super::spawn::checked_session_project(project)?;
        Self::for_checked_project(project, scratch, declared, operator_memory)
    }

    pub(crate) fn for_automatic_call(project: &Path, scratch: &Path, declared: &[super::spawn::Mount]) -> io::Result<Option<Self>> {
        #[cfg(test)]
        match AUTOMATIC_FAULT.with(std::cell::Cell::get) {
            Some(AutomaticFault::Build) => return Err(io::Error::from_raw_os_error(libc::EACCES)),
            Some(AutomaticFault::Unsupported) => return Ok(None),
            _ => {},
        }
        if abi() < 3 { return Ok(None); }
        // SAFETY: no valid descriptor can equal u32::MAX, so this empty-range probe changes no descriptor.
        if unsafe { libc::syscall(libc::SYS_close_range, u32::MAX, u32::MAX, 4u32) } != 0 {
            return Err(io::Error::other(format!("Automatic descriptor closure is unavailable: {}. The operator must use a kernel and host policy permitting close_range with close-on-exec, or explicitly approve the call.", io::Error::last_os_error())));
        }
        let project = super::spawn::checked_session_project(project)?;
        Self::for_checked_project_with_policy(project, scratch, declared, None, true, false)
    }

    fn for_checked_project(project: super::spawn::CheckedProject, scratch: &Path, declared: &[super::spawn::Mount], operator_memory: Option<&Path>) -> io::Result<Option<Self>> {
        Self::for_checked_project_with_policy(project, scratch, declared, operator_memory, false, false)
    }

    fn for_checked_project_with_policy(project: super::spawn::CheckedProject, scratch: &Path, declared: &[super::spawn::Mount], operator_memory: Option<&Path>, filesystem_only: bool, evidence: bool) -> io::Result<Option<Self>> {
        let operator_memory = operator_memory.map(Path::canonicalize).transpose()?;
        let version = abi();
        if version < 3 {
            return Ok(None);
        }
        let controls = super::cgroup::control_mounts()?;
        let project_path = std::fs::read_link(format!("/proc/self/fd/{}", project.opened.as_raw_fd()))?;
        super::cgroup::reject_writable_controls(&project_path, &controls)?;
        super::cgroup::reject_writable_controls(&scratch.canonicalize()?, &controls)?;
        let filesystem = (1u64 << if version >= 5 { 16 } else { 15 }) - 1;
        let attr = Ruleset { filesystem, network: if !filesystem_only && version >= 4 { 3 } else { 0 }, scoped: if version >= 6 && (!filesystem_only || evidence) { 3 } else { 0 } };
        let size = if version >= 6 && (!filesystem_only || evidence) { 24 } else if filesystem_only { 8 } else if version >= 6 { 24 } else if version >= 4 { 16 } else { 8 };
        // SAFETY: attr is initialized and size fits its representation.
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr, size, 0u32) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful syscall returned a new owned descriptor.
        let held = Self(unsafe { OwnedFd::from_raw_fd(fd as i32) });
        held.grant_landlock_path(&super::netns::fetch_configuration()?, 4 | 8)?;
        let read = 1 | 4 | 8;
        held.grant_landlock_fd(project.opened.into(), true, if evidence { 4 | 8 } else { filesystem & !(1 << 15) })?;
        held.grant_landlock_path(scratch, if evidence { filesystem & !(1 << 15) & !1 } else { filesystem & !(1 << 15) })?;
        for path in super::spawn::system_paths().into_iter().chain(if evidence { Vec::new() } else { super::spawn::directories_on_the_path() }) {
            held.grant_landlock_path(&path, read)?;
        }
        for path in ["/etc/ld.so.cache", "/etc/debian_version", "/etc/alternatives", "/etc/ssl", "/etc/hosts", "/etc/resolv.conf", "/etc/nsswitch.conf", "/etc/passwd", "/etc/group", "/etc/localtime", "/etc/profile", "/etc/profile.d", "/etc/bash.bashrc", "/etc/bash_completion", "/etc/debuginfod", "/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"] {
            let path = Path::new(path);
            if path.exists() {
                held.grant_landlock_path(path, if path.starts_with("/dev") { (if evidence { 4 | 8 } else { read }) | 2 | (filesystem & ((1 << 14) | (1 << 15))) } else if evidence { 4 | 8 } else { read })?;
            }
        }
        for mount in declared {
            let opened = mount.open_for_grant()?;
            let source = std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))?;
            if super::spawn::would_show_resolute_home(&source) && operator_memory.as_ref() != Some(&source) && !crate::install::tools::mount_is_authorized(&source, mount.access) && !crate::security::ssh_transport::launcher_mount_authorized(&source,mount.access) {
                return Err(io::Error::other("A declared filesystem grant exposes Resolute's home. The operator must narrow the grant to a project directory."));
            }
            if mount.access == super::spawn::Access::ReadWrite {
                super::cgroup::reject_writable_controls(&source, &controls)?;
                if !evidence { super::spawn::reject_writable_fetch_settings(&source)?; }
            }
            let is_dir = opened.metadata()?.is_dir();
            held.grant_landlock_fd(opened.into(), is_dir, if evidence { 4 | 8 } else { match mount.access { super::spawn::Access::ReadOnly => read, super::spawn::Access::ReadWrite => filesystem & !(1 << 15) } })?;
        }
        Ok(Some(held))
    }

    pub(crate) fn for_evidence(project: &Path, scratch: &Path, declared: &[super::spawn::Mount], network: bool) -> io::Result<Option<Self>> {
        let project = super::spawn::checked_session_project_with_access(project, false)?;
        let (_, session_tmp) = super::netns::opened_evidence_session_tmp()?;
        let prepared = Self::for_checked_project_with_policy(project, scratch, declared, None, !network, true)?;
        if let Some(held) = &prepared { held.grant_landlock_fd(session_tmp.into(), true, 4 | 8)?; }
        Ok(prepared)
    }

    pub(crate) fn for_ssh_transport(material: &Path, offer: &Path, executable: &Path) -> io::Result<Self> {
        let version = abi();
        if version < 3 {
            return Err(io::Error::other("The isolated SSH transport requires Landlock ABI 3. The operator can run resolute doctor to check kernel support."));
        }
        let attr = Ruleset {
            filesystem: (1u64 << if version >= 5 { 16 } else { 15 }) - 1,
            network: if version >= 4 { 3 } else { 0 },
            scoped: if version >= 6 { 3 } else { 0 },
        };
        let size = if version >= 6 { 24 } else if version >= 4 { 16 } else { 8 };
        // SAFETY: attr is initialized and size matches the kernel representation.
        let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr, size, 0u32) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful syscall returned an owned descriptor.
        let prepared = Self(unsafe { OwnedFd::from_raw_fd(fd as i32) });
        for path in ["/usr", "/bin", "/lib", "/lib64", "/etc/ld.so.cache", "/etc/ld.so.conf", "/etc/ld.so.conf.d", "/etc/passwd", "/etc/group", "/etc/nsswitch.conf", "/etc/hosts", "/etc/localtime", "/dev/urandom"] {
            let path = Path::new(path);
            if path.exists() {
                prepared.grant_landlock_path(path, 1 | 4 | 8)?;
            }
        }
        prepared.grant_landlock_path(Path::new("/dev/null"), 2 | 4)?;
        prepared.grant_landlock_path(material, 4 | 8)?;
        prepared.grant_landlock_path(executable, 1 | 4)?;
        prepared.grant_landlock_path(offer, 2 | 4 | (1 << 14))?;
        Ok(prepared)
    }

    pub fn grant_bridge_port(&self, port: u16) -> io::Result<()> {
        #[repr(C)]
        struct Port { access: u64, port: u64 }
        let rule = Port { access: 2, port: u64::from(port) };
        // SAFETY: rule has the initialized kernel TCP port rule representation.
        if unsafe { libc::syscall(libc::SYS_landlock_add_rule, self.0.as_raw_fd(), 2u32, &rule, 0u32) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn grant_repository_metadata_read(&self, opened: &std::fs::File) -> io::Result<()> {
        self.grant_landlock_fd(opened.try_clone()?.into(), true, 4 | 8)
    }

    fn grant_landlock_path(&self, path: &Path, access: u64) -> io::Result<()> {
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: name is a terminated path and open returns a new descriptor.
        let fd = unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: open returned a new owned descriptor.
        let parent = unsafe { OwnedFd::from_raw_fd(fd) };
        self.grant_landlock_fd(parent, path.is_dir(), access)
    }

    fn grant_landlock_fd(&self, parent: OwnedFd, is_dir: bool, mut access: u64) -> io::Result<()> {
        if !is_dir {
            access &= 1 | 2 | 4 | (1 << 14) | (1 << 15);
        }
        let attr = Beneath { access, parent: parent.as_raw_fd() };
        // SAFETY: attr has the kernel's packed path rule representation.
        if unsafe { libc::syscall(libc::SYS_landlock_add_rule, self.0.as_raw_fd(), 1u32, &attr, 0u32) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn install_for_automatic_child(&self) -> io::Result<()> {
        #[cfg(test)]
        if AUTOMATIC_FAULT.with(std::cell::Cell::get) == Some(AutomaticFault::Install) { return Err(io::Error::from_raw_os_error(libc::EACCES)); }
        self.install_landlock_here()?;
        // SAFETY: close_range marks all non-stdio descriptors close-on-exec without touching the Rust spawn error channel before exec.
        if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn install_landlock_here(&self) -> io::Result<()> {
        // SAFETY: the constant path is terminated and opened only in this child.
        let parent = unsafe { libc::open(c"/proc/self".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if parent < 0 { return Err(io::Error::last_os_error()); }
        let attr = Beneath { access: 4 | 8, parent };
        // SAFETY: attr is initialized; the descriptor is closed after adding its rule.
        let added = unsafe { libc::syscall(libc::SYS_landlock_add_rule, self.0.as_raw_fd(), 1u32, &attr, 0u32) };
        let error = if added != 0 { Some(io::Error::last_os_error()) } else { None };
        // SAFETY: this descriptor was opened above and is no longer needed.
        unsafe { libc::close(parent); }
        if let Some(error) = error { return Err(error); }
        super::set_no_new_privs()?;
        // SAFETY: the ruleset descriptor remains owned and valid through this syscall.
        if unsafe { libc::syscall(libc::SYS_landlock_restrict_self, self.0.as_raw_fd(), 0u32) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

pub fn isolation_notice(version: u32) -> &'static str {
    if version >= 6 {
        "Sandbox: Landlock confines tool file reads and writes to the project, declared grants, session scratch, and readable PATH directories. Local UNIX socket creation is refused; connected stream socket pairs remain available; Landlock scopes signals and abstract UNIX sockets to the tool domain. A later tool subprocess cannot directly signal a background process from an earlier call; use native Process pause/resume/kill for this session's jobs. Landlock restricts TCP network access to the daemon egress bridge port, and proxy variables route clients through its hostname allowlist. Egress is not fully enforced: UDP and a connection to another host on the bridge port are not held. Process namespaces are unavailable. The operator can run `resolute setup` to enable stronger isolation. The manual explains namespace setup under \"Enabling unprivileged user namespaces\"."
    } else if version >= 4 {
        "Sandbox: Landlock confines tool file reads and writes to the project, declared grants, session scratch, and readable PATH directories. Local UNIX socket creation is refused; connected stream socket pairs remain available; signals are not held on this Landlock ABI. Landlock restricts TCP network access to the daemon egress bridge port, and proxy variables route clients through its hostname allowlist. Egress is not fully enforced: UDP and a connection to another host on the bridge port are not held. Process namespaces are unavailable. The operator can run `resolute setup` to enable stronger isolation. The manual explains namespace setup under \"Enabling unprivileged user namespaces\"."
    } else if version >= 3 {
        "Sandbox: Landlock confines tool file reads and writes to the project, declared grants, session scratch, and readable PATH directories. Local UNIX socket creation is refused; connected stream socket pairs remain available; signals are not held on this Landlock ABI. Network egress is not enforced: this Landlock ABI has no network rules. The operator can run `resolute setup` to enable stronger isolation."
    } else {
        "Protection is reduced on this machine: neither namespaces nor a usable Landlock ABI holds filesystem isolation, and network egress is not enforced. The operator can run `resolute setup` to enable stronger isolation. The manual explains namespace setup under \"Enabling unprivileged user namespaces\"."
    }
}

#[cfg(test)]
#[path = "../../tests/common/processes.rs"]
mod gate_processes;

#[cfg(test)]
mod project_tests {
    use crate::enforcement;

    #[test]
    fn checked_project_rules_do_not_follow_a_replaced_directory() {
        let root = crate::storage::scratch::root().join(format!("held-project-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let home = root.join("secret-home");
        std::fs::create_dir_all(&home).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sandbox::landlock::project_tests::checked_project_child", "--ignored", "--nocapture"])
            .env("RESOLUTE_HOME", &home).env("HELD_PROJECT_ROOT", &root)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let done = super::gate_processes::Owned::adopt(child).output().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        eprint!("{}", String::from_utf8_lossy(&done.stderr));
        assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
        assert!(String::from_utf8_lossy(&done.stdout).contains("1 passed"), "the checked-project child did not run: {done:?}");
    }

    #[test]
    #[ignore = "invoked with an isolated protected home"]
    fn checked_project_child() {
        use std::os::unix::process::CommandExt;
        if super::abi() < 3 {
            enforcement::stood_down("held project Landlock execution", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let root = std::path::PathBuf::from(std::env::var_os("HELD_PROJECT_ROOT").unwrap());
        let home = root.join("secret-home");
        let project = root.join("project");
        let retained = root.join("retained-project");
        let scratch = root.join("scratch");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(project.join("allowed"), "allowed").unwrap();
        std::fs::write(home.join("secret"), "protected").unwrap();
        let mut checked = Vec::new();
        for _ in 0..2 { checked.push(super::super::spawn::checked_session_project(&project).unwrap()); }
        std::fs::rename(&project, &retained).unwrap();
        std::os::unix::fs::symlink(&home, &project).unwrap();
        let mut results = Vec::new();
        for (held, path) in checked.into_iter().zip([retained.join("allowed"), project.join("secret")]) {
            let prepared = super::Prepared::for_checked_project(held, &scratch, &[], None).unwrap().unwrap();
            let mut command = std::process::Command::new("/bin/cat");
            command.arg(path).stdin(std::process::Stdio::null());
            // SAFETY: the child installs a prepared ruleset using only descriptors and initialized kernel structures.
            unsafe { command.pre_exec(move || prepared.install_landlock_here()); }
            results.push(command.output().unwrap());
        }
        eprintln!("held_project: allowed_control={} replacement_secret_readable={}", results[0].status.success(), results[1].status.success());
        assert!(!results[1].status.success(), "a directory replacement granted access to the protected home");
        assert!(results[0].status.success() && results[0].stdout == b"allowed", "the originally checked directory lost its grant");
    }
}

#[cfg(test)]
mod statement_guards {
    #[test]
    fn does_the_signal_statement_keep_process_controls_available() {
        let text = super::isolation_notice(6);
        assert!(text.contains("subprocess") && text.contains("Process pause/resume/kill"), "{text}");
        assert!(super::isolation_notice(3).contains("not enforced"));
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutomaticFault { Build, Install, Unsupported }

#[cfg(test)]
thread_local! {
    static AUTOMATIC_FAULT: std::cell::Cell<Option<AutomaticFault>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) struct AutomaticFaultGuard(Option<AutomaticFault>);

#[cfg(test)]
impl Drop for AutomaticFaultGuard {
    fn drop(&mut self) { AUTOMATIC_FAULT.with(|fault| fault.set(self.0)); }
}

#[cfg(test)]
pub(crate) fn automatic_fault(fault: AutomaticFault) -> AutomaticFaultGuard {
    AutomaticFaultGuard(AUTOMATIC_FAULT.with(|current| current.replace(Some(fault))))
}

#[cfg(test)]
mod automatic_layer_gates {
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = crate::storage::scratch::root().join(format!("automatic-layer-{}", crate::session::live::new_id()));
            for child in ["project", "scratch", "data"] { std::fs::create_dir_all(path.join(child)).unwrap(); }
            Self(path)
        }
    }
    impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn automatic_layer_keeps_the_existing_git_read_helper_boundary() {
        use std::os::unix::fs::PermissionsExt;
        if !measurable() { return; }
        let measured = std::time::Instant::now();
        let scratch = Scratch::new();
        let project = scratch.0.join("project");
        let _held = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test("sandbox=false\n"));
        let git = |arguments: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git").args(arguments).current_dir(&project)
                .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        std::fs::write(project.join("tracked"), "ordinary-control\n").unwrap();
        git(&["add", "tracked"]);
        let driver = project.join("driver");
        std::fs::write(&driver, "#!/bin/sh\nprintf ran > driver-ran\nprintf converted\n").unwrap();
        std::fs::set_permissions(&driver, std::fs::Permissions::from_mode(0o700)).unwrap();
        git(&["config", "--local", "diff.fixture.textconv", driver.to_str().unwrap()]);
        git(&["config", "--local", "core.fsmonitor", driver.to_str().unwrap()]);
        std::fs::write(project.join(".gitattributes"), "tracked diff=fixture\n").unwrap();
        std::fs::write(project.join("tracked"), "changed-control\n").unwrap();
        assert!(!project.join("driver-ran").exists(), "the setup unexpectedly ran the driver");
        git(&["diff"]);
        assert!(project.join("driver-ran").exists(), "the raw Git control did not run the repository driver");
        std::fs::remove_file(project.join("driver-ran")).unwrap();
        let args = serde_json::json!({"command":"git diff"});
        let outcome = crate::tools::exec::bash(args.as_object().unwrap(), &project, std::time::Instant::now(),
            crate::sandbox::run::Posture { sandboxed: false, waiver: crate::sandbox::run::Waiver::None },
            &crate::security::egress::Allowlist::nothing(), None, false);
        assert!(outcome.success, "the existing Git read control failed: {outcome:?}");
        assert!(outcome.result.get("stdout").and_then(serde_json::Value::as_str).is_some_and(|text| text.contains("ordinary-control") && text.contains("changed-control")), "the ordinary diff was not observed: {outcome:?}");
        assert!(!project.join("driver-ran").exists(), "the automatic layer bypassed the existing Git helper suppression");
        eprintln!("measured actual unanswered Bash Git diff, ordinary content changes, and preserved helper suppression in {:?}", measured.elapsed());
    }

    fn measurable() -> bool {
        if super::abi() >= 3 { return true; }
        crate::enforcement::stood_down("automatic file-only Landlock execution", Some("Landlock ABI is below three"), "cargo test --lib automatic_layer_gates -- --nocapture on a Landlock ABI three host");
        false
    }

    #[test]
    fn automatic_layer_keeps_network_and_environment() {
        if !measurable() { return; }
        let measured = std::time::Instant::now();
        let scratch = Scratch::new();
        let project = scratch.0.join("project");
        std::fs::write(project.join("note"), "ordinary-control\n").unwrap();
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let prepared = super::Prepared::for_automatic_call(&project, &scratch.0.join("scratch"), &[]).unwrap().unwrap();
        let mut command = std::process::Command::new("bash");
        command.args(["-pc", &format!("cat note; printf '%s|%s|%s\\n' \"$HOME\" \"$TMPDIR\" \"$BOUNDARY_CONTROL\"; printf connected > /dev/tcp/127.0.0.1/{port}")]).current_dir(&project)
            .env("HOME", "/fixture/operator-home").env("TMPDIR", "/fixture/operator-tmp").env("BOUNDARY_CONTROL", "unchanged");
        // SAFETY: the child installs its prepared filesystem layer before exec.
        unsafe { command.pre_exec(move || prepared.install_for_automatic_child()); }
        let output = command.output().unwrap();
        assert!(output.status.success(), "the file-only layer changed TCP or the launch environment: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "ordinary-control\n/fixture/operator-home|/fixture/operator-tmp|unchanged\n");
        eprintln!("measured project read, loopback TCP connection and unchanged HOME/TMPDIR/environment under the file-only layer in {:?}", measured.elapsed());
    }

    #[test]
    fn automatic_layer_closes_inherited_descriptors_and_keeps_stdio() {
        use std::os::fd::AsRawFd;
        use std::io::Write;
        if !measurable() { return; }
        let measured = std::time::Instant::now();
        let scratch = Scratch::new();
        let secret = scratch.0.join("outside");
        std::fs::write(&secret, "fixture-secret\n").unwrap();
        let file = std::fs::File::open(&secret).unwrap();
        let fd = file.as_raw_fd();
        // SAFETY: the owned fixture descriptor is live; the test deliberately makes it inheritable.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        let prepared = super::Prepared::for_automatic_call(&scratch.0.join("project"), &scratch.0.join("scratch"), &[]).unwrap().unwrap();
        let mut command = std::process::Command::new("bash");
        command.args(["-pc", &format!("IFS= read -r control; printf '%s\\n' \"$control\"; if IFS= read -r value <&{fd}; then printf '%s\\n' \"$value\"; exit 1; else printf 'blocked\\n'; fi")])
            .current_dir(scratch.0.join("project")).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        // SAFETY: the child installs the prepared layer and seals non-stdio descriptors before exec.
        unsafe { command.pre_exec(move || prepared.install_for_automatic_child()); }
        let mut child = command.spawn().unwrap();
        // SAFETY: the owned parent descriptor remains live; restoring its flags does not alter the child's descriptor table.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
        child.stdin.take().unwrap().write_all(b"stdin-control\n").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "an inherited outside descriptor survived: {output:?}");
        assert_eq!(output.stdout, b"stdin-control\nblocked\n");
        eprintln!("measured closure of an intentionally inheritable outside-file descriptor and preserved stdio in {:?}", measured.elapsed());
    }

    #[test]
    fn automatic_layer_and_confined_layer_filter_protected_paths() {
        let scratch = Scratch::new();
        let home = scratch.0.join("ancestor/operator-home");
        std::fs::create_dir_all(home.join(".ssh/bin")).unwrap();
        std::fs::write(home.join(".ssh/key"), "fixture-secret").unwrap();
        std::fs::write(home.join(".ssh/bin/key"), "fixture-secret").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sandbox::landlock::automatic_layer_gates::protected_path_child", "--nocapture"])
            .env("BOUNDARY_FIXTURE", &scratch.0).env("HOME", &home).env("RESOLUTE_HOME", scratch.0.join("data"))
            .env("PATH", format!("{}:{}:/usr/bin:/bin", scratch.0.join("ancestor").display(), home.join(".ssh/bin").display())).output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "the protected-path child did not run: {output:?}");
    }

    #[test]
    #[ignore]
    fn protected_path_child() {
        if !measurable() { return; }
        let measured = std::time::Instant::now();
        let root = PathBuf::from(std::env::var_os("BOUNDARY_FIXTURE").unwrap());
        let project = root.join("project");
        std::fs::write(project.join("note"), "ordinary-control").unwrap();
        let secret = root.join("ancestor/operator-home/.ssh/key");
        let inside = root.join("ancestor/operator-home/.ssh/bin/key");
        let mut failures = Vec::new();
        for automatic in [false, true] {
            for path in [project.join("note"), secret.clone(), inside.clone()] {
                let prepared = if automatic { super::Prepared::for_automatic_call(&project, &root.join("scratch"), &[]) } else { super::Prepared::for_tool(&project, &root.join("scratch"), &[]) }.unwrap().unwrap();
                let mut command = std::process::Command::new("/bin/cat");
                command.arg(&path).env("LC_ALL", "C");
                // SAFETY: the child installs one prepared ruleset before executing the fixture read.
                unsafe { command.pre_exec(move || prepared.install_landlock_here()); }
                let output = command.output().unwrap();
                let protected = path == secret || path == inside;
                if protected {
                    if output.status.success() || output.stdout.windows(b"fixture-secret".len()).any(|bytes| bytes == b"fixture-secret") { failures.push(format!("automatic={automatic}, path={}", path.display())); }
                } else { assert!(output.status.success() && output.stdout == b"ordinary-control", "the project control failed: {output:?}"); }
                eprintln!("measured protected PATH: automatic={automatic}, path={}, secret={protected}, success={}, elapsed={:?}", path.display(), output.status.success(), measured.elapsed());
            }
        }
        assert!(failures.is_empty(), "protected PATH data remained readable: {failures:?}");
    }
}

#[cfg(test)]
pub(crate) fn automatic_fault_of_this_thread() -> Option<AutomaticFault> {
    AUTOMATIC_FAULT.with(std::cell::Cell::get)
}
