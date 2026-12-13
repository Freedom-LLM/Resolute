use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::protocol::ServerMessage;
use super::registry::Registry;

const QUIET: Duration = Duration::from_secs(5);
const SHUTDOWN_MARGIN_SECS: u64 = 15;
const REPLACEMENT_WAIT_SECS: u64 = 30;
const HELPER_EXIT_MARGIN_SECS: u64 = 15;

#[derive(Default)]
struct Pending {
    due: Option<Instant>,
    notice: Option<Value>,
    launched: bool,
    launched_at: Option<Instant>,
    helper_succeeded: bool,
    helper_unconfirmed: bool,
    hold_limit: Option<Duration>,
    failures: u8,
}

#[derive(Default)]
pub struct Scheduler {
    pending: Mutex<Pending>,
    scanning: AtomicBool,
}

type Schedulers = Mutex<HashMap<PathBuf, Weak<Scheduler>>>;

pub fn for_home(home: &Path) -> Arc<Scheduler> {
    static SCHEDULERS: OnceLock<Schedulers> = OnceLock::new();
    let mut homes = SCHEDULERS
        .get_or_init(Schedulers::default)
        .lock()
        .unwrap_or_else(|why| why.into_inner());
    homes.retain(|_, scheduler| scheduler.strong_count() > 0);
    if let Some(scheduler) = homes.get(home).and_then(Weak::upgrade) {
        return scheduler;
    }
    let scheduler = Arc::new(Scheduler::default());
    homes.insert(home.to_path_buf(), Arc::downgrade(&scheduler));
    scheduler
}

pub fn after_save(registry: &Registry, answer: &mut Value) {
    if answer["daemon_restart"] != true {
        return;
    }
    let scheduler = for_home(registry.home());
    answer["restart"] = with_where_it_moves(registry, scheduler.arm(Instant::now(), epoch(), |state| push(registry, state)));
}

fn with_where_it_moves(registry: &Registry, mut state: Value) -> Value {
    if let (Some((from, to)), Some(fields)) = (super::dashboard::where_a_restart_moves_the_dashboard(registry.home()), state.as_object_mut()) {
        fields.insert("moves_to".into(), json!({"from": from, "to": to}));
    }
    state
}

fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn push(registry: &Registry, state: Value) {
    registry.pages_hear(&ServerMessage::DaemonRestart { restart: with_where_it_moves(registry, state) });
}

fn announce(pending: &mut Pending, state: Value, publish: &mut impl FnMut(Value)) {
    if pending.notice.as_ref() != Some(&state) {
        pending.notice = Some(state.clone());
        publish(state);
    }
}

fn failed(pending: &mut Pending, now: Instant, why: &str, publish: &mut impl FnMut(Value)) {
    pending.launched = false;
    pending.launched_at = None;
    pending.helper_succeeded = false;
    pending.hold_limit = None;
    pending.failures = pending.failures.saturating_add(1);
    let retrying = pending.failures < 2;
    pending.due = retrying.then_some(now + QUIET * 3);
    let next = if retrying { "One automatic retry follows after 15 seconds." } else { "Automatic retries have stopped until another restart-needing save." };
    announce(pending, json!({"state": "waiting", "waiting_for": [], "why": format!("{why} {next} The saved settings are kept. The operator must inspect restart.log, repair daemon startup and run `resolute daemon restart`.")}), publish);
}

impl Scheduler {
    fn arm(&self, now: Instant, epoch: u64, mut publish: impl FnMut(Value)) -> Value {
        let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
        if pending.launched {
            if pending.helper_unconfirmed && let Some(state) = &pending.notice {
                return state.clone();
            }
            return json!({"state": "restarting", "waiting_for": []});
        }
        pending.failures = 0;
        pending.due = Some(now + QUIET);
        if let Some(state) = pending
            .notice
            .as_ref()
            .filter(|state| state["state"] == "waiting")
        {
            return state.clone();
        }
        let state = json!({"state": "scheduled", "at": epoch + QUIET.as_secs(), "waiting_for": []});
        announce(&mut pending, state.clone(), &mut publish);
        state
    }

    fn advance(
        &self,
        now: Instant,
        mut blocked: impl FnMut() -> Blockers,
        mut launch: impl FnMut(Instant) -> Result<(), String>,
        mut publish: impl FnMut(Value),
    ) {
        let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
        if pending.launched {
            if pending.helper_unconfirmed {
                return;
            }
            if pending
                .launched_at
                .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(60))
            {
                if pending.helper_succeeded {
                    failed(&mut pending, now, "The restart helper exited successfully but this daemon is still running.", &mut publish);
                } else {
                    announce(&mut pending, json!({
                        "state": "waiting",
                        "waiting_for": [],
                        "why": "The restart helper has not reported an exit. The operator must inspect restart.log and daemon status before intervening."
                    }), &mut publish);
                }
            }
            return;
        }
        let due = pending.due;
        if due.is_none_or(|due| now < due) {
            return;
        }
        drop(pending);
        let scan_started = Instant::now();
        let blockers = blocked();
        let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
        if pending.launched || pending.due != due {
            return;
        }
        if !blockers.sessions.is_empty() || blockers.why.is_some() {
            let mut state = json!({"state": "waiting", "waiting_for": blockers.sessions});
            if let Some(why) = blockers.why {
                state["why"] = json!(why);
            }
            pending.due = Some(now + QUIET);
            announce(&mut pending, state, &mut publish);
            return;
        }
        announce(
            &mut pending,
            json!({"state": "restarting", "waiting_for": []}),
            &mut publish,
        );
        let launched_at = now + scan_started.elapsed();
        match launch(launched_at) {
            Ok(()) => {
                pending.launched = true;
                pending.launched_at = Some(launched_at);
                pending.due = None;
            }
            Err(why) => {
                failed(&mut pending, now, &why, &mut publish);
            }
        }
    }

    fn advance_admitted(
        &self,
        now: Instant,
        registry: &Registry,
        mut blocked: impl FnMut() -> Blockers,
        launch: impl FnMut(Instant) -> Result<(), String>,
        mut publish: impl FnMut(Value),
    ) {
        {
            let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
            if !pending.helper_succeeded && !pending.helper_unconfirmed
                && pending.launched_at.zip(pending.hold_limit)
                    .is_some_and(|(at, limit)| now.saturating_duration_since(at) >= limit)
            {
                release_unconfirmed(&mut pending, registry, "The restart helper exceeded its exit deadline.", &mut publish);
                return;
            }
        }
        self.advance(now,
            || registry.hold_for_restart(&mut blocked, |blocked| blocked.sessions.is_empty() && blocked.why.is_none())
                .unwrap_or_else(|why| {
                    let mut waiting = blocked();
                    if waiting.sessions.is_empty() && waiting.why.is_none() { waiting.why = Some(why); }
                    waiting
                }),
            launch, publish);
        let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
        if !pending.launched {
            registry.release_restart_hold();
        } else if pending.hold_limit.is_none() && !pending.helper_unconfirmed {
            let grace = crate::config::load_for_the_daemon(registry.home()).ok()
                .and_then(|config| config.get("daemon.shutdown_grace_secs").and_then(|entry| entry.node.as_integer()))
                .unwrap_or(30).max(0) as u64;
            pending.hold_limit = Some(Duration::from_secs(grace + SHUTDOWN_MARGIN_SECS + REPLACEMENT_WAIT_SECS + HELPER_EXIT_MARGIN_SECS));
        }
    }

    fn detached_succeeded(&self, launched_at: Instant) {
        let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
        if pending.launched_at == Some(launched_at) && !clear_unconfirmed(&mut pending) {
            pending.helper_succeeded = true;
        }
    }

    fn detached_failed(&self, registry: &Registry, launched_at: Instant, why: &str) {
        let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
        if pending.launched_at != Some(launched_at) || clear_unconfirmed(&mut pending) {
            return;
        }
        failed(&mut pending, Instant::now(), why, &mut |state| push(registry, state));
        registry.release_restart_hold();
    }

    fn observe_exit(&self, registry: &Registry, launched_at: Instant, exit: std::io::Result<ExitStatus>) {
        match exit {
            Ok(status) if status.success() => self.detached_succeeded(launched_at),
            Ok(status) => self.detached_failed(registry, launched_at, &format!("The detached restart exited with {status}.")),
            Err(why) => {
                let mut pending = self.pending.lock().unwrap_or_else(|why| why.into_inner());
                if pending.launched_at == Some(launched_at) && !pending.helper_unconfirmed {
                    release_unconfirmed(&mut pending, registry, &format!("The detached restart exit could not be confirmed ({why})."), &mut |state| push(registry, state));
                }
            }
        }
    }

    pub fn tick(self: &Arc<Self>, registry: &Registry, lifecycle: &super::state::Lifecycle) {
        if !lifecycle.accepting() {
            return;
        }
        if self
            .scanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let scheduler = self.clone();
        let registry = registry.clone();
        let lifecycle = lifecycle.clone();
        tokio::task::spawn_blocking(move || {
            struct Scanning(Arc<Scheduler>);
            impl Drop for Scanning {
                fn drop(&mut self) {
                    self.0.scanning.store(false, Ordering::SeqCst);
                }
            }
            let _scanning = Scanning(scheduler.clone());
            let layout = crate::storage::Layout::at(registry.home());
            scheduler.advance_admitted(
                Instant::now(),
                &registry,
                || blockers(&layout),
                |launched_at| {
                    if !lifecycle.accepting() {
                        return Err("The daemon is shutting down. The saved settings apply after the operator starts it again.".into());
                    }
                    launch_settings_restart(&registry, &layout, scheduler.clone(), launched_at)
                },
                |state| push(&registry, state),
            );
        });
    }
}

fn release_unconfirmed(pending: &mut Pending, registry: &Registry, why: &str, publish: &mut impl FnMut(Value)) {
    pending.helper_unconfirmed = true;
    registry.release_restart_hold();
    let why = format!("{why} Admission has reopened. Automatic restart is paused. The operator must inspect restart.log and daemon status before intervening.");
    super::log::note(&crate::storage::Layout::at(registry.home()), &why);
    announce(pending, json!({"state": "waiting", "waiting_for": [], "why": why}), publish);
}

fn clear_unconfirmed(pending: &mut Pending) -> bool {
    if !pending.helper_unconfirmed {
        return false;
    }
    pending.helper_unconfirmed = false;
    pending.launched = false;
    pending.launched_at = None;
    pending.hold_limit = None;
    true
}

#[derive(Default)]
struct Blockers {
    sessions: Vec<Value>,
    why: Option<String>,
}

pub fn turns(layout: &crate::storage::Layout) -> (Vec<String>, Vec<String>) {
    crate::cli::team_cmd::turns_still_working(layout, None)
}

fn blockers(layout: &crate::storage::Layout) -> Blockers {
    let (working, unread) = turns(layout);
    let mut sessions = Vec::new();
    let unread_ids: Vec<String> = unread
        .iter()
        .filter_map(|why| {
            why.split([':', ' '])
                .next()
                .filter(|id| !id.is_empty())
                .map(str::to_string)
        })
        .filter(|id| layout.session(id).is_dir())
        .collect();
    for id in working.iter().chain(&unread_ids) {
        let mut row = json!({"session": id});
        if let Ok(reading) = crate::session::reading::of_session(layout, id)
            && let Some(agent) = reading
                .events
                .first()
                .and_then(|event| event.payload.get("agent"))
                .and_then(Value::as_str)
        {
            row["agent"] = json!(agent);
        }
        if !sessions.contains(&row) {
            sessions.push(row);
        }
    }
    let why = if !unread.is_empty() {
        Some(format!(
            "Session logs cannot be read ({}). The saved settings are kept and apply at the next restart. The operator must inspect each named session with `resolute sessions verify <session-id>` and repair its log before retrying `resolute daemon restart`.",
            unread.join(", ")
        ))
    } else {
        backup_wait(layout).and_then(|()| sign_in_wait(layout)).err()
    };
    Blockers { sessions, why }
}

pub fn sign_in_wait(layout: &crate::storage::Layout) -> Result<(), String> {
    match super::credentials::sign_in_seconds_left(layout.root()) {
        Ok(0) => Ok(()),
        Ok(seconds) => Err(format!(
            "sign-in is held for {seconds} more seconds after repeated wrong user passwords, and a restart now would lock every open page until the hold ends. The restart is held until the hold ends; the operator can clear the hold on Linux with `{}`.",
            super::credentials::reset_command()
        )),
        Err(why) => Err(format!("the sign-in hold cannot be read ({why}), so a restart could lock every open page. The operator must repair it on Linux before the restart can run.")),
    }
}

pub fn backup_wait(layout: &crate::storage::Layout) -> Result<(), String> {
    let config = crate::config::load_for_the_daemon(layout.root()).map_err(|why| format!("the backup configuration could not be read ({why}). The operator should repair config.toml and retry."))?;
    let plan = super::backups::backup_plan_from_config(&config).map_err(|why| format!("the backup plan could not be read ({why}). The operator should repair the backup settings in config.toml and retry."))?;
    if !plan.folder.as_os_str().is_empty()
        && crate::backup::backup_in_progress(&plan.folder).is_some_and(|(_, running)| running)
    {
        return Err(format!(
            "a backup is in progress in {}. The operator should retry after that backup finishes.",
            plan.folder.display()
        ));
    }
    Ok(())
}

fn launch_settings_restart(registry: &Registry, layout: &crate::storage::Layout, scheduler: Arc<Scheduler>, launched_at: Instant) -> Result<(), String> {
    let home = registry.home();
    let exe = std::env::current_exe().map_err(|why| format!("The daemon executable cannot be found ({why}). The operator must repair the installation and retry saving."))?;
    let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)"));
    let log = crate::storage::logrotate::open_auxiliary(&home.join("restart.log"), crate::storage::logrotate::LogLifecycle::of_the_operator(home), crate::storage::perms::Policy::configured_for_operator())
        .map_err(|why| format!("The restart log cannot be opened ({why}). The operator must repair permissions in {} and retry saving.", home.display()))?;
    let err = log.try_clone().map_err(|why| format!("The restart log cannot be shared ({why}). The operator must inspect restart.log and repair permissions before retrying."))?;
    let managed = crate::setup::systemd::runs_the_daemon(layout, Some(std::process::id()));
    let mut command = crate::update::service::detached_command_for(home, &exe, "settings-restart", managed.clone());
    let handed = match managed {
        Some(_) => None,
        None => Some(super::carried::hand_to(&mut command)),
    };
    command.args(["daemon", "restart"]).stdin(std::process::Stdio::null()).stdout(log).stderr(err);
    let result = launch_detached(command, registry, scheduler, launched_at);
    drop(handed);
    result.map(|_| ())
}

fn launch_detached(mut command: Command, registry: &Registry, scheduler: Arc<Scheduler>, launched_at: Instant) -> Result<std::thread::JoinHandle<()>, String> {
    let (send_child, receive_child) = std::sync::mpsc::channel::<std::process::Child>();
    let waiter_registry = registry.clone();
    let waiter = std::thread::Builder::new().name("settings-restart-wait".into()).spawn(move || {
        let Ok(mut child) = receive_child.recv() else { return };
        scheduler.observe_exit(&waiter_registry, launched_at, child.wait());
    }).map_err(|why| format!("The restart waiter could not start ({why}). The operator must inspect daemon resources before retrying."))?;
    let child = command.spawn()
        .map_err(|why| format!("The detached restart could not start ({why}). The operator must inspect restart.log and repair daemon startup before retrying."))?;
    if send_child.send(child).is_err() {
        super::log::note(&crate::storage::Layout::at(registry.home()), "The restart waiter stopped before confirming the helper exit. The operator must inspect restart.log and daemon status before intervening.");
    }
    Ok(waiter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};


    #[test]
    fn a_late_restart_failure_cannot_release_a_new_attempt() {
        let fixture = SessionFixture::new();
        let registry = Registry::new(fixture.layout.root(), super::super::perm::Broker::new());
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let mut attempts = Vec::new();
        for seconds in [5, 82] {
            if let Some(&first) = attempts.first() {
                scheduler.detached_failed(&registry, first, "The first restart exited");
            }
            scheduler.advance_admitted(
                now + Duration::from_secs(seconds),
                &registry,
                Blockers::default,
                |started| {
                    attempts.push(started);
                    Ok(())
                },
                |_| {},
            );
        }
        assert_eq!(attempts.len(), 2, "the retry did not start");
        scheduler.detached_failed(&registry, attempts[0], "The first restart exited late");
        {
            let pending = scheduler.pending.lock().unwrap();
            assert_eq!(pending.launched_at, Some(attempts[1]), "an obsolete failure reset the current attempt");
            assert_eq!(pending.failures, 1, "an obsolete failure changed the retry budget");
        }
        let (ready, started) = std::sync::mpsc::channel();
        let (sent, received) = std::sync::mpsc::channel();
        let entering = registry.clone();
        let entrant = std::thread::spawn(move || {
            ready.send(()).unwrap();
            let _turn = entering.admit();
            sent.send(()).unwrap();
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let while_restarting = received.recv_timeout(Duration::from_millis(100));
        scheduler.detached_failed(&registry, attempts[1], "The current restart exited");
        if while_restarting.is_err() {
            received.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        entrant.join().unwrap();
        assert!(while_restarting.is_err(), "the obsolete failure reopened admission");
        let after_retry = Instant::now() + QUIET * 4;
        scheduler.advance_admitted(after_retry, &registry, Blockers::default, |started| {
            attempts.push(started);
            Ok(())
        }, |_| {});
        assert_eq!(attempts.len(), 2, "the exhausted retry budget allowed a third restart");
    }

    #[test]
    fn a_live_restart_helper_releases_admission_at_the_backstop_without_allowing_overlap() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("live restart helper and admission backstop", Some(&reason), "cargo test --lib a_live_restart_helper_releases_admission_at_the_backstop_without_allowing_overlap -- --nocapture");
            return;
        }
        for exit in ["0", "3"] {
            let fixture = SessionFixture::new();
            let registry = Registry::new(fixture.layout.root(), super::super::perm::Broker::new());
            std::fs::write(fixture.layout.config(), "[daemon]\nshutdown_grace_secs = 73\n").unwrap();
            let scheduler = Arc::new(Scheduler::default());
            let now = Instant::now();
            scheduler.arm(now, 100, |_| {});
            let mut launched = None;
            let (reader, writer) = std::os::unix::net::UnixStream::pair().unwrap();
            let mut command = Some(Command::new("sh"));
            command.as_mut().unwrap().args(["-c", r#"cat >/dev/null; exit "$1""#, "restart-helper", exit])
                .stdin(std::process::Stdio::from(std::os::fd::OwnedFd::from(reader)));
            scheduler.advance_admitted(now + QUIET, &registry, Blockers::default, |at| {
                launched = Some((at, launch_detached(command.take().unwrap(), &registry, scheduler.clone(), at)?));
                Ok(())
            }, |_| {});
            let (at, waiter) = launched.expect("the real detached launch must start its waiter");
            assert_eq!(scheduler.pending.lock().unwrap().hold_limit, Some(Duration::from_secs(133)));

            let (ready, started) = std::sync::mpsc::channel();
            let (sent, received) = std::sync::mpsc::channel();
            let entering = registry.clone();
            let entrant = std::thread::spawn(move || {
                ready.send(()).unwrap();
                let _turn = entering.admit();
                sent.send(()).unwrap();
            });
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut unexpected = 0;
            let mut launch_again = |_| { unexpected += 1; Err("Unexpected second helper".into()) };
            scheduler.advance_admitted(at + Duration::from_secs(132), &registry, Blockers::default, &mut launch_again, |_| {});
            let admitted_early = received.recv_timeout(Duration::from_millis(100)).is_ok();

            if exit == "0" {
                drop(writer);
                waiter.join().unwrap();
                let pending = scheduler.pending.lock().unwrap();
                assert!(pending.helper_succeeded, "the real waiter's successful exit did not reach the scheduler");
                assert_eq!(pending.failures, 0, "the waiter charged a successful exit as a failure");
                drop(pending);
                scheduler.advance_admitted(at + Duration::from_secs(133), &registry, Blockers::default, &mut launch_again, |_| {});
                assert_eq!(scheduler.pending.lock().unwrap().failures, 1, "the confirmed exit should use the ordinary recovery budget");
            } else {
                let mut notice = None;
                scheduler.advance_admitted(at + Duration::from_secs(133), &registry, Blockers::default, &mut launch_again, |state| notice = Some(state));
                assert!(!waiter.is_finished(), "the observed child must still be waiting on the controlled pipe");
                let reopened = !admitted_early && received.recv_timeout(Duration::from_secs(2)).is_ok();
                scheduler.arm(at + Duration::from_secs(134), 191, |_| {});
                scheduler.advance_admitted(at + Duration::from_secs(180), &registry, Blockers::default, &mut launch_again, |_| {});
                assert_eq!(scheduler.pending.lock().unwrap().failures, 0, "the backstop charged a failure without an exit");
                drop(writer);
                waiter.join().unwrap();
                assert!(!scheduler.pending.lock().unwrap().launched, "the real waiter's nonzero exit did not clear the uncertainty");
                assert_eq!(scheduler.pending.lock().unwrap().failures, 0, "the late exit charged a retry after the backstop");
                assert!(reopened, "admission stayed held past the helper deadline");
                assert!(notice.unwrap()["why"].as_str().unwrap().contains("exceeded its exit deadline"));
                assert!(std::fs::read_to_string(fixture.layout.daemon_log()).unwrap().contains("Admission has reopened"));
            }
            registry.release_restart_hold();
            entrant.join().unwrap();
            assert!(!admitted_early, "admission opened before the backstop");
            assert_eq!(unexpected, 0, "overlapping automatic restart helpers were launched");
        }
    }

    #[test]
    fn an_unconfirmed_wait_error_releases_admission_without_a_retry() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("unconfirmed restart helper wait", Some(&reason), "cargo test --lib an_unconfirmed_wait_error_releases_admission_without_a_retry -- --nocapture");
            return;
        }
        let fixture = SessionFixture::new();
        let registry = Registry::new(fixture.layout.root(), super::super::perm::Broker::new());
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let mut launch = None;
        scheduler.advance_admitted(now + QUIET, &registry, Blockers::default, |at| { launch = Some(at); Ok(()) }, |_| {});
        let at = launch.unwrap();
        scheduler.observe_exit(&registry, at, Err(std::io::Error::other("wait status unavailable")));
        let (sent, received) = std::sync::mpsc::channel();
        let entering = registry.clone();
        let entrant = std::thread::spawn(move || {
            let _turn = entering.admit();
            sent.send(()).unwrap();
        });
        let reopened = received.recv_timeout(Duration::from_secs(2)).is_ok();
        registry.release_restart_hold();
        entrant.join().unwrap();
        assert!(reopened, "wait error left admission held");
        scheduler.arm(at + Duration::from_secs(200), 300, |_| {});
        scheduler.advance_admitted(at + Duration::from_secs(210), &registry, Blockers::default, |_| panic!("wait error allowed a second helper"), |_| {});
        assert_eq!(scheduler.pending.lock().unwrap().failures, 0);
        assert!(std::fs::read_to_string(fixture.layout.daemon_log()).unwrap().contains("exit could not be confirmed"));
    }

    #[test]
    fn a_failed_restart_stops_retrying_until_another_save() {
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let mut launches = 0;
        let mut launch_times = Vec::new();
        let mut states = Vec::new();
        for second in 0..=600 {
            scheduler.advance(now + Duration::from_secs(second), Blockers::default, |_| { launches += 1; launch_times.push(second); Err("The unit is masked".into()) }, |state| states.push(state));
        }
        assert_eq!(launch_times, vec![5, 20], "the single automatic retry must back off for fifteen seconds");
        assert!(launches <= 2, "a broken restart was launched {launches} times in ten minutes");
        assert_eq!(launches, 2, "the one delayed retry was lost");
        assert_eq!(states.last().unwrap()["state"], "waiting");
        assert!(states.last().unwrap()["why"].as_str().unwrap().contains("resolute daemon restart"));
        let before = launches;
        scheduler.arm(now + Duration::from_secs(601), 701, |_| {});
        scheduler.advance(now + Duration::from_secs(606), Blockers::default, |_| { launches += 1; Err("The unit is still masked".into()) }, |_| {});
        assert_eq!(launches, before + 1, "a new save did not arm a fresh attempt");
    }

    #[test]
    fn an_exited_restart_stops_retrying_and_releases_admission_until_another_save() {
        let home = crate::storage::scratch::root().join(format!("restart-deadline-stop-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let registry = Registry::new(&home, super::super::perm::Broker::new());
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let mut launches = 0;
        for second in 5..=600 {
            let mut completed = None;
            scheduler.advance_admitted(now + Duration::from_secs(second), &registry, Blockers::default, |started| {
                launches += 1;
                completed = Some(started);
                Ok(())
            }, |_| {});
            if let Some(started) = completed {
                scheduler.detached_succeeded(started);
            }
        }
        assert_eq!(launches, 2, "a helper that exited without replacing the daemon did not use exactly one retry");
        let (sent, received) = std::sync::mpsc::channel();
        let admitted = registry.clone();
        let entrant = std::thread::spawn(move || { let _entry = admitted.admit(); sent.send(()).unwrap(); });
        received.recv_timeout(Duration::from_secs(5)).unwrap();
        entrant.join().unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn restart_failure_releases_a_turn_held_after_the_final_scan() {
        use std::sync::mpsc;
        let home = crate::storage::scratch::root().join(format!("restart-release-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let registry = Registry::new(&home, super::super::perm::Broker::new());
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let (arriving, arrived) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        let mut entrant = None;
        scheduler.advance_admitted(now + QUIET, &registry, Blockers::default, |_| {
            let registry = registry.clone();
            let arriving = arriving.clone();
            let answer = answer.clone();
            entrant = Some(std::thread::spawn(move || {
                arriving.send(()).unwrap();
                let _turn = registry.admit();
                answer.send(()).unwrap();
            }));
            arrived.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(answered.recv_timeout(Duration::from_millis(100)).is_err(), "the final check did not install the hold before launch");
            Err("the restart launch failed".into())
        }, |_| {});
        answered.recv_timeout(Duration::from_secs(5)).unwrap();
        entrant.unwrap().join().unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_save_during_the_final_scan_cancels_the_hold_and_readmits_turns() {
        let home = crate::storage::scratch::root().join(format!("restart-cancel-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let registry = Registry::new(&home, super::super::perm::Broker::new());
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        scheduler.advance_admitted(now + QUIET, &registry, || {
            scheduler.arm(now + QUIET, 105, |_| {});
            Blockers::default()
        }, |_| panic!("a superseded scan must not launch"), |_| {});
        let registry = registry.clone();
        let (answer, answered) = std::sync::mpsc::channel();
        let entrant = std::thread::spawn(move || { let _turn = registry.admit(); answer.send(()).unwrap(); });
        answered.recv_timeout(Duration::from_secs(5)).unwrap();
        entrant.join().unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_live_restart_announces_its_deadline_once_without_spending_a_retry() {
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        scheduler.advance(now + QUIET, Blockers::default, |_| Ok(()), |_| {});
        assert_eq!(
            scheduler.arm(now + QUIET, 105, |_| {})["state"],
            "restarting"
        );
        let mut states = Vec::new();
        scheduler.advance(
            now + Duration::from_secs(66),
            Blockers::default,
            |_| panic!("a lost restart must announce recovery before retrying"),
            |state| states.push(state),
        );
        assert_eq!(states.last().unwrap()["state"], "waiting");
        assert!(states.last().unwrap()["why"].as_str().unwrap().contains("inspect restart.log"));
        scheduler.advance(
            now + Duration::from_secs(300),
            Blockers::default,
            |_| panic!("a live helper must keep its attempt"),
            |state| states.push(state),
        );
        assert_eq!(states.len(), 1, "the same warning was published again");
        assert_eq!(scheduler.pending.lock().unwrap().failures, 0);
    }

    #[test]
    fn a_waiting_save_keeps_the_named_blocker_notice() {
        let scheduler = Scheduler::default();
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        scheduler.advance(
            now + QUIET,
            || Blockers {
                sessions: vec![json!({"session": "busy", "agent": "helper"})],
                why: None,
            },
            |_| panic!("a busy turn must wait"),
            |_| {},
        );
        let answer = scheduler.arm(now + QUIET, 105, |_| {});
        assert_eq!(answer["state"], "waiting");
        assert_eq!(answer["waiting_for"][0]["session"], "busy");
    }

    #[test]
    fn a_session_scan_does_not_hold_the_save_lock_or_override_a_new_save() {
        let scheduler = Arc::new(Scheduler::default());
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let (entered, receive_entered) = std::sync::mpsc::channel();
        let (release, receive_release) = std::sync::mpsc::channel();
        let scanning = scheduler.clone();
        let worker = std::thread::spawn(move || {
            scanning.advance(
                now + QUIET,
                || {
                    entered.send(()).unwrap();
                    receive_release.recv().unwrap();
                    Blockers::default()
                },
                |_| panic!("a save during the scan rearmed the quiet period"),
                |_| {},
            );
        });
        receive_entered.recv().unwrap();
        let (saved, receive_saved) = std::sync::mpsc::channel();
        let writing = scheduler.clone();
        let writer = std::thread::spawn(move || {
            writing.arm(now + QUIET, 105, |_| {});
            saved.send(()).unwrap();
        });
        let responsive = receive_saved
            .recv_timeout(Duration::from_millis(500))
            .is_ok();
        release.send(()).unwrap();
        let scan_result = worker.join();
        writer.join().unwrap();
        assert!(responsive, "a save waited for the full session scan");
        scan_result.unwrap();
    }

    #[test]
    fn a_burst_of_saves_restarts_once_after_five_quiet_seconds() {
        let scheduler = Scheduler::default();
        let starts = AtomicUsize::new(0);
        let mut states = Vec::new();
        let now = Instant::now();
        for offset in [0, 2, 4] {
            scheduler.arm(now + Duration::from_secs(offset), 100 + offset, |state| {
                states.push(state)
            });
        }
        let launch = |_| {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        scheduler.advance(
            now + Duration::from_secs(5),
            Blockers::default,
            launch,
            |state| states.push(state),
        );
        assert_eq!(
            starts.load(Ordering::SeqCst),
            0,
            "a later save did not rearm the quiet period"
        );
        scheduler.advance(
            now + Duration::from_secs(8),
            Blockers::default,
            launch,
            |state| states.push(state),
        );
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        scheduler.advance(
            now + Duration::from_secs(9),
            Blockers::default,
            launch,
            |state| states.push(state),
        );
        scheduler.advance(
            now + Duration::from_secs(20),
            Blockers::default,
            launch,
            |state| states.push(state),
        );
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(states.last().unwrap()["state"], "restarting");
        assert_eq!(states[2]["at"], 109);
    }

    #[test]
    fn save_replies_and_every_page_share_the_restart_states() {
        let fixture = SessionFixture::new();
        let registry = Registry::new(fixture.layout.root(), super::super::perm::Broker::new());
        let scheduler = for_home(registry.home());
        let pages: Vec<_> = (0..2)
            .map(|_| {
                let page = Arc::new(super::super::browser::Outbox::default());
                registry.watch_page_list(&page);
                page
            })
            .collect();
        for _ in 0..3 {
            let mut answer = json!({"daemon_restart": true});
            after_save(&registry, &mut answer);
            assert_eq!(answer["restart"]["state"], "scheduled");
        }
        let starts = AtomicUsize::new(0);
        scheduler.advance(
            Instant::now() + QUIET,
            Blockers::default,
            |_| {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |state| push(&registry, state),
        );
        scheduler.advance(
            Instant::now() + QUIET * 2,
            Blockers::default,
            |_| {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |state| push(&registry, state),
        );
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        for page in pages {
            let mut states = Vec::new();
            while let Some(line) = page.take_line(Duration::from_millis(1)) {
                if line.is_empty() {
                    break;
                }
                let message = ServerMessage::parse(&line).unwrap();
                let wire = message.to_json();
                assert_eq!(wire["type"], "daemon.restart");
                states.push(wire["state"].as_str().unwrap().to_string());
            }
            assert_eq!(states.first().unwrap(), "scheduled");
            assert_eq!(states.last().unwrap(), "restarting");
        }
    }

    #[test]
    fn the_quiet_period_is_measured_on_the_monotonic_clock() {
        let scheduler = Scheduler::default();
        let starts = AtomicUsize::new(0);
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        loop {
            let at = Instant::now();
            if at.duration_since(now) >= QUIET {
                break;
            }
            scheduler.advance(
                at,
                Blockers::default,
                |_| {
                    starts.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
                |_| {},
            );
            assert_eq!(starts.load(Ordering::SeqCst), 0);
            std::thread::sleep(Duration::from_millis(20));
        }
        scheduler.advance(
            Instant::now(),
            Blockers::default,
            |_| {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |_| {},
        );
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    struct SessionFixture {
        root: PathBuf,
        layout: crate::storage::Layout,
        live: Option<crate::session::live::LiveSession>,
    }

    impl SessionFixture {
        fn new() -> Self {
            let root = crate::storage::scratch::root().join(format!(
                "restart-turn-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("project")).unwrap();
            let layout = crate::storage::Layout::at(root.join("home"));
            let mut live = crate::session::live::LiveSession::start(
                &layout,
                crate::storage::perms::Policy::default(),
                4096,
                &root.join("project").display().to_string(),
                "test/model",
                serde_json::Map::new(),
                Some("helper"),
                None,
                None,
                None,
            )
            .unwrap();
            live.transition(
                crate::session::state::State::Running,
                crate::session::state::Reason::OperatorInitiated,
            )
            .unwrap();
            Self {
                root,
                layout,
                live: Some(live),
            }
        }
    }

    impl Drop for SessionFixture {
        fn drop(&mut self) {
            self.live.take();
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_turn_holds_the_restart_names_its_agent_and_releases_when_finished() {
        let mut fixture = SessionFixture::new();
        let scheduler = Scheduler::default();
        let now = Instant::now();
        let starts = AtomicUsize::new(0);
        let mut states = Vec::new();
        scheduler.arm(now, 100, |state| states.push(state));
        let launch = |_| {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        scheduler.advance(
            now + QUIET,
            || blockers(&fixture.layout),
            launch,
            |state| states.push(state),
        );
        assert_eq!(
            starts.load(Ordering::SeqCst),
            0,
            "an active turn was cut off"
        );
        let waiting = states.last().unwrap();
        assert_eq!(waiting["state"], "waiting");
        assert_eq!(
            waiting["waiting_for"][0]["session"],
            fixture.live.as_ref().unwrap().id()
        );
        assert_eq!(waiting["waiting_for"][0]["agent"], "helper");
        fixture
            .live
            .as_mut()
            .unwrap()
            .end(
                crate::session::state::State::Completed,
                crate::session::state::Reason::TaskComplete,
            )
            .unwrap();
        scheduler.advance(
            now + QUIET * 2,
            || blockers(&fixture.layout),
            launch,
            |state| states.push(state),
        );
        assert_eq!(
            starts.load(Ordering::SeqCst),
            1,
            "a finished turn kept the restart pending"
        );
        assert_eq!(states.last().unwrap()["state"], "restarting");
    }

    #[test]
    fn unread_logs_and_backup_waits_hold_a_restart_and_unchanged_waits_are_not_repeated() {
        let scheduler = Scheduler::default();
        let now = Instant::now();
        let starts = AtomicUsize::new(0);
        let mut states = Vec::new();
        scheduler.arm(now, 100, |state| states.push(state));
        let blocked = || Blockers {
            sessions: vec![json!({"session": "unread"})],
            why: Some("Session log cannot be read".into()),
        };
        let launch = |_| {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        for offset in [5, 10] {
            scheduler.advance(
                now + Duration::from_secs(offset),
                blocked,
                launch,
                |state| states.push(state),
            );
        }
        assert_eq!(states.len(), 2);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        scheduler.advance(
            now + QUIET * 3,
            || Blockers {
                sessions: vec![],
                why: Some("a backup is in progress".into()),
            },
            launch,
            |state| states.push(state),
        );
        assert_eq!(states.last().unwrap()["why"], "a backup is in progress");
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        scheduler.advance(now + QUIET * 4, Blockers::default, launch, |state| {
            states.push(state)
        });
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_unread_session_is_named_and_blocks_even_when_not_running() {
        use std::io::Write;
        let mut fixture = SessionFixture::new();
        fixture
            .live
            .as_mut()
            .unwrap()
            .transition(
                crate::session::state::State::WaitingUserInput,
                crate::session::state::Reason::OperatorInitiated,
            )
            .unwrap();
        let id = fixture.live.as_ref().unwrap().id().to_string();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(fixture.layout.session_events(&id))
            .unwrap();
        writeln!(file, "broken event").unwrap();
        let held = blockers(&fixture.layout);
        assert!(held.why.unwrap().contains("cannot be read"));
        assert_eq!(held.sessions[0]["session"], id);
        assert_eq!(held.sessions[0]["agent"], "helper");
    }

    #[test]
    fn unread_metadata_still_names_the_session_and_agent() {
        let fixture = SessionFixture::new();
        let id = fixture.live.as_ref().unwrap().id().to_string();
        std::fs::write(fixture.layout.session_meta(&id), "{}").unwrap();
        let held = blockers(&fixture.layout);
        let why = held.why.unwrap();
        assert!(why.contains("cannot be read"));
        assert!(why.contains("resolute sessions verify <session-id>"));
        assert!(why.contains("saved settings are kept"));
        assert_eq!(
            held.sessions.first().map(|row| &row["session"]),
            Some(&json!(id))
        );
        assert_eq!(held.sessions[0]["agent"], "helper");
    }

    #[test]
    fn a_held_backup_file_blocks_until_its_lock_is_released() {
        let mut fixture = SessionFixture::new();
        fixture
            .live
            .as_mut()
            .unwrap()
            .end(
                crate::session::state::State::Completed,
                crate::session::state::Reason::TaskComplete,
            )
            .unwrap();
        let folder = fixture.root.join("backups");
        std::fs::create_dir_all(&folder).unwrap();
        crate::config::edit::set(
            &fixture.layout.config(),
            "backup.folder",
            crate::config::edit::Setting::Str(folder.display().to_string()),
        )
        .unwrap();
        std::fs::write(folder.join(crate::storage::lock::lock_name_of("")), "100").unwrap();
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(folder.join(crate::storage::lock::lock_name_of("")))
            .unwrap();
        file.lock().unwrap();
        assert!(
            blockers(&fixture.layout)
                .why
                .unwrap()
                .contains("a backup is in progress")
        );
        file.unlock().unwrap();
        assert!(blockers(&fixture.layout).why.is_none());
    }

    #[test]
    fn a_non_restart_save_does_not_arm_and_a_failed_launch_retries() {
        let fixture = SessionFixture::new();
        let registry = Registry::new(fixture.layout.root(), super::super::perm::Broker::new());
        let scheduler = for_home(registry.home());
        let mut reply = json!({"daemon_restart": false});
        after_save(&registry, &mut reply);
        assert!(reply.get("restart").is_none());
        assert!(scheduler.pending.lock().unwrap().due.is_none());
        let now = Instant::now();
        scheduler.arm(now, 100, |_| {});
        let mut states = Vec::new();
        scheduler.advance(
            now + QUIET,
            Blockers::default,
            |_| Err("The operator must repair startup".into()),
            |state| states.push(state),
        );
        assert_eq!(states.last().unwrap()["state"], "waiting");
        let starts = AtomicUsize::new(0);
        scheduler.advance(
            now + QUIET * 2,
            Blockers::default,
            |_| {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |_| {},
        );
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        scheduler.advance(
            now + QUIET * 4,
            Blockers::default,
            |_| {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |_| {},
        );
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_sign_in_hold_keeps_the_restart_waiting_and_says_why_until_it_is_cleared() {
        let root = crate::storage::scratch::root().join(format!("restart-sign-in-hold-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        crate::daemon::credentials::set_the_password(&root, "correct horse battery staple").unwrap();
        assert!(blockers(&layout).why.is_none(), "the control failed: a home with no hold was blocked: {:?}", blockers(&layout).why);
        for device in ["one", "two", "three", "four"] {
            for _ in 0..crate::daemon::credentials::SIGN_IN_TRIES_PER_SOURCE {
                assert!(crate::daemon::credentials::check_sign_in_password(&root, "wrong horse battery staple", &format!("the paired device {device}")).is_err());
            }
        }
        assert!(crate::daemon::credentials::sign_in_seconds_left(&root).unwrap() > 0, "the control failed: wrong entries from every device set no hold on every page");
        let held = blockers(&layout).why.unwrap_or_default();
        assert!(held.contains("sign-in is held") && held.contains("lock every open page"), "a restart during a sign-in hold was not held with its reason: {held:?}");
        assert!(sign_in_wait(&layout).is_err(), "the update restart's wait did not see the hold");
        crate::daemon::credentials::reset_sign_in_hold(&root).unwrap();
        assert!(blockers(&layout).why.is_none(), "a cleared hold still blocked the restart: {:?}", blockers(&layout).why);
        let _ = std::fs::remove_dir_all(&root);
    }
}
