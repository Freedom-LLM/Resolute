use std::time::{Duration, Instant};

const CHILD_DEADLINE: Duration = Duration::from_secs(30);

fn in_child_filtered<F: FnOnce() -> i32>(body: F) -> i32 {
    let filter = resolute::sandbox::seccomp::filter_for(resolute::sandbox::seccomp::Options::standard());
    in_child(|| {
        if filter.install_here().is_err() {
            return FILTER_FAILED;
        }
        body()
    })
}

fn in_child<F: FnOnce() -> i32>(body: F) -> i32 {
    in_child_within(CHILD_DEADLINE, body)
}

fn in_child_within<F: FnOnce() -> i32>(deadline: Duration, body: F) -> i32 {
    // SAFETY: the child calls `body` and then `_exit`, so it never returns to
    // the test harness and runs no destructor or exit handler.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        let code = body();
        // SAFETY: `_exit` takes a status and does not return.
        unsafe { libc::_exit(code) };
    }
    let started = Instant::now();
    let mut status = 0;
    loop {
        // SAFETY: `pid` is a child of this process and `status` is a valid pointer.
        let reaped = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if reaped == pid {
            return status;
        }
        if reaped < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            panic!("waitpid on the forked child failed: {}", std::io::Error::last_os_error());
        }
        if started.elapsed() > deadline {
            // SAFETY: `pid` is a child of this process that has not been reaped.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, &mut status, 0);
            }
            panic!(
                "the forked child did not finish in {deadline:?}: it waited on a lock \
                 another thread held when this process forked, so its body must take no lock"
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn exited_with(status: i32) -> Option<i32> {
    if libc::WIFEXITED(status) {
        Some(libc::WEXITSTATUS(status))
    } else {
        None
    }
}

fn killed_by(status: i32) -> Option<i32> {
    if libc::WIFSIGNALED(status) {
        Some(libc::WTERMSIG(status))
    } else {
        None
    }
}

const OK: i32 = 0;
const FILTER_FAILED: i32 = 10;
const NOT_BLOCKED: i32 = 11;
const WRONG_ERRNO: i32 = 12;
const NOT_INSTALLED: i32 = 13;

#[test]
fn a_blocked_syscall_really_is_refused_after_the_filter_is_installed() {
    let control = in_child(|| {
        // SAFETY: PTRACE_TRACEME takes no pointers, in a disposable child.
        if unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) } == 0 { OK } else { WRONG_ERRNO }
    });
    assert_eq!(exited_with(control), Some(OK), "the host refused ptrace before this filter was installed");
    let status = in_child_filtered(|| {
        if !resolute::sandbox::seccomp::filter_installed() {
            return NOT_INSTALLED;
        }
        // SAFETY: a syscall the filter is expected to refuse. PTRACE_TRACEME
        // takes no pointers.
        let rc = unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) };
        if rc != -1 {
            return NOT_BLOCKED;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) {
            return WRONG_ERRNO;
        }
        OK
    });
    assert_eq!(
        exited_with(status),
        Some(OK),
        "ptrace was not refused with EPERM under the filter (exit {status})"
    );
}

#[test]
fn unshare_is_killed_because_it_is_an_escape_class_call() {
    let control = in_child(|| {
        // SAFETY: unshare takes flags and no pointers, in a disposable child.
        unsafe { libc::unshare(libc::CLONE_NEWNS) };
        OK
    });
    assert_eq!(exited_with(control), Some(OK), "the host killed unshare before this filter was installed");
    let status = in_child_filtered(|| {
        // SAFETY: a syscall the filter is expected to kill the process for.
        unsafe { libc::unshare(libc::CLONE_NEWNS) };
        NOT_BLOCKED
    });
    assert_eq!(
        killed_by(status),
        Some(libc::SIGSYS),
        "unshare did not kill the process (exit {:?})",
        exited_with(status)
    );
}

#[test]
fn control_a_soft_error_call_leaves_the_process_alive_to_report() {
    let status = in_child_filtered(|| {
        // SAFETY: a syscall the filter refuses without killing.
        let rc = unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) };
        if rc != -1 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) {
            return WRONG_ERRNO;
        }
        OK
    });
    assert_eq!(
        killed_by(status),
        None,
        "a soft-error call killed the process, which breaks the no-crash promise"
    );
    assert_eq!(exited_with(status), Some(OK));
}

#[test]
fn ordinary_work_still_runs_because_the_filter_is_a_blacklist() {
    let path = resolute::storage::scratch::root()
        .join(format!("resolute-seccomp-{}", std::process::id()));
    let status = in_child_filtered(|| {
        if std::fs::write(&path, b"work").is_err() {
            return NOT_BLOCKED;
        }
        let read = std::fs::read(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        if read != b"work" {
            return NOT_BLOCKED;
        }
        let buffer: Vec<u8> = vec![7; 1 << 20];
        if buffer.len() != 1 << 20 {
            return NOT_BLOCKED;
        }
        if std::fs::read_to_string("/proc/self/status").is_err() {
            return NOT_BLOCKED;
        }
        OK
    });
    assert_eq!(
        exited_with(status),
        Some(OK),
        "the blacklist broke ordinary work (exit {status})"
    );
}

#[test]
fn the_filter_survives_an_exec_and_still_blocks() {
    let shell = std::ffi::CString::new("/bin/sh").unwrap();
    let flag = std::ffi::CString::new("-c").unwrap();
    let script = std::ffi::CString::new(format!(
        "grep -q '^Seccomp:[[:space:]]*2$' /proc/self/status || exit {NOT_INSTALLED}"
    ))
    .unwrap();
    let argv = [shell.as_ptr(), flag.as_ptr(), script.as_ptr(), std::ptr::null()];
    let status = in_child_filtered(|| {
        // SAFETY: every pointer in `argv` was allocated before the fork, is
        // NUL-terminated, and the array ends in a null pointer.
        unsafe { libc::execv(shell.as_ptr(), argv.as_ptr()) };
        FILTER_FAILED
    });
    assert_eq!(
        exited_with(status),
        Some(OK),
        "the filter did not survive exec (exit {status})"
    );
}

#[test]
fn every_declared_syscall_is_in_this_builds_filter() {
    let covered = resolute::sandbox::seccomp::covered();
    for (name, _) in resolute::sandbox::policy::BLOCKED_SYSCALLS {
        assert!(
            covered.contains(name),
            "`{name}` is blocked and this build's filter does not block it"
        );
    }
    assert_eq!(
        covered.len(),
        resolute::sandbox::policy::BLOCKED_SYSCALLS.len(),
        "the filter covers a different number of syscalls than the blacklist lists"
    );
}

#[test]
fn the_filter_cannot_be_installed_without_no_new_privs() {
    let status = in_child_filtered(|| {
        if !resolute::sandbox::no_new_privs_set() {
            return NOT_INSTALLED;
        }
        OK
    });
    assert_eq!(exited_with(status), Some(OK));
    assert_eq!(killed_by(status), None);
}

#[test]
fn a_child_waiting_on_a_lock_held_at_the_fork_is_reported_and_not_hung() {
    static HELD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let (taken_tx, taken_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = HELD.lock().unwrap();
        taken_tx.send(()).unwrap();
        let _ = release_rx.recv();
    });
    taken_rx.recv().unwrap();
    let started = Instant::now();
    let outcome = std::panic::catch_unwind(|| {
        in_child_within(Duration::from_secs(2), || {
            let _guard = HELD.lock();
            OK
        })
    });
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    let message = outcome
        .expect_err("a child blocked on an inherited lock was reported as finished")
        .downcast::<String>()
        .map(|text| *text)
        .unwrap_or_default();
    assert!(
        message.contains("did not finish"),
        "the hung child was not named as the reason: {message}"
    );
    assert!(started.elapsed() < Duration::from_secs(20), "the deadline did not bound the wait");
}

#[test]
fn control_a_child_with_no_inherited_lock_finishes_inside_the_deadline() {
    static FREE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let status = in_child_within(Duration::from_secs(2), || {
        let _guard = FREE.lock();
        OK
    });
    assert_eq!(exited_with(status), Some(OK));
}

#[path = "common/enforcement.rs"]
mod enforcement;

#[test]
fn cross_boundary_calls_are_refused_by_the_installed_standard_filter() {
    let measured = Instant::now();
    for (name, nr) in [
        ("userfaultfd", libc::SYS_userfaultfd),
        ("process_vm_readv", libc::SYS_process_vm_readv),
        ("process_vm_writev", libc::SYS_process_vm_writev),
        ("pidfd_getfd", libc::SYS_pidfd_getfd),
        ("open_by_handle_at", libc::SYS_open_by_handle_at),
        ("io_uring_setup", libc::SYS_io_uring_setup),
        ("io_uring_enter", libc::SYS_io_uring_enter),
        ("io_uring_register", libc::SYS_io_uring_register),
    ] {
        let call = || {
            // SAFETY: invalid descriptors, zero flags and null buffers with zero lengths cannot access caller memory or create a usable resource.
            let rc = unsafe { libc::syscall(nr, -1i64, 0usize, 0usize, 0usize, 0usize, 0usize) };
            if rc == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) { OK } else { NOT_BLOCKED }
        };
        let control = in_child(call);
        if exited_with(control) == Some(OK) {
            enforcement::stood_down(name, Some("the host already refuses this syscall with EPERM; the operator must provide a host without an outer restriction to measure this filter"), "cargo test --test seccomp_filter cross_boundary_calls_are_refused_by_the_installed_standard_filter -- --nocapture on an unrestricted Linux host");
            continue;
        }
        assert_eq!(exited_with(control), Some(NOT_BLOCKED), "unfiltered {name} control did not return");
        let status = in_child_filtered(call);
        assert_eq!(exited_with(status), Some(OK), "installed standard filter failed to refuse {name}: {status}");
        eprintln!("measured installed {name} refusal after an observable unfiltered control");
    }
    eprintln!("cross-boundary runtime gate completed in {:?}", measured.elapsed());
}


#[test]
fn shared_ipc_calls_are_refused_by_the_installed_filter() {
    let measured = Instant::now();
    for (name, nr) in [
        ("shmget", libc::SYS_shmget),
        ("shmat", libc::SYS_shmat),
        ("shmctl", libc::SYS_shmctl),
        ("shmdt", libc::SYS_shmdt),
        ("msgget", libc::SYS_msgget),
        ("msgsnd", libc::SYS_msgsnd),
        ("msgrcv", libc::SYS_msgrcv),
        ("msgctl", libc::SYS_msgctl),
        ("semget", libc::SYS_semget),
        ("semop", libc::SYS_semop),
        ("semtimedop", libc::SYS_semtimedop),
        ("semctl", libc::SYS_semctl),
    ] {
        let call = || {
            // SAFETY: invalid identifiers, zero sizes and null buffers cannot create IPC resources or access caller memory.
            let rc = unsafe { libc::syscall(nr, -1i64, 0usize, 0usize, 0usize, 0usize, 0usize) };
            if rc == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) { OK } else { NOT_BLOCKED }
        };
        let control = in_child(call);
        if exited_with(control) == Some(OK) {
            enforcement::stood_down(name, Some("the host already refuses this IPC call with EPERM; the operator must provide an unrestricted Linux host to measure this filter"), "cargo test --test seccomp_filter shared_ipc -- --nocapture on an unrestricted Linux host");
            continue;
        }
        assert_eq!(exited_with(control), Some(NOT_BLOCKED), "unfiltered {name} did not return");
        assert_eq!(exited_with(in_child_host_ipc_filtered(call)), Some(OK), "the installed filter permits shared IPC call {name}");
        eprintln!("measured installed {name} refusal after an observable unfiltered control");
    }
    eprintln!("shared IPC runtime gate completed in {:?}", measured.elapsed());
}

#[test]
fn a_filtered_child_cannot_attach_its_parents_shared_memory() {
    let measured = Instant::now();
    // SAFETY: IPC_PRIVATE creates a fresh bounded segment owned by this test.
    let id = unsafe { libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600) };
    if id < 0 {
        let reason = format!("this host cannot create a private shared memory control: {}; the operator must enable SysV IPC on a test host", std::io::Error::last_os_error());
        enforcement::stood_down("shared memory attachment", Some(&reason), "cargo test --test seccomp_filter a_filtered_child_cannot_attach_its_parents_shared_memory -- --nocapture on a Linux host with SysV IPC");
        return;
    }
    struct Segment(i32);
    impl Drop for Segment {
        fn drop(&mut self) {
            // SAFETY: this test owns the segment and removes it after both children exit.
            unsafe { libc::shmctl(self.0, libc::IPC_RMID, std::ptr::null_mut()); }
        }
    }
    let _segment = Segment(id);
    let control = in_child(|| {
        // SAFETY: the parent holds this live 4096-byte segment through the child exit.
        let memory = unsafe { libc::shmat(id, std::ptr::null(), 0) };
        if memory as isize == -1 { return WRONG_ERRNO; }
        // SAFETY: shmat returned a writable segment; one byte is accessed and the mapping is detached afterwards.
        unsafe { std::ptr::write_volatile(memory.cast::<u8>(), 17); }
        // SAFETY: the byte is within the live segment attached above.
        let seen = unsafe { std::ptr::read_volatile(memory.cast::<u8>()) };
        // SAFETY: this is the exact pointer returned by shmat above.
        unsafe { libc::shmdt(memory); }
        if seen == 17 { OK } else { WRONG_ERRNO }
    });
    assert_eq!(exited_with(control), Some(OK), "ordinary shared-memory attachment did not work");
    let filtered = in_child_host_ipc_filtered(|| {
        // SAFETY: the parent holds this segment; any unexpectedly accepted mapping is immediately detached.
        let memory = unsafe { libc::shmat(id, std::ptr::null(), 0) };
        if memory as isize != -1 {
            // SAFETY: this pointer was returned by the successful shmat above.
            unsafe { libc::shmdt(memory); }
            return NOT_BLOCKED;
        }
        if std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) { OK } else { WRONG_ERRNO }
    });
    assert_eq!(exited_with(filtered), Some(OK), "the filter permitted attachment to the parent's IPC segment");
    eprintln!("measured ordinary IPC attachment/read/write and filtered refusal in {:?}", measured.elapsed());
}

fn in_child_host_ipc_filtered<F: FnOnce() -> i32>(body: F) -> i32 {
    let filter = resolute::sandbox::seccomp::filter_for(resolute::sandbox::seccomp::Options { deny_host_ipc: true, ..resolute::sandbox::seccomp::Options::standard() });
    in_child(|| { if filter.install_here().is_err() { FILTER_FAILED } else { body() } })
}

#[test]
fn a_standard_filter_preserves_private_namespace_ipc_operations() {
    let control = in_child_filtered(|| {
        // SAFETY: IPC_PRIVATE creates a fresh bounded segment owned by this child.
        let id = unsafe { libc::shmget(libc::IPC_PRIVATE, 4096, libc::IPC_CREAT | 0o600) };
        if id < 0 { return WRONG_ERRNO; }
        // SAFETY: this child owns the newly created segment and marks it for removal.
        if unsafe { libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut()) } != 0 { return WRONG_ERRNO; }
        OK
    });
    assert_eq!(exited_with(control), Some(OK), "the standard filter used inside private IPC namespaces broke ordinary shmget");
    eprintln!("measured ordinary SysV allocation/removal under the private-namespace standard filter");
}


#[test]
fn the_installed_filter_refuses_privilege_modes_and_keeps_ordinary_chmod() {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    let measured = Instant::now();
    let root = resolute::storage::scratch::root();
    if enforcement::free_bytes(&root) < 10_500_000_000 {
        enforcement::stood_down("installed privilege-mode filter", Some("scratch needs at least 10.5 GB free; the operator must free space before measuring"), "cargo test --test seccomp_filter the_installed_filter_refuses_privilege_modes_and_keeps_ordinary_chmod -- --nocapture on a scratch filesystem with at least 10.5 GB free");
        return;
    }
    let root = root.join(format!("mode-filter-{}", resolute::session::live::new_id()));
    std::fs::create_dir(&root).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let _scratch = Scratch(root.clone());
    let path = root.join("mode");
    std::fs::write(&path, b"seed").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let named = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    let mut calls = vec![
        ("fchmod", libc::SYS_fchmod, [file.as_raw_fd() as libc::c_long, 0, 0, 0, 0, 0], 1usize),
        ("fchmodat", libc::SYS_fchmodat, [libc::AT_FDCWD as libc::c_long, named.as_ptr() as libc::c_long, 0, 0, 0, 0], 2usize),
        ("fchmodat2", libc::SYS_fchmodat2, [libc::AT_FDCWD as libc::c_long, named.as_ptr() as libc::c_long, 0, 0, 0, 0], 2usize),
    ];
    #[cfg(target_arch = "x86_64")]
    calls.push(("chmod", libc::SYS_chmod, [named.as_ptr() as libc::c_long, 0, 0, 0, 0, 0], 1));
    for (name, nr, base, at) in calls {
        let call = |mode: u32| {
            let mut args = base; args[at] = mode as libc::c_long;
            // SAFETY: the live path and descriptor name this test's file, and the mode operands have the syscall's native ABI types.
            unsafe { libc::syscall(nr, args[0], args[1], args[2], args[3], args[4], args[5]) }
        };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let control = in_child(|| {
            if call(0o6750) == 0 { OK } else { 32 + std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO) }
        });
        let code = exited_with(control).expect("the ordinary mode control was killed");
        if [32 + libc::ENOSYS, 32 + libc::EPERM, 32 + libc::EACCES].contains(&code) {
            let why = format!("the host refuses the {name} mode control with errno {}; the operator must provide a Linux host with this syscall and ordinary owner chmod available", code - 32);
            enforcement::stood_down(name, Some(&why), "cargo test --test seccomp_filter the_installed_filter_refuses_privilege_modes_and_keeps_ordinary_chmod -- --nocapture on an unrestricted Linux host");
            continue;
        }
        assert_eq!(code, OK, "the unfiltered {name} control failed");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o6750, "the {name} special-mode control was not observable");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        let filtered = in_child_filtered(|| {
            if call(0o6750) != -1 { return NOT_BLOCKED; }
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) { return WRONG_ERRNO; }
            if call(0o640) != 0 { return WRONG_ERRNO; }
            OK
        });
        assert_eq!(exited_with(filtered), Some(OK), "the installed filter failed {name}'s privilege/ordinary pair");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o640, "ordinary {name} did not change the file's mode");
        eprintln!("measured installed {name} privilege refusal and ordinary-mode control");
    }
    eprintln!("installed privilege-mode gate completed in {:?}", measured.elapsed());
}

#[test]
fn a_creating_openat_refuses_privilege_bits_and_keeps_ordinary_creation() {
    use std::os::unix::fs::PermissionsExt;
    let measured = Instant::now();
    let root = resolute::storage::scratch::root();
    if enforcement::free_bytes(&root) < 10_500_000_000 {
        enforcement::stood_down("creating openat privilege bits", Some("scratch needs at least 10.5 GB free; the operator must free space before measuring"), "cargo test --test seccomp_filter a_creating_openat_refuses_privilege_bits_and_keeps_ordinary_creation -- --nocapture on a scratch filesystem with at least 10.5 GB free");
        return;
    }
    let root = root.join(format!("create-mode-{}", resolute::session::live::new_id()));
    std::fs::create_dir(&root).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let _scratch = Scratch(root.clone());
    let path = root.join("mode");
    let named = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    let create = |mode: u32| {
        // SAFETY: the terminated path is inside the test's own directory; O_EXCL refuses an existing entry.
        let fd = unsafe { libc::openat(libc::AT_FDCWD, named.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW, mode) };
        if fd >= 0 {
            // SAFETY: this is the descriptor returned by openat above and it is closed once.
            unsafe { libc::close(fd); }
        }
        fd
    };
    let control = in_child(|| if create(0o6750) >= 0 { OK } else { WRONG_ERRNO });
    assert_eq!(exited_with(control), Some(OK), "ordinary creation-mode control failed");
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o6000, 0o6000, "the create-mode control did not retain special bits");
    std::fs::remove_file(&path).unwrap();
    let filtered = in_child_filtered(|| {
        if create(0o6750) >= 0 { return NOT_BLOCKED; }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) { return WRONG_ERRNO; }
        if create(0o640) < 0 { return WRONG_ERRNO; }
        OK
    });
    assert_eq!(exited_with(filtered), Some(OK), "a creating openat failed the special/ordinary mode pair");
    assert!(std::fs::metadata(&path).unwrap().is_file());
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o6000, 0);
    eprintln!("measured installed creating-openat refusal with ordinary creation control in {:?}", measured.elapsed());
}

#[test]
fn each_waiver_confinement_filter_refuses_privilege_modes() {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    let measured = Instant::now();
    if let Some(why) = enforcement::scratch_short_of(4096) {
        enforcement::stood_down("waiver confinement mode filters", Some(&why), "cargo test --test seccomp_filter each_waiver_confinement_filter_refuses_privilege_modes -- --nocapture after the operator frees scratch space");
        return;
    }
    let root = resolute::storage::scratch::root().join(format!("waiver-modes-{}", resolute::session::live::new_id()));
    std::fs::create_dir(&root).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let _scratch = Scratch(root.clone());
    let path = root.join("mode");
    std::fs::write(&path, b"seed").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let fd = file.as_raw_fd();
    for (name, filter) in [
        ("IPC", resolute::sandbox::seccomp::host_ipc_confinement_filter()),
        ("network", resolute::sandbox::seccomp::network_confinement_filter()),
        ("local services", resolute::sandbox::seccomp::local_services_confinement_filter()),
    ] {
        for mode in [0o4755, 0o2755, 0o6755] {
            let control = in_child(|| {
                // SAFETY: fd is a live descriptor owned by this test.
                if unsafe { libc::fchmod(fd, mode) } == 0 { OK } else { WRONG_ERRNO }
            });
            assert_eq!(exited_with(control), Some(OK), "unfiltered {name} mode control failed");
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, mode, "the host did not retain the special mode control");
            eprintln!("unfiltered {name} special-mode {mode:o} control passed");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let status = in_child(|| {
                if filter.install_here().is_err() { return FILTER_FAILED; }
                // SAFETY: fd remains a live descriptor across this child.
                if unsafe { libc::fchmod(fd, mode) } != -1 { return NOT_BLOCKED; }
                if std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM) { return WRONG_ERRNO; }
                // SAFETY: this ordinary mode targets the same owned descriptor.
                if unsafe { libc::fchmod(fd, 0o755) } != 0 { return WRONG_ERRNO; }
                OK
            });
            assert_eq!(exited_with(status), Some(OK), "{name} failed privilege refusal and ordinary chmod for mode {mode:o}");
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o755);
            eprintln!("measured {name} installed filter mode {mode:o} refusal and ordinary 0755 control");
        }
    }
    eprintln!("independent waiver filters measured in {:?}", measured.elapsed());
}

#[test]
fn a_syscall_filter_waiver_keeps_chmod_privilege_modes_refused() {
    use std::os::unix::fs::PermissionsExt;
    let measured = Instant::now();
    if let Some(why) = enforcement::scratch_short_of(4096) {
        enforcement::stood_down("waived tool chmod", Some(&why), "cargo test --test seccomp_filter a_syscall_filter_waiver_keeps_chmod_privilege_modes_refused -- --nocapture after the operator frees scratch space");
        return;
    }
    let root = resolute::storage::scratch::root().join(format!("waived-tool-modes-{}", resolute::session::live::new_id()));
    std::fs::create_dir(&root).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let _scratch = Scratch(root.clone());
    let path = root.join("mode");
    std::fs::write(&path, b"seed").unwrap();
    let control = std::process::Command::new("/bin/sh").args(["-c", "chmod 6755 mode"]).current_dir(&root).output().unwrap();
    assert!(control.status.success(), "unconfined chmod control failed: {}", String::from_utf8_lossy(&control.stderr));
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o6755);
    for mode in ["u+s", "g+s"] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let confinement = resolute::sandbox::run::Confinement::standard().waived(resolute::sandbox::run::Waiver::SyscallFilter).with_wall_time(10);
        assert!(!confinement.seccomp && confinement.no_new_privs);
        let script = format!("chmod 0755 mode || exit 31; printf ordinary; if chmod {mode} mode; then exit 32; fi; printf refused");
        let done = resolute::security::door_server::with_executable(std::path::Path::new(env!("CARGO_BIN_EXE_resolute")), || {
            resolute::sandbox::run::confined("/bin/sh", &["-c", &script], &root, confinement, &resolute::security::egress::Allowlist::nothing())
        }).expect("waived tool must launch on the configured test host; the operator repairs host confinement if it cannot launch");
        assert!(done.stdout.starts_with(b"ordinary"), "waived ordinary chmod 0755 failed: exit={:?}, stderr={}", done.exit_code, String::from_utf8_lossy(&done.stderr));
        eprintln!("waived ordinary 0755 control passed before chmod {mode}; exit={:?}", done.exit_code);
        assert_eq!(done.exit_code, Some(0), "waived chmod {mode}: {}", String::from_utf8_lossy(&done.stderr));
        assert_eq!(done.stdout, b"ordinaryrefused");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o755);
        eprintln!("measured waived tool chmod {mode} refusal and ordinary 0755 control");
    }
    eprintln!("waived tool mode gate measured in {:?}", measured.elapsed());
}
