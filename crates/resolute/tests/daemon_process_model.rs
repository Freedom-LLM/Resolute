#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use resolute::daemon::log::DaemonLog;
use resolute::daemon::sessions::{DetachReason, DetachedSession, NoSessions, SessionSupervisor};
use resolute::daemon::state::LifecycleState;
use resolute::daemon::{Daemon, DaemonSettings};

struct Tree {
    pub root: PathBuf,
}

impl Tree {
    fn new(name: &str) -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-daemon-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Tree { root }
    }

    fn settings(&self, grace: u64) -> DaemonSettings {
        DaemonSettings {
            layout: resolute::storage::Layout::at(&self.root),
            shutdown_grace_secs: grace,
            max_concurrent_sessions: 10,
            max_concurrent_tool_executions: 20,
            session_memory_budget_mb: 512,
            total_memory_budget_mb: 4096,
            foreground: false,
            log_level: resolute::daemon::log::Level::Info,
            log_lifecycle: resolute::storage::logrotate::LogLifecycle::default(),
            perms: resolute::storage::perms::Policy::default(),
            mcp: resolute::mcp::provider::Settings::default(),
            stores: resolute::storage::stores::Roots::under_home(&resolute::storage::Layout::at(
                &self.root,
            )),
            config: None,
        }
    }

    fn log(&self) -> Arc<DaemonLog> {
        Arc::new(DaemonLog::open(&self.root.join("daemon.log"), false).unwrap())
    }

    fn log_body(&self) -> String {
        reads::absent_or_read(&self.root.join("daemon.log"))
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Default)]
struct StubbornSessions {
    notified: std::sync::atomic::AtomicBool,
    detached: std::sync::Mutex<Vec<DetachedSession>>,
}

impl SessionSupervisor for StubbornSessions {
    fn active_count(&self) -> usize {
        1
    }
    fn detached_count(&self) -> usize {
        self.detached.lock().unwrap().len()
    }
    fn notify_shutdown(&self) {
        self.notified
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    fn detach_remaining(&self) -> Vec<DetachedSession> {
        let session = DetachedSession {
            id: "s_stubborn".into(),
            reason: DetachReason::Shutdown,
        };
        self.detached.lock().unwrap().push(session.clone());
        vec![session]
    }
    fn recover_crashed(&self) -> Vec<DetachedSession> {
        Vec::new()
    }
}

struct CrashedSessions;

impl SessionSupervisor for CrashedSessions {
    fn active_count(&self) -> usize {
        0
    }
    fn detached_count(&self) -> usize {
        2
    }
    fn notify_shutdown(&self) {}
    fn detach_remaining(&self) -> Vec<DetachedSession> {
        Vec::new()
    }
    fn recover_crashed(&self) -> Vec<DetachedSession> {
        vec![
            DetachedSession {
                id: "s_9f2c".into(),
                reason: DetachReason::CrashRecovery,
            },
            DetachedSession {
                id: "s_1a4b".into(),
                reason: DetachReason::CrashRecovery,
            },
        ]
    }
}

async fn with_daemon<F, Fut>(daemon: Arc<Daemon>, body: F)
where
    F: FnOnce(Arc<Daemon>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let running = Arc::clone(&daemon);
    let handle = tokio::spawn(async move { running.run().await });

    for _ in 0..200 {
        if daemon.lifecycle().get() == LifecycleState::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        daemon.lifecycle().get(),
        LifecycleState::Running,
        "daemon never reached running"
    );

    body(Arc::clone(&daemon)).await;

    daemon.request_shutdown();
    let result = tokio::time::timeout(Duration::from_secs(10), handle).await;
    result
        .expect("daemon did not exit in time")
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn starts_and_accepts_a_socket_connection() {
    let tree = Tree::new("accept");
    let settings = tree.settings(0);
    let socket = settings.layout.socket();
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));

    let log_path = tree.root.join("daemon.log");
    with_daemon(Arc::clone(&daemon), |_| async move {
        let stream = tokio::net::UnixStream::connect(&socket).await;
        assert!(
            stream.is_ok(),
            "the daemon must accept a connection: {stream:?}"
        );

        for _ in 0..200 {
            if reads::absent_or_read(&log_path).contains("client connected")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the daemon never logged the accepted connection");
    })
    .await;

    assert!(tree.log_body().contains("client connected"));
}

#[tokio::test]
async fn the_daemons_own_user_is_admitted_by_the_uid_check() {
    let tree = Tree::new("uidcheck");
    let settings = tree.settings(0);
    let socket = settings.layout.socket();
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));
    let log_path = tree.root.join("daemon.log");

    with_daemon(Arc::clone(&daemon), |_| async move {
        let _stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
        for _ in 0..200 {
            if reads::absent_or_read(&log_path).contains("client connected")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the operator's own connection was never accepted");
    })
    .await;

    let log = tree.log_body();
    assert!(
        !log.contains("refused a connection"),
        "the daemon refused its own operator: {log}"
    );

    let me = unsafe { libc::getuid() };
    assert!(resolute::sandbox::kill::uid_permitted(me, me));
    assert!(
        !resolute::sandbox::kill::uid_permitted(me.wrapping_add(1), me),
        "another user's UID is admitted"
    );
}

#[tokio::test]
async fn creates_its_own_socket_when_systemd_is_absent() {
    let tree = Tree::new("selfmanaged");
    let settings = tree.settings(0);
    let socket = settings.layout.socket();
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&daemon), |_| {
        let socket = socket.clone();
        async move {
            assert!(
                socket.exists(),
                "self-managed mode must create the socket file"
            );
        }
    })
    .await;

    assert!(tree.log_body().contains("self-managed socket"));
    assert!(
        !socket.exists(),
        "the daemon must clean up its own socket file"
    );
}

#[tokio::test]
async fn writes_a_pid_file_and_removes_it_on_exit() {
    let tree = Tree::new("pidfile");
    let settings = tree.settings(0);
    let pid_path = settings.layout.pid();
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&daemon), |_| {
        let pid_path = pid_path.clone();
        async move {
            let body = std::fs::read_to_string(&pid_path).unwrap();
            assert_eq!(body.trim(), std::process::id().to_string());
        }
    })
    .await;

    assert!(
        !pid_path.exists(),
        "the PID file must not outlive the daemon"
    );
}

#[tokio::test]
async fn crash_recovery_runs_at_startup_and_reports() {
    let tree = Tree::new("recovery");
    let daemon = Arc::new(Daemon::new(
        tree.settings(0),
        tree.log(),
        Arc::new(CrashedSessions),
    ));

    with_daemon(Arc::clone(&daemon), |_| async {}).await;

    let body = tree.log_body();
    assert!(
        body.contains("2 sessions recovered from crash: s_9f2c, s_1a4b"),
        "{body}"
    );
    assert!(body.contains("resolute resume <id>"), "{body}");
}

#[tokio::test]
async fn a_clean_start_says_nothing_about_recovery() {
    let tree = Tree::new("no-recovery");
    let daemon = Arc::new(Daemon::new(tree.settings(0), tree.log(), NoSessions::new()));
    with_daemon(Arc::clone(&daemon), |_| async {}).await;
    assert!(!tree.log_body().contains("recovered from crash"));
}

#[tokio::test]
async fn shutdown_walks_the_lifecycle_in_order() {
    let tree = Tree::new("lifecycle");
    let daemon = Arc::new(Daemon::new(tree.settings(0), tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&daemon), |_| async {}).await;

    assert_eq!(daemon.lifecycle().get(), LifecycleState::Stopped);

    let body = tree.log_body();
    let order: Vec<usize> = [
        "starting -> running",
        "running -> draining",
        "draining -> detaching",
        "detaching -> stopped",
    ]
    .iter()
    .map(|needle| {
        body.find(needle)
            .unwrap_or_else(|| panic!("missing '{needle}' in:\n{body}"))
    })
    .collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "states logged out of order:\n{body}"
    );
}

#[tokio::test]
async fn a_zero_grace_period_detaches_immediately() {
    let tree = Tree::new("grace-zero");
    let sessions = Arc::new(StubbornSessions::default());
    let daemon = Arc::new(Daemon::new(
        tree.settings(0),
        tree.log(),
        Arc::clone(&sessions) as Arc<_>,
    ));

    let started = std::time::Instant::now();
    with_daemon(Arc::clone(&daemon), |_| async {}).await;
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(5),
        "a zero grace period must not wait: {elapsed:?}"
    );
    assert!(tree.log_body().contains("grace period is 0"));
    assert_eq!(
        sessions.detached_count(),
        1,
        "the stubborn session must be detached"
    );
}

#[tokio::test]
async fn sessions_that_outlast_the_grace_period_are_detached() {
    let tree = Tree::new("grace-expiry");
    let sessions = Arc::new(StubbornSessions::default());
    let daemon = Arc::new(Daemon::new(
        tree.settings(1),
        tree.log(),
        Arc::clone(&sessions) as Arc<_>,
    ));

    with_daemon(Arc::clone(&daemon), |_| async {}).await;

    assert!(
        sessions.notified.load(std::sync::atomic::Ordering::SeqCst),
        "sessions must be notified that shutdown is in progress"
    );
    let body = tree.log_body();
    assert!(body.contains("grace period 1s"), "{body}");
    assert!(
        body.contains("session s_stubborn detached (shutdown)"),
        "{body}"
    );
    assert!(body.contains("1 session(s) detached"), "{body}");
}

#[tokio::test]
async fn an_empty_daemon_does_not_wait_out_the_grace_period() {
    let tree = Tree::new("grace-empty");
    let daemon = Arc::new(Daemon::new(
        tree.settings(300),
        tree.log(),
        NoSessions::new(),
    ));

    let started = std::time::Instant::now();
    with_daemon(Arc::clone(&daemon), |_| async {}).await;
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "an empty daemon waited out the grace period"
    );
}

#[tokio::test]
async fn no_new_sessions_once_draining() {
    let tree = Tree::new("draining");
    let daemon = Arc::new(Daemon::new(tree.settings(0), tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&daemon), |d| async move {
        assert!(
            d.lifecycle().accepting(),
            "a running daemon accepts sessions"
        );
    })
    .await;

    assert!(
        !daemon.lifecycle().accepting(),
        "a stopped daemon accepts nothing"
    );
}

#[tokio::test]
async fn a_second_daemon_refuses_to_start() {
    let tree = Tree::new("single");
    let settings = tree.settings(0);
    let first = Arc::new(Daemon::new(settings.clone(), tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&first), |_| {
        let settings = settings.clone();
        let log = tree.log();
        async move {
            let second = Daemon::new(settings, log, NoSessions::new());
            let err = second
                .run()
                .await
                .expect_err("a second daemon must refuse to start");
            assert!(err.to_string().contains("already running"), "{err}");
        }
    })
    .await;
}

#[tokio::test]
async fn the_diagnostic_dump_carries_everything_declared() {
    let tree = Tree::new("diagnostics");
    let settings = tree.settings(0);
    let socket = settings.layout.socket();
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&daemon), |d| async move {
        let _client = tokio::net::UnixStream::connect(&socket).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let dump = d.diagnostic_dump();
        assert!(dump.contains("state=running"), "{dump}");
        assert!(dump.contains("uptime="), "{dump}");
        assert!(dump.contains("connections=1"), "{dump}");
        assert!(dump.contains("active_sessions=0"), "{dump}");
        assert!(dump.contains("detached_sessions=0"), "{dump}");
        assert!(dump.contains("session_mem=512MB"), "{dump}");
    })
    .await;
}

#[test]
fn settings_come_from_config_with_the_declared_defaults() {
    let home = PathBuf::from("/home/op/.resolute");
    let cfg = resolute::config::load(&resolute::config::load::Paths {
        system_dir: PathBuf::from("/nonexistent/system"),
        user_dir: PathBuf::from("/nonexistent/user"),
        project_dir: PathBuf::from("/nonexistent/project"),
    })
    .unwrap();

    let s = DaemonSettings::from_config(&cfg, &home);
    assert_eq!(s.layout.socket(), home.join("resolute.sock"));
    assert_eq!(s.layout.daemon_log(), home.join("daemon.log"));
    assert_eq!(s.shutdown_grace_secs, 30);
    assert_eq!(s.max_concurrent_sessions, 10);
    assert_eq!(s.max_concurrent_tool_executions, 20);
    assert_eq!(s.session_memory_budget_mb, 512);
    assert_eq!(s.total_memory_budget_mb, 4096);
}

#[tokio::test]
async fn the_daemon_creates_the_storage_tree_at_startup() {
    let tree = Tree::new("storage-tree");
    let daemon = Arc::new(Daemon::new(tree.settings(0), tree.log(), NoSessions::new()));

    let root = tree.root.clone();
    with_daemon(Arc::clone(&daemon), |_| {
        let root = root.clone();
        async move {
            for dir in [
                "sessions",
                "memory",
                "models",
                "tools",
                "tools/canary",
                "plugins",
                "skills",
                "modes",
                "agents",
                "systemd/user",
            ] {
                assert!(root.join(dir).is_dir(), "the layout requires {dir}/");
            }
            assert!(
                !root.join("registry_cache").exists(),
                "the daemon created registry_cache/, and there is no registry"
            );
            assert!(
                root.join("skills").is_dir(),
                "the skills directory is where a flat file goes"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn the_daemons_own_files_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let tree = Tree::new("storage-perms");
    let settings = tree.settings(0);
    let socket = settings.layout.socket();
    let log_path = settings.layout.daemon_log();
    let pid_path = settings.layout.pid();
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));

    with_daemon(Arc::clone(&daemon), |_| async move {
        for path in [&log_path, &socket, &pid_path] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode & 0o077,
                0,
                "{} is group/world accessible ({mode:04o})",
                path.display()
            );
        }
    })
    .await;
}

#[tokio::test]
async fn an_oversized_log_is_rotated_on_startup() {
    let tree = Tree::new("storage-rotate");
    let mut settings = tree.settings(0);
    settings.log_lifecycle = resolute::storage::logrotate::LogLifecycle {
        max_size_mb: 1,
        ..Default::default()
    };

    let line = format!("[{}.{:03}] [info] Rotation fixture\n", 1_800_000_000, 0);
    let bytes = line.repeat((2 * 1024 * 1024) / line.len() + 1);
    let mut file = resolute::storage::perms::create_with_mode(
        &settings.layout.daemon_log(),
        resolute::storage::perms::Class::Data,
        resolute::storage::perms::Policy::default(),
    ).unwrap();
    std::io::Write::write_all(&mut file, bytes.as_bytes()).unwrap();
    drop(file);

    let rotated = tree.root.join("daemon.log.1");
    let daemon = Arc::new(Daemon::new(settings, tree.log(), NoSessions::new()));

    let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    with_daemon(Arc::clone(&daemon), |_| {
        let rotated = rotated.clone();
        let held = Arc::clone(&held);
        async move {
            assert!(
                rotated.exists(),
                "the oversized log should have rotated to daemon.log.1"
            );
            held.store(
                reads::absent_or_read(&rotated).len(),
                std::sync::atomic::Ordering::SeqCst,
            );
        }
    })
    .await;
    assert!(held.load(std::sync::atomic::Ordering::SeqCst) >= bytes.len());
    assert_eq!(
        reads::absent_or_read(&rotated).len(),
        held.load(std::sync::atomic::Ordering::SeqCst),
        "the daemon went on writing into the file it rotated away, so the live log \
         stays empty and the rotated one grows without a limit"
    );
    assert!(
        tree.log_body().contains("daemon log rotated"),
        "the daemon's own lines after rotating are not in the live log: {:?}",
        tree.log_body()
    );
}

#[tokio::test]
async fn a_log_that_outgrows_its_limit_while_the_daemon_runs_is_rotated() {
    let tree = Tree::new("running-rotate");
    let mut settings = tree.settings(0);
    settings.log_lifecycle = resolute::storage::logrotate::LogLifecycle {
        max_size_mb: 1,
        ..Default::default()
    };
    let log = tree.log();
    let daemon = Arc::new(Daemon::new(settings, Arc::clone(&log), NoSessions::new()));
    let rotated = tree.root.join("daemon.log.1");

    with_daemon(Arc::clone(&daemon), |_| {
        let rotated = rotated.clone();
        let log = Arc::clone(&log);
        async move {
            assert!(!rotated.exists(), "a small log was rotated at startup");
            let filler = "x".repeat(1024);
            for _ in 0..1100 {
                log.write(&filler);
            }
            let mut waited = 0;
            while !rotated.exists() && waited < 50 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                waited += 1;
            }
            assert!(
                rotated.exists(),
                "a log past its size limit is left to grow for as long as the daemon runs"
            );
            let held = reads::absent_or_read(&rotated).len();
            log.write("written after the rotation");
            assert_eq!(
                reads::absent_or_read(&rotated).len(),
                held,
                "the daemon writes into the file it rotated away"
            );
        }
    })
    .await;
    assert!(
        tree.log_body().contains("written after the rotation"),
        "a line written after the rotation is not in the live log"
    );
}

#[tokio::test]
async fn a_shutdown_requested_before_serving_is_retained() {
    let tree = Tree::new("shutdown-pending");
    let daemon = Daemon::new(tree.settings(0), tree.log(), NoSessions::new());
    daemon.request_shutdown();
    tokio::time::timeout(Duration::from_secs(10), daemon.run())
        .await
        .expect("a requested shutdown must be consumed when serving begins")
        .unwrap();
    assert_eq!(daemon.lifecycle().get(), LifecycleState::Stopped);
}
