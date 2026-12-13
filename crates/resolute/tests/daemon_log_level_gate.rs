#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use resolute::daemon::log::{DaemonLog, Level};
use resolute::daemon::state::LifecycleState;
use resolute::daemon::{Daemon, DaemonSettings, sessions::NoSessions};

struct Tree {
    root: PathBuf,
}

impl Tree {
    fn new(name: &str) -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-loglevel-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id(),
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Tree { root }
    }

    fn settings(&self) -> DaemonSettings {
        DaemonSettings {
            layout: resolute::storage::Layout::at(&self.root),
            shutdown_grace_secs: 0,
            max_concurrent_sessions: 10,
            max_concurrent_tool_executions: 20,
            session_memory_budget_mb: 512,
            total_memory_budget_mb: 4096,
            foreground: false,
            log_level: Level::Info,
            log_lifecycle: resolute::storage::logrotate::LogLifecycle::default(),
            perms: resolute::storage::perms::Policy::default(),
            mcp: resolute::mcp::provider::Settings::default(),
            stores: resolute::storage::stores::Roots::under_home(&resolute::storage::Layout::at(
                &self.root,
            )),
            config: None,
        }
    }

    fn body(&self) -> String {
        reads::absent_or_read(&self.root.join("daemon.log"))
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn daemon_log_at(level: Level, tag: &str) -> String {
    let tree = Tree::new(tag);
    let log =
        Arc::new(DaemonLog::open_at_level(&tree.root.join("daemon.log"), false, level).unwrap());
    let daemon = Arc::new(Daemon::new(tree.settings(), log, NoSessions::new()));

    let running = Arc::clone(&daemon);
    let handle = tokio::spawn(async move { running.run().await });

    for _ in 0..300 {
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
    tokio::time::sleep(Duration::from_millis(250)).await;

    daemon.request_shutdown();
    tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("daemon did not exit in time")
        .unwrap()
        .unwrap();

    tree.body()
}

const INFO_LINES: [&str; 3] = [
    "starting",
    "canary sampler started",
    "agent cron scheduler started",
];

#[tokio::test]
async fn control_error_drops_the_lines_info_writes() {
    let body = daemon_log_at(Level::Error, "err").await;
    for line in INFO_LINES {
        assert!(
            !body.contains(line),
            "`log_level = \"error\"` still wrote the info line {line:?}:\n{body}"
        );
    }
    assert!(
        !body.contains("[info]"),
        "`log_level = \"error\"` wrote an [info] line:\n{body}"
    );
}

#[tokio::test]
async fn control_info_writes_the_lines_error_drops() {
    let body = daemon_log_at(Level::Info, "info").await;
    for line in INFO_LINES {
        assert!(
            body.contains(line),
            "the default level did not write {line:?}, so the controls prove nothing:\n{body}"
        );
    }
}

#[tokio::test]
async fn debug_writes_lines_the_default_level_does_not() {
    let debug = daemon_log_at(Level::Debug, "dbg").await;
    let info = daemon_log_at(Level::Info, "cmp").await;

    assert!(
        debug.contains("[debug]"),
        "`log_level = \"debug\"` produced no [debug] line at all, so the key is inert:\n{debug}"
    );
    assert!(
        !info.contains("[debug]"),
        "the default level leaked a [debug] line, so the filter is not doing the work:\n{info}"
    );

    let extra: Vec<&str> = debug
        .lines()
        .filter(|l| l.contains("[debug]"))
        .map(|l| l.trim())
        .collect();
    assert!(
        !extra.is_empty(),
        "nothing separates debug from info:\n{debug}"
    );
}

#[tokio::test]
async fn debug_still_writes_everything_the_default_level_writes() {
    let debug = daemon_log_at(Level::Debug, "sup").await;
    for line in INFO_LINES {
        assert!(
            debug.contains(line),
            "`log_level = \"debug\"` dropped the info line {line:?}:\n{debug}"
        );
    }
}

#[tokio::test]
async fn a_sweeper_that_fires_nothing_is_still_visible_at_debug() {
    let body = daemon_log_at(Level::Debug, "sweep").await;
    assert!(
        body.contains("agent cron: swept"),
        "the cron sweeper fired nothing and said nothing. A sweep that reports only \
         when it acts is indistinguishable from one that never ran:\n{body}"
    );
    assert!(
        body.contains("canary sampler: swept"),
        "the canary sampler checked nothing and said nothing:\n{body}"
    );
    assert!(
        !body.contains("agent cron: dispatched"),
        "the fixture has scheduled agents in it:\n{body}"
    );
    assert!(
        !body.contains("canary sampler: checked"),
        "the fixture has canaries in it:\n{body}"
    );
}
