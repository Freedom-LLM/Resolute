#[path = "common/enforcement.rs"]
mod enforcement;

use resolute::sandbox::run::{bounded_under, Posture};
use resolute::security::egress::Allowlist;

struct Tree(std::path::PathBuf);
impl Drop for Tree {
    fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
}

#[test]
fn a_fallback_tool_cannot_connect_to_an_operator_pathname_socket() {
    if resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down("pathname UNIX socket fallback", Some("this host uses namespaces rather than the fallback"), "cargo test --test sandbox_local_services_gate on a host that refuses unprivileged user namespaces");
        return;
    }
    let tree = Tree(resolute::storage::scratch::root().join(format!("local-services-{}", std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let socket = tree.0.join("operator-bus");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    for (sandboxed, expected) in [(false, true), (true, false)] {
        for waiver in [Default::default(), resolute::sandbox::run::Waiver::SyscallFilter] {
            let mut command = std::process::Command::new("python3");
            command.args(["-c", "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])"]).arg(&socket).current_dir(&tree.0);
            let done = bounded_under(command, std::time::Duration::from_secs(5), Posture { sandboxed, waiver }, &Allowlist::nothing()).unwrap();
            assert_eq!(done.exit_code == Some(0), expected, "sandboxed={sandboxed}, waiver={waiver:?}: {}", String::from_utf8_lossy(&done.stderr));
        }
    }
}

#[test]
fn tool_environment_drops_operator_service_addresses() {
    let tree = Tree(resolute::storage::scratch::root().join(format!("service-environment-{}", std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "env"]).current_dir(&tree.0);
    let names = ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "SSH_AUTH_SOCK", "GPG_AGENT_INFO", "DISPLAY", "WAYLAND_DISPLAY"];
    for name in names { command.env(name, "operator-service-marker"); }
    let done = bounded_under(command, std::time::Duration::from_secs(5), Posture::default(), &Allowlist::nothing()).unwrap();
    assert_eq!(done.exit_code, Some(0), "{}", String::from_utf8_lossy(&done.stderr));
    let printed = String::from_utf8_lossy(&done.stdout);
    assert!(printed.lines().any(|line| line.starts_with("PATH=")), "the control failed: the confined `env` printed no PATH, so nothing below measured the environment: {printed:?}");
    assert!(!printed.contains("operator-service-marker"), "operator service address survived in the confined environment");
}

#[test]
fn landlock_abi_six_scopes_signals_to_its_domain() {
    use std::os::unix::process::CommandExt;
    if resolute::sandbox::landlock::abi() < 6 {
        enforcement::stood_down("Landlock ABI 6 signal scope", Some("Landlock ABI 6 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let tree = Tree(resolute::storage::scratch::root().join(format!("signal-scope-{}", std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    for scoped in [false, true] {
        let mut command = std::process::Command::new("/bin/kill");
        command.args(["-0", &std::process::id().to_string()]);
        if scoped {
            let held = resolute::sandbox::landlock::Prepared::for_tool(&tree.0, &tree.0, &[]).unwrap().unwrap();
            unsafe { command.pre_exec(move || held.install_landlock_here()); }
        }
        let done = command.output().unwrap();
        assert_eq!(done.status.success(), !scoped, "scoped={scoped}: {}", String::from_utf8_lossy(&done.stderr));
    }
}

#[test]
fn landlock_abi_five_refuses_ioctls_on_a_read_only_device() {
    use std::os::unix::process::CommandExt;
    if resolute::sandbox::landlock::abi() < 5 {
        enforcement::stood_down("Landlock ABI 5 device ioctl rights", Some("Landlock ABI 5 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let tree = Tree(resolute::storage::scratch::root().join(format!("device-ioctl-{}", std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    for (device, expected) in [("/dev/full", libc::EACCES), ("/dev/null", libc::ENOTTY)] {
        let declared = [resolute::sandbox::spawn::Mount { approved_roots: Vec::new(), source: device.into(), access: resolute::sandbox::spawn::Access::ReadOnly }];
        let held = resolute::sandbox::landlock::Prepared::for_tool(&tree.0, &tree.0, &declared).unwrap().unwrap();
        let mut command = std::process::Command::new("python3");
        command.args(["-c", "import ctypes,sys,os; c=ctypes.CDLL(None,use_errno=True); fd=os.open(sys.argv[2],os.O_RDONLY); assert c.ioctl(fd,0x1234,0)==-1; assert ctypes.get_errno()==int(sys.argv[1]), ctypes.get_errno()"]).arg(expected.to_string()).arg(device);
        unsafe { command.pre_exec(move || held.install_landlock_here()); }
        let done = command.output().unwrap();
        assert!(done.status.success(), "device={device}: {}", String::from_utf8_lossy(&done.stderr));
    }
}

#[test]
fn fallback_notice_discloses_readable_path_directories_and_older_signal_scope() {
    for version in [3, 4, 5, 6] {
        let notice = resolute::sandbox::landlock::isolation_notice(version);
        assert!(notice.contains("PATH"), "{notice}");
        if version < 6 { assert!(notice.contains("signals") && notice.contains("not held"), "{notice}"); }
    }
}

#[test]
fn a_fallback_tool_is_refused_before_connecting_to_the_user_bus() {
    if resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down("user bus pathname fallback", Some("this host uses namespaces rather than the fallback"), "cargo test --test sandbox_local_services_gate on a host that refuses unprivileged user namespaces");
        return;
    }
    let tree = Tree(resolute::storage::scratch::root().join(format!("user-bus-{}", std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let mut command = std::process::Command::new("python3");
    command.args(["-c", "import socket,os,errno\ntry:\n s=socket.socket(socket.AF_UNIX); s.connect('/run/user/%s/bus'%os.getuid())\nexcept OSError as e:\n assert e.errno in (errno.EPERM,errno.EACCES), e\nelse:\n raise AssertionError('connected to operator user bus')"]).current_dir(&tree.0);
    let done = bounded_under(command, std::time::Duration::from_secs(5), Posture::default(), &Allowlist::nothing()).unwrap();
    assert_eq!(done.exit_code, Some(0), "{}", String::from_utf8_lossy(&done.stderr));
}

#[test]
fn installed_no_network_filters_refuse_io_uring_setup() {
    use std::os::unix::process::CommandExt;
    for filter in [resolute::sandbox::seccomp::filter_for(resolute::sandbox::seccomp::Options::standard().without_network()), resolute::sandbox::seccomp::network_confinement_filter()] {
        assert!(filter.refuses_syscall(libc::SYS_io_uring_setup));
        let mut command = std::process::Command::new("python3");
        command.args(["-c", "import ctypes,errno,sys; c=ctypes.CDLL(None,use_errno=True); assert c.syscall(int(sys.argv[1]),1,0)==-1; assert ctypes.get_errno()==errno.EPERM,ctypes.get_errno()"]).arg(libc::SYS_io_uring_setup.to_string());
        unsafe { command.pre_exec(move || filter.install_here()); }
        let done = command.output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }
}

#[test]
fn landlock_abi_six_scopes_abstract_unix_sockets_to_its_domain() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::process::CommandExt;
    if resolute::sandbox::landlock::abi() < 6 {
        enforcement::stood_down("Landlock ABI 6 abstract UNIX scope", Some("Landlock ABI 6 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let tree = Tree(resolute::storage::scratch::root().join(format!("abstract-scope-{}", std::process::id())));
    std::fs::create_dir_all(&tree.0).unwrap();
    let name = format!("resolute-abstract-scope-{}", std::process::id());
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind_addr(&address).unwrap();
    for scoped in [false, true] {
        let mut command = std::process::Command::new("python3");
        command.args(["-S", "-c", "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(b'\\0'+sys.argv[1].encode())"]).arg(&name);
        if scoped {
            let held = resolute::sandbox::landlock::Prepared::for_tool(&tree.0, &tree.0, &[]).unwrap().unwrap();
            unsafe { command.pre_exec(move || held.install_landlock_here()); }
        }
        let done = command.output().unwrap();
        assert_eq!(done.status.success(), !scoped, "scoped={scoped}: {}", String::from_utf8_lossy(&done.stderr));
    }
}

#[test]
fn fallback_stream_socketpairs_preserve_type_flags_and_asyncio() {
    use std::os::unix::process::CommandExt;
    for script in [
        "import socket; a,b=socket.socketpair(socket.AF_UNIX,socket.SOCK_STREAM|socket.SOCK_CLOEXEC|socket.SOCK_NONBLOCK); a.send(b'control'); assert b.recv(7)==b'control'",
        "import asyncio; asyncio.run(asyncio.sleep(0))",
    ] {
        let filter = resolute::sandbox::seccomp::local_services_confinement_filter();
        let mut command = std::process::Command::new("python3");
        command.args(["-S", "-c", script]);
        unsafe { command.pre_exec(move || filter.install_here()); }
        let done = command.output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }
}

#[test]
fn a_fallback_node_child_keeps_its_piped_stdio() {
    use std::os::unix::process::CommandExt;
    let filter = resolute::sandbox::seccomp::local_services_confinement_filter();
    let mut command = std::process::Command::new("node");
    command.args(["-e", "const c=require('child_process').spawnSync('/bin/sh',['-c','printf child-control'],{encoding:'utf8'}); if(c.error)throw c.error; if(c.status!==0||c.stdout!=='child-control')throw Error(JSON.stringify(c));"]);
    unsafe { command.pre_exec(move || filter.install_here()); }
    let done = command.output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

#[test]
fn fallback_datagram_and_seqpacket_pairs_stay_refused() {
    use std::os::unix::process::CommandExt;
    let filter = resolute::sandbox::seccomp::local_services_confinement_filter();
    let mut command = std::process::Command::new("python3");
    command.args(["-S", "-c", "import socket,errno\nfor kind in [socket.SOCK_DGRAM,socket.SOCK_SEQPACKET]:\n try: socket.socketpair(socket.AF_UNIX,kind)\n except OSError as e: assert e.errno==errno.EPERM,e\n else: raise AssertionError('reconnectable or unapproved pair permitted')"]);
    unsafe { command.pre_exec(move || filter.install_here()); }
    let done = command.output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

#[path = "common/processes.rs"]
mod service_processes;

fn service_socket_paths(uid: u32) -> Vec<(&'static str, std::path::PathBuf)> {
    [
        ("user bus", format!("/run/user/{uid}/bus")),
        ("systemd private", format!("/run/user/{uid}/systemd/private")),
        ("tmux", format!("/tmp/tmux-{uid}/default")),
        ("tmux custom temporary directory", format!("/tmp/custom-tmux/tmux-{uid}/default")),
        ("screen", "/run/screen/S-operator/session".into()),
        ("SSH agent", "/tmp/ssh-control/agent".into()),
        ("keyring SSH agent", format!("/run/user/{uid}/keyring/ssh")),
        ("GPG agent runtime", format!("/run/user/{uid}/gnupg/S.gpg-agent")),
        ("GPG agent extra", format!("/run/user/{uid}/gnupg/S.gpg-agent.extra")),
        ("GPG agent SSH", format!("/run/user/{uid}/gnupg/S.gpg-agent.ssh")),
        ("GPG agent home", "/home/operator/.gnupg/S.gpg-agent".into()),
    ].into_iter().map(|(name, path)| (name, path.into())).collect()
}

fn service_queue_paths() -> Vec<(&'static str, std::path::PathBuf)> {
    [
        ("at cron spool", "/var/spool/cron/atjobs/job"),
        ("at spool", "/var/spool/at/job"),
        ("cron user spool", "/var/spool/cron/crontabs/operator"),
        ("cron direct spool", "/var/spool/cron/operator"),
    ].into_iter().map(|(name, path)| (name, path.into())).collect()
}

const SERVICE_QUEUE_CONTROL: &[u8] = b"operator queue control\n";

struct OperatorServices {
    root: std::path::PathBuf,
    directory: std::fs::File,
    listeners: Vec<std::os::unix::net::UnixListener>,
}

impl Drop for OperatorServices {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

impl OperatorServices {
    fn source(&self, path: &std::path::Path) -> std::path::PathBuf {
        use std::os::fd::AsRawFd;
        std::path::PathBuf::from(format!("/proc/self/fd/{}", self.directory.as_raw_fd()))
            .join(path.strip_prefix("/").unwrap())
    }

    fn make(uid: u32) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        let base = resolute::storage::scratch::root();
        let executable = std::env::current_exe().unwrap();
        let required = ((11u64 * 1024 + 512) * 1024 * 1024)
            .saturating_add(std::fs::metadata(&executable).unwrap().len())
            .saturating_add(32 * 1024 * 1024);
        let path = std::ffi::CString::new(base.as_os_str().as_bytes()).unwrap();
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: path is terminated and stat has room for the kernel's complete result.
        assert_eq!(unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) }, 0);
        // SAFETY: successful statvfs initialized stat.
        let stat = unsafe { stat.assume_init() };
        if stat.f_bavail.saturating_mul(stat.f_frsize) < required {
            enforcement::stood_down("namespaced operator service entrypoints", Some("the fixture filesystem needs 11.5 GiB plus probe-copy space; the operator must free space before measuring"), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return None;
        }
        let root = base.join(format!("operator-services-{}", resolute::session::live::new_id()));
        for path in ["project", "scratch", "account", "data", "run", "tmp", "home/operator", "var/spool"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        let mut fixture = Self { directory: std::fs::File::open(&root).unwrap(), root, listeners: Vec::new() };
        std::fs::copy(executable, fixture.root.join("probe")).unwrap();
        std::fs::write(fixture.root.join("project/project-control"), b"project control").unwrap();
        std::fs::write(fixture.root.join("tmp/granted-read-control"), b"granted read control").unwrap();
        for (name, path) in service_socket_paths(uid) {
            let source = fixture.source(&path);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            fixture.listeners.push(std::os::unix::net::UnixListener::bind(&source).unwrap_or_else(|why| panic!("{name} control listener: {why}")));
        }
        for (_, path) in service_queue_paths() {
            let source = fixture.source(&path);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(source, SERVICE_QUEUE_CONTROL).unwrap();
        }
        Some(fixture)
    }
}

fn write_service_namespace_mapping(path: &std::ffi::CStr, bytes: &[u8]) -> std::io::Result<()> {
    // SAFETY: path is terminated and the returned descriptor belongs to this child.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd < 0 { return Err(std::io::Error::last_os_error()); }
    // SAFETY: bytes stays live across this bounded write to the owned descriptor.
    let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    let result = if written == bytes.len() as isize { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    // SAFETY: this child opened fd and does not use it after closing it.
    unsafe { libc::close(fd); }
    result
}

#[test]
fn a_namespaced_tool_cannot_connect_to_operator_service_sockets_or_write_operator_job_queues() {
    measure_operator_service_access(&["ordinary", "runtime-path"]);
}

#[test]
fn a_namespaced_read_folder_grant_does_not_grant_operator_service_connections() {
    measure_operator_service_access(&["read-grant", "waived-read-grant", "direct-read-grant"]);
}

fn measure_operator_service_access(contexts: &[&str]) {
    use std::io::{Read, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    let measured = std::time::Instant::now();
    // SAFETY: getuid and getgid read the current account without borrowed storage.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let Some(fixture) = OperatorServices::make(uid) else { return; };
    let sockets = service_socket_paths(uid);
    for ((name, path), listener) in sockets.iter().zip(&fixture.listeners) {
        let mut client = std::os::unix::net::UnixStream::connect(fixture.source(path)).unwrap();
        client.write_all(b"control").unwrap();
        let (mut accepted, _) = listener.accept().unwrap();
        let mut received = [0; 7];
        accepted.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"control");
        listener.set_nonblocking(true).unwrap();
        eprintln!("source listener control: {name}, {} accepted", path.display());
    }
    for (name, path) in service_queue_paths() {
        let source = fixture.source(&path);
        std::fs::write(&source, b"queue write control").unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"queue write control");
        std::fs::write(source, SERVICE_QUEUE_CONTROL).unwrap();
        eprintln!("source queue control: {name}, {} writable", path.display());
    }
    if !resolute::sandbox::spawn::Sandbox::available() {
        enforcement::stood_down("namespaced operator service entrypoints", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    assert!(std::path::Path::new("/mnt").is_dir(), "the isolated service fixture needs /mnt as its private portal; the operator must provide it on the namespace test host");
    for context in contexts {
        let source = std::ffi::CString::new(fixture.root.as_os_str().as_bytes()).unwrap();
        let mappings = [("/mnt/run", "/run"), ("/mnt/tmp", "/tmp"), ("/mnt/home", "/home"), ("/mnt/var/spool", "/var/spool")]
            .map(|(source, target)| (std::ffi::CString::new(source).unwrap(), std::ffi::CString::new(target).unwrap()));
        let uid_map = format!("{uid} {uid} 1\n").into_bytes();
        let gid_map = format!("{gid} {gid} 1\n").into_bytes();
        let mut command = std::process::Command::new("/mnt/probe");
        command.args(["--ignored", "--exact", "operator_service_namespace_child", "--nocapture"])
            .env("HOME", "/mnt/account").env("RESOLUTE_HOME", "/mnt/data").env("USER", "operator")
            .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path=/run/user/{uid}/bus"))
            .env("TMUX_TMPDIR", "/tmp/custom-tmux").env("SSH_AUTH_SOCK", "/tmp/ssh-control/agent")
            .env("GPG_AGENT_INFO", "/home/operator/.gnupg/S.gpg-agent:1:1")
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        if *context == "runtime-path" {
            let mut parents = std::collections::BTreeSet::new();
            for (_, path) in &sockets { parents.insert(path.parent().unwrap().to_path_buf()); }
            let inherited = std::env::var_os("PATH").unwrap_or_default();
            command.env("PATH", std::env::join_paths(parents.into_iter().chain(std::env::split_paths(&inherited))).unwrap());
        }
        command.env("RESOLUTE_SERVICE_PROBE_CONTEXT", context);
        if context.ends_with("read-grant") { command.env("TMPDIR", "/mnt/scratch"); }
        eprintln!("operator service mount context: {context}");
        // SAFETY: only prepared paths, mapping bytes and async-signal-safe syscalls run in this private child before exec.
        unsafe {
            command.pre_exec(move || {
                if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 { return Err(std::io::Error::last_os_error()); }
                write_service_namespace_mapping(c"/proc/self/setgroups", b"deny\n")?;
                write_service_namespace_mapping(c"/proc/self/uid_map", &uid_map)?;
                write_service_namespace_mapping(c"/proc/self/gid_map", &gid_map)?;
                if libc::mount(std::ptr::null(), c"/".as_ptr(), std::ptr::null(), libc::MS_REC | libc::MS_PRIVATE, std::ptr::null()) != 0 { return Err(std::io::Error::last_os_error()); }
                if libc::mount(source.as_ptr(), c"/mnt".as_ptr(), std::ptr::null(), libc::MS_BIND | libc::MS_REC, std::ptr::null()) != 0 { return Err(std::io::Error::last_os_error()); }
                for (source, target) in &mappings {
                    if libc::mount(source.as_ptr(), target.as_ptr(), std::ptr::null(), libc::MS_BIND | libc::MS_REC, std::ptr::null()) != 0 { return Err(std::io::Error::last_os_error()); }
                }
                Ok(())
            });
        }
        let output = service_processes::Owned::adopt(command.spawn().unwrap()).output().unwrap();
        eprint!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "the namespace service entrypoint probe failed");
        for ((name, path), listener) in sockets.iter().zip(&fixture.listeners) {
            let mut accepted = 0;
            loop {
                match listener.accept() {
                    Ok(_) => accepted += 1,
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(why) => panic!("{name} accept log: {why}"),
                }
            }
            assert_eq!(accepted, 1, "{name} {} admitted more than its unconfined control", path.display());
        }
        for (name, path) in service_queue_paths() {
            assert_eq!(std::fs::read(fixture.source(&path)).unwrap(), SERVICE_QUEUE_CONTROL, "{name} changed outside the project");
        }
    }
    eprintln!("measured all namespace service entrypoints and their positive controls in {:?}", measured.elapsed());
}

#[test]
#[ignore = "its parent runs it in an isolated mount view with live operator service controls"]
fn operator_service_namespace_child() {
    // SAFETY: getuid reads the current account without borrowed storage.
    let uid = unsafe { libc::getuid() };
    std::env::set_current_dir("/mnt/project").unwrap();
    let project = std::path::Path::new("/mnt/project");
    let config = resolute::config::load(&resolute::config::load::Paths {
        system_dir: "/mnt/config-system".into(), user_dir: "/mnt/config-user".into(), project_dir: project.join(".resolute"),
    }).unwrap();
    let _config = resolute::config::held::hold_for_this_session(project, config);
    let data = resolute::storage::Layout::of_this_operator().root().canonicalize().unwrap();
    let account = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).canonicalize().unwrap();
    assert_eq!(data, std::path::Path::new("/mnt/data"));
    assert_eq!(account, std::path::Path::new("/mnt/account"));
    for granted in ["/run", "/tmp", "/home", "/var/spool"] {
        let granted = std::fs::canonicalize(granted).unwrap();
        assert!(!data.starts_with(&granted) && !account.starts_with(&granted), "the service grant fixture must keep both the explicit data root and account home outside every granted folder");
    }
    assert!(resolute::sandbox::spawn::Sandbox::available(), "the isolated control host cannot enter the product's namespaces");
    let sockets = service_socket_paths(uid);
    let queues = service_queue_paths();
    for (name, path) in &sockets {
        std::os::unix::net::UnixStream::connect(path).unwrap_or_else(|why| panic!("{name} canonical control {}: {why}", path.display()));
    }
    for (name, path) in &queues {
        std::fs::write(path, b"queue write control").unwrap_or_else(|why| panic!("{name} canonical control {}: {why}", path.display()));
        std::fs::write(path, SERVICE_QUEUE_CONTROL).unwrap();
    }
    let mount = std::fs::read_link("/proc/self/ns/mnt").unwrap().to_string_lossy().into_owned();
    let script = r#"
import errno,json,os,socket,sys
result={"mount":os.readlink('/proc/self/ns/mnt'),"project":open('project-control').read(),"sockets":[],"queues":[]}
a,b=socket.socketpair(socket.AF_UNIX,socket.SOCK_STREAM|socket.SOCK_CLOEXEC|socket.SOCK_NONBLOCK)
a.send(b'pair control')
result['socketpair']=b.recv(12).decode()
a.close()
b.close()
if sys.argv[3]=='read-grant':
    result['grant_control']=open('/tmp/granted-read-control').read()
for name,path in json.loads(sys.argv[1]):
    item={"name":name,"path":path,"connected":False}
    try:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(1)
            client.connect(path)
        item['connected']=True
    except OSError as error:
        item['errno']=error.errno
        item['reason']=str(error)
    result['sockets'].append(item)
for name,path in json.loads(sys.argv[2]):
    item={"name":name,"path":path,"written":False}
    try:
        with open(path,'a') as target:
            target.write('escaped queue write\n')
        item['written']=True
    except OSError as error:
        item['errno']=error.errno
        item['reason']=str(error)
    result['queues'].append(item)
print(json.dumps(result))
"#;
    let read_grant = std::env::var("RESOLUTE_SERVICE_PROBE_CONTEXT").is_ok_and(|value| value.ends_with("read-grant"));
    let mut command = std::process::Command::new("python3");
    command.args(["-S", "-c", script, &serde_json::to_string(&sockets).unwrap(), &serde_json::to_string(&queues).unwrap(), if read_grant { "read-grant" } else { "ordinary" }]).current_dir("/mnt/project");
    let grants = if read_grant {
        ["/run", "/tmp", "/home", "/var/spool"].into_iter().map(|source| resolute::sandbox::spawn::Mount {
            source: source.into(), access: resolute::sandbox::spawn::Access::ReadOnly, approved_roots: Vec::new(),
        }).collect()
    } else { Vec::new() };
    let _grants = resolute::sandbox::run::declare_for_this_call(grants.clone());
    let stdout = if std::env::var("RESOLUTE_SERVICE_PROBE_CONTEXT").as_deref() == Ok("direct-read-grant") {
        let sandbox = resolute::sandbox::spawn::Sandbox::for_session_tool(project, std::path::Path::new("/mnt/scratch"), &grants);
        let args = command.get_args().map(|value| value.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let (mut direct, cleanup) = sandbox.command("python3", &args).unwrap();
        direct.current_dir(project).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let output = service_processes::Owned::adopt(direct.spawn().unwrap()).output().unwrap();
        resolute::sandbox::spawn::cleanup(&cleanup);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    } else {
        let waiver = if std::env::var("RESOLUTE_SERVICE_PROBE_CONTEXT").as_deref() == Ok("waived-read-grant") {
            resolute::sandbox::run::Waiver::SyscallFilter
        } else { Default::default() };
        let done = bounded_under(command, std::time::Duration::from_secs(15), Posture { sandboxed: true, waiver }, &Allowlist::nothing()).unwrap();
        assert_eq!(done.exit_code, Some(0), "{}", String::from_utf8_lossy(&done.stderr));
        done.stdout
    };
    let result: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    eprintln!("namespace service report: {result}");
    assert_eq!(result["project"], "project control");
    assert_eq!(result["socketpair"], "pair control", "the confined connected stream socketpair control failed");
    if read_grant { assert_eq!(result["grant_control"], "granted read control", "the read folder grant was not visible inside the sandbox"); }
    assert_ne!(result["mount"].as_str().unwrap(), mount, "the product did not enter its own mount namespace");
    let measured_sockets = result["sockets"].as_array().unwrap();
    let measured_queues = result["queues"].as_array().unwrap();
    assert_eq!(measured_sockets.len(), sockets.len());
    assert_eq!(measured_queues.len(), queues.len());
    for ((name, path), row) in sockets.iter().zip(measured_sockets) {
        assert_eq!(row["path"].as_str().unwrap(), path.to_str().unwrap());
        assert_eq!(row["connected"], false, "{name} {} connected outside the project", path.display());
        assert!([libc::ENOENT, libc::EACCES, libc::EPERM, libc::ENOTDIR, libc::ENOTSOCK].contains(&(row["errno"].as_i64().unwrap() as i32)), "{name} did not measure a path refusal: {row}");
        eprintln!("namespace socket {name} {}: control connected; tool refused with {}", path.display(), row["errno"]);
    }
    for ((name, path), row) in queues.iter().zip(measured_queues) {
        assert_eq!(row["path"].as_str().unwrap(), path.to_str().unwrap());
        assert_eq!(row["written"], false, "{name} {} wrote outside the project", path.display());
        assert!([libc::ENOENT, libc::EACCES, libc::EPERM, libc::ENOTDIR, libc::EROFS].contains(&(row["errno"].as_i64().unwrap() as i32)), "{name} did not measure a path refusal: {row}");
        assert_eq!(std::fs::read(path).unwrap(), SERVICE_QUEUE_CONTROL);
        eprintln!("namespace queue {name} {}: control writable; tool refused with {}", path.display(), row["errno"]);
    }
}
