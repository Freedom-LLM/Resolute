mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use resolute::daemon::log::{DaemonLog, Level};
use resolute::daemon::state::LifecycleState;
use resolute::daemon::{Daemon, DaemonSettings, sessions::NoSessions};

fn settings(root: &Path) -> DaemonSettings {
    let layout = resolute::storage::Layout::at(root);
    DaemonSettings {
        layout: layout.clone(),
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
        stores: resolute::storage::stores::Roots::under_home(&layout),
        config: None,
    }
}

fn what_is_under(path: &Path, seen: &mut Vec<(PathBuf, Option<std::time::SystemTime>, Vec<u8>)>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        seen.push((path.to_path_buf(), None, Vec::new()));
        return;
    };
    let bytes = if meta.is_file() { common::reads::must_read_bytes(path) } else { Vec::new() };
    seen.push((path.to_path_buf(), meta.modified().ok(), bytes));
    if meta.is_dir() {
        let mut names: Vec<PathBuf> = common::reads::absent_or_list(path).into_iter().map(|entry| entry.path()).collect();
        names.sort();
        for name in names {
            what_is_under(&name, seen);
        }
    }
}

fn every_store(settings: &DaemonSettings) -> Vec<(PathBuf, Option<std::time::SystemTime>, Vec<u8>)> {
    let mut seen = Vec::new();
    for (_, dir) in settings.stores.each() {
        what_is_under(dir, &mut seen);
    }
    seen
}

#[tokio::test]
async fn a_second_daemon_start_against_a_live_one_changes_no_store() {
    let root = resolute::storage::scratch::root().join(format!("resolute-second-daemon-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let first_log = Arc::new(DaemonLog::open_at_level(&root.join("daemon.log"), false, Level::Info).unwrap());
    let first = Arc::new(Daemon::new(settings(&root), first_log, NoSessions::new()));
    let running = Arc::clone(&first);
    let handle = tokio::spawn(async move { running.run().await });
    for _ in 0..500 {
        if first.lifecycle().get() == LifecycleState::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(first.lifecycle().get(), LifecycleState::Running, "the control failed: the first daemon never ran");

    let second_settings = settings(&root);
    let moved_away = second_settings.stores.get(resolute::storage::stores::Store::Prompts).to_path_buf();
    std::fs::remove_dir_all(&moved_away).unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let before = every_store(&second_settings);

    let second_log = Arc::new(DaemonLog::open_at_level(&root.join("second.log"), false, Level::Info).unwrap());
    let second = Daemon::new(second_settings, second_log, NoSessions::new());
    let refused = tokio::time::timeout(Duration::from_secs(10), second.run()).await.expect("the second daemon did not return");
    let after = every_store(&settings(&root));
    let recreated = moved_away.exists();

    first.request_shutdown();
    let _ = tokio::time::timeout(Duration::from_secs(10), handle).await;
    let _ = std::fs::remove_dir_all(&root);

    let said = refused.err().map(|why| why.to_string()).unwrap_or_default();
    assert!(said.contains("already running"), "the second daemon was not refused by the live one's pidfile: {said:?}");
    assert!(!recreated, "a second daemon refused as already running first created the store {} the operator had taken away", moved_away.display());
    assert_eq!(before, after, "a second daemon refused as already running changed a store of the live one");
}
