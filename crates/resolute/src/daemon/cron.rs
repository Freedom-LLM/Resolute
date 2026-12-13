use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::storage::Layout;
use crate::storage::perms::Policy;

use super::log::DaemonLog;

const TICK: std::time::Duration = std::time::Duration::from_secs(10);

pub struct Cron {
    stop: Arc<AtomicBool>,
    work: ScheduledWork,
}

impl Cron {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn scheduled_work(&self) -> ScheduledWork {
        self.work.clone()
    }
}

#[derive(Clone, Default)]
pub struct ScheduledWork {
    clock: Arc<AtomicBool>,
    reminders: Arc<AtomicBool>,
    deliveries: Arc<AtomicBool>,
    backup: Arc<AtomicBool>,
}

impl ScheduledWork {
    pub fn under_way(&self) -> Vec<&'static str> {
        let mut held = Vec::new();
        if self.backup.load(Ordering::SeqCst) {
            held.push("a scheduled backup, which the next start shows as stopped");
        }
        if self.clock.load(Ordering::SeqCst) {
            held.push("the scheduled update check, which runs again at the next start");
        }
        if self.reminders.load(Ordering::SeqCst) || super::reminders::sends_under_way() > 0 {
            held.push("a reminder send, recorded as sent before it went, so it is not sent again");
        }
        if self.deliveries.load(Ordering::SeqCst) {
            held.push("an automation result delivery, recorded as under way, so the next start says it may not have arrived and does not send it again");
        }
        held
    }
}

impl Drop for Cron {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start(
    layout: Layout,
    policy: Policy,
    log: Arc<DaemonLog>,
    operator: Option<(crate::storage::stores::Roots, super::registry::Registry)>,
    pages: Option<Arc<super::browser::Access>>,
) -> std::io::Result<Cron> {
    let stop = Arc::new(AtomicBool::new(false));
    let work = ScheduledWork::default();
    let flag = stop.clone();
    let cwd = std::env::current_dir().unwrap_or_default();

    let operator_layout = layout.clone();
    let agents_flag = stop.clone();
    let agents_log = log.clone();
    let agents_cwd = cwd.clone();
    std::thread::Builder::new()
        .name("agent-cron".to_string())
        .spawn(move || {
            agents_log.write("agent cron scheduler started");
            while !agents_flag.load(Ordering::SeqCst) {
                let fired = sweep(&layout, policy, &agents_cwd, Some(&agents_log));
                if fired > 0 {
                    agents_log.write(&format!("agent cron: dispatched {fired}"));
                }
                std::thread::sleep(TICK);
            }
            agents_log.write("agent cron scheduler stopped");
        })?;

    let Some((mut roots, registry)) = operator else {
        return Ok(Cron { stop, work });
    };
    let workers = work.clone();
    std::thread::Builder::new()
        .name("operator-schedule".to_string())
        .spawn(move || {
            let mut automation_store: Option<crate::storage::automations::Automations> = None;
            let mut opened_as = None;
            let mut left_runs_closed_for = None;
            let mut unreadable: Option<String> = None;
            let checking = Arc::new(AtomicBool::new(false));
            let mut still_running_said = [false; 3];
            let maintenance_cache = Arc::new(std::sync::Mutex::new(None::<ClockMaintenanceStore>));
            while !flag.load(Ordering::SeqCst) {
                match super::device_door::expire_queued(operator_layout.root()) {
                    Ok(_) => super::log::once_a_change().comes_right(&log, &format!("held device wakes {}", operator_layout.root().display()), "Held device wakes can be expired again."),
                    Err(why) => super::log::once_a_change().goes_wrong(&log, &format!("held device wakes {}", operator_layout.root().display()), format!("Held device wakes could not be expired: {why}")),
                }
                let cfg = configuration(&cwd, &log, &mut unreadable, pages.as_deref());
                if let Some(crossing) = registry.look_at_the_disk(crate::context::cabinet::free_space(registry.home()), super::space::floor_mb(cfg.as_ref())) {
                    super::space::tell(&crossing, &log, &|said: &str| registry.tell_every_attached_client(said), &|message: String| {
                        if let Some(pages) = pages.as_deref() {
                            pages.tell_every_page(&super::protocol::ServerMessage::Notice { message });
                        }
                    });
                }
                if let Some(read) = cfg.as_ref() {
                    let kept_now = crate::storage::stores::Roots::resolve(&operator_layout, read);
                    if kept_now != roots {
                        if let Err(err) = kept_now.ensure() {
                            log.error(&format!("the stores moved in the configuration and could not be made ready: {err}"));
                        }
                        log.write(&format!(
                            "the stores moved in the configuration, so automations are now read from {} and events from {}",
                            kept_now.get(crate::storage::stores::Store::Automations).display(),
                            kept_now.get(crate::storage::stores::Store::Schedule).display(),
                        ));
                        roots = kept_now;
                        automation_store = None;
                    }
                }
                {
                    let (roots, registry) = (&roots, &registry);
                    hold_the_automation_store(&mut automation_store, &mut opened_as, &mut left_runs_closed_for, roots, policy, &log);
                    if let Some(store) = automation_store.as_ref()
                        && let Ok(mut held) = maintenance_cache.try_lock()
                        && !maintenance_connection_matches(&held, roots)
                    {
                        match store.delivery_connection() {
                            Ok(store) => {
                                delivery_connection_ready(&log, roots);
                                *held = Some((roots.clone(), automations_file_identity(roots), store));
                            }
                            Err(why) => delivery_connection_failed(&log, roots, &why.to_string()),
                        }
                    }
                    let now = crate::events::clock::now_iso8601();
                    if let Some(epoch) = crate::events::clock::epoch_from_iso8601(&now) {
                        if let Some(store) = automation_store.as_ref() {
                            super::automate::sweep_held_automations(
                                store,
                                registry,
                                &cwd.display().to_string(),
                                epoch,
                                Some(&log),
                            );
                        }
                        let work_registry = registry.clone();
                        let work_layout = operator_layout.clone();
                        let work_cfg = cfg.clone();
                        let work_pages = pages.clone();
                        let work_log = log.clone();
                        let work_checking = checking.clone();
                        let work_backup = workers.backup.clone();
                        let clock = dispatch_clock_maintenance(workers.clock.clone(), move || {
                            let epoch = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or(epoch);
                            let tell = |message: &super::protocol::ServerMessage| {
                                if let Some(pages) = work_pages.as_ref() { pages.tell_every_page(message); }
                            };
                            match super::backups::begin_operator_backup_tick(work_registry.home(), work_cfg.as_ref(), epoch, &work_backup, work_pages.clone(), work_log.clone()) {
                                Ok(()) => super::log::once_a_change().comes_right(&work_log, &format!("backup plan {}", work_registry.home().display()), "backup: the backup plan reads again."),
                                Err(why) => super::log::once_a_change().goes_wrong(&work_log, &format!("backup plan {}", work_registry.home().display()), format!("backup: {why}")),
                            }
                            super::updates::check_and_act(work_registry.home(), &work_layout, work_cfg.as_ref(), epoch, &work_checking, &super::updates::Asking::this_build(), &tell, &work_log);
                        });
                        said_whether_it_ran(&log, &now, "The scheduled backup and update check", &mut still_running_said[0], clock);
                        if cfg.is_some() {
                            let work_roots = roots.clone();
                            let work_cfg = cfg.clone();
                            let work_pages = pages.clone();
                            let work_log = log.clone();
                            let work_layout_for_reminders = operator_layout.clone();
                            let reminders = dispatch_clock_maintenance(workers.reminders.clone(), move || {
                                let epoch = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or(epoch);
                                super::reminders::wake_the_agents(&work_layout_for_reminders, &work_roots, policy, epoch, Some(&work_log));
                                super::reminders::sweep(&work_roots, policy, work_pages.as_ref(), work_cfg.as_ref(), epoch, Some(&work_log));
                            });
                            said_whether_it_ran(&log, &now, "Reminders", &mut still_running_said[1], reminders);
                            let work_cache = maintenance_cache.clone();
                            let work_roots = roots.clone();
                            let work_registry = registry.clone();
                            let work_layout = operator_layout.clone();
                            let work_cfg = cfg.clone();
                            let work_log = log.clone();
                            let deliveries = dispatch_clock_maintenance(workers.deliveries.clone(), move || {
                                let held = work_cache.lock().unwrap_or_else(|why| why.into_inner());
                                match maintenance_automations(&held, &work_roots) {
                                    Ok(store) => {
                                        finished_runs_deliverable(&work_log, &work_roots);
                                        super::automate::deliver_held_automations(store, &work_registry, &work_layout, work_cfg.as_ref(), Some(&work_log));
                                    }
                                    Err(why) => finished_runs_undeliverable(&work_log, &work_roots, &why.to_string()),
                                }
                            });
                            said_whether_it_ran(&log, &now, "Automation result deliveries", &mut still_running_said[2], deliveries);
                        }
                    }
                }
                std::thread::sleep(TICK);
            }
        })?;

    Ok(Cron { stop, work })
}

fn said_whether_it_ran(log: &DaemonLog, now: &str, what: &str, said: &mut bool, dispatched: std::io::Result<bool>) {
    match dispatched {
        Ok(true) => *said = false,
        Ok(false) => {
            if !*said {
                log.write(&format!("{what} due at {now} were skipped: the previous run is still going on its own worker; they are tried again when it finishes, and nothing else waits for it."));
                *said = true;
            }
        }
        Err(why) => log.error(&format!("{what} could not start on their worker and will be tried on the next tick: {why}")),
    }
}

pub(crate) fn hold_the_automation_store(
    automation_store: &mut Option<crate::storage::automations::Automations>,
    opened_as: &mut Option<(u64, u64)>,
    left_runs_closed_for: &mut Option<(std::path::PathBuf, Option<(u64, u64)>)>,
    roots: &crate::storage::stores::Roots,
    policy: crate::storage::perms::Policy,
    log: &DaemonLog,
) {
    let held = automations_file_identity(roots);
    if automation_store.is_some() && held != *opened_as {
        *automation_store = None;
    }
    if let Some(store) = automation_store.as_ref() {
        match store.list() {
            Ok(_) => super::log::once_a_change().comes_right(log, &listing_about(roots), "automations: the automation store answers again."),
            Err(err) => {
                super::log::once_a_change().goes_wrong(log, &listing_about(roots), format!(
                    "automations: the store this scheduler holds open stopped \
                     answering ({err}). It is opened again on each tick until it answers."
                ));
                *automation_store = None;
            }
        }
    }
    if automation_store.is_none() {
        match crate::storage::automations::Automations::at(
            roots.get(crate::storage::stores::Store::Automations), policy,
        ) {
            Ok(store) => {
                super::log::once_a_change().comes_right(log, &automations_about(roots), "automations: the automation store opens again, so automations run again.");
                let opening = (roots.get(crate::storage::stores::Store::Automations).to_path_buf(), automations_file_identity(roots));
                if left_runs_closed_for.as_ref() != Some(&opening) {
                    super::automate::close_runs_a_stopped_daemon_left(&store, Some(log));
                    *left_runs_closed_for = Some(opening);
                }
                *automation_store = Some(store.keeping_results_in(roots.results_root()));
                *opened_as = automations_file_identity(roots);
            }
            Err(err) => super::log::once_a_change().goes_wrong(log, &automations_about(roots), format!("automations: {err}")),
        }
    }
}

fn delivery_connection_ready(log: &DaemonLog, roots: &crate::storage::stores::Roots) {
    super::log::once_a_change().comes_right(log, &delivery_connection_about(roots), "automations: the delivery connection is ready again.");
}

fn delivery_connection_failed(log: &DaemonLog, roots: &crate::storage::stores::Roots, why: &str) {
    super::log::once_a_change().goes_wrong(log, &delivery_connection_about(roots), format!("automations: the delivery connection could not be made ready: {why}"));
}

fn finished_runs_deliverable(log: &DaemonLog, roots: &crate::storage::stores::Roots) {
    super::log::once_a_change().comes_right(log, &finished_runs_about(roots), "automations: finished runs can be delivered again.");
}

fn finished_runs_undeliverable(log: &DaemonLog, roots: &crate::storage::stores::Roots, why: &str) {
    super::log::once_a_change().goes_wrong(log, &finished_runs_about(roots), format!("automations: finished runs could not be delivered: {why}"));
}

fn listing_about(roots: &crate::storage::stores::Roots) -> String {
    format!("automation store listing {}", roots.get(crate::storage::stores::Store::Automations).display())
}

pub(crate) fn automations_about(roots: &crate::storage::stores::Roots) -> String {
    format!("automation store {}", roots.get(crate::storage::stores::Store::Automations).display())
}

fn delivery_connection_about(roots: &crate::storage::stores::Roots) -> String {
    format!("automation delivery connection {}", roots.get(crate::storage::stores::Store::Automations).display())
}

fn finished_runs_about(roots: &crate::storage::stores::Roots) -> String {
    format!("automation finished-run delivery {}", roots.get(crate::storage::stores::Store::Automations).display())
}

fn configuration(
    cwd: &std::path::Path,
    log: &DaemonLog,
    unreadable: &mut Option<String>,
    pages: Option<&super::browser::Access>,
) -> Option<crate::config::Config> {
    let tell = |message: String| {
        if let Some(pages) = pages {
            pages.tell_every_page(&super::protocol::ServerMessage::Notice { message });
        }
    };
    match crate::config::load_for_cwd(cwd) {
        Ok(loaded) => {
            if unreadable.take().is_some() {
                let said = "The configuration reads again, so reminders, automation deliveries and scheduled backups resume.";
                log.write(said);
                tell(said.to_string());
            }
            Some(loaded)
        }
        Err(err) => {
            let said = err.to_string().trim().trim_start_matches("error: ").to_string();
            if unreadable.as_deref() != Some(said.as_str()) {
                let told = format!(
                    "The configuration could not be read, so reminders, automation deliveries and scheduled backups wait until it can be: {said}"
                );
                log.error(&told);
                tell(told);
                *unreadable = Some(said);
            }
            None
        }
    }
}

type ClockMaintenanceStore = (crate::storage::stores::Roots, Option<(u64, u64)>, crate::storage::automations::Automations);

fn maintenance_connection_matches(held: &Option<ClockMaintenanceStore>, roots: &crate::storage::stores::Roots) -> bool {
    let identity = automations_file_identity(roots);
    held.as_ref().is_some_and(|(kept, opened, store)| kept == roots && *opened == identity && store.list().is_ok())
}

fn maintenance_automations<'a>(held: &'a Option<ClockMaintenanceStore>, roots: &crate::storage::stores::Roots) -> Result<&'a crate::storage::automations::Automations, String> {
    if !maintenance_connection_matches(held, roots) {
        return Err("The delivery connection waits for the scheduler to reopen the current store on its next tick.".into());
    }
    Ok(&held.as_ref().unwrap().2)
}

fn automations_file_identity(roots: &crate::storage::stores::Roots) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let path = roots
        .get(crate::storage::stores::Store::Automations)
        .join(crate::storage::stores::AUTOMATIONS_FILE);
    let held = std::fs::metadata(path).ok()?;
    Some((held.dev(), held.ino()))
}

pub fn sweep(
    layout: &Layout,
    policy: Policy,
    cwd: &std::path::Path,
    log: Option<&DaemonLog>,
) -> usize {
    sweep_agents_on_clock(layout, policy, cwd, log, &crate::events::clock::now_iso8601(), Arc::new(crate::agents::wake::admit_cron))
}

fn report_not_woken(layout: &Layout, policy: Policy, log: Option<&DaemonLog>, name: &str, expression: &str, outcome: &crate::agents::wake::Outcome) {
    if let Some(log) = log {
        log.write(&format!(
            "agent cron: `{name}` was not woken on `{expression}`: {}",
            skipped_reason(outcome)
        ));
    }
    crate::agents::notices::raise(
        layout,
        name,
        &format!("its scheduled run on `{expression}` did not happen: {}", skipped_reason(outcome)),
        policy,
    );
}

type ClockAgentWake = Arc<dyn Fn(&Layout, &std::path::Path, &crate::agents::identity::Agent, &str) -> Result<crate::agents::wake::AdmittedTurn, Box<crate::agents::wake::Outcome>> + Send + Sync>;

const A_CLOCK_STEP_BACK_IS_AT_MOST_SECONDS: i64 = 3600;

#[derive(Debug, PartialEq, Eq)]
enum LastFiring {
    CoversThisMinute,
    FarAhead,
    Earlier,
}

fn this_minute_against(last: &str, now: &str) -> LastFiring {
    let minute_of = |stamp: &str| stamp.get(..16).map(str::to_string);
    let (Some(last_minute), Some(this_minute)) = (minute_of(last), minute_of(now)) else {
        return LastFiring::Earlier;
    };
    if last_minute == this_minute {
        return LastFiring::CoversThisMinute;
    }
    if last_minute < this_minute {
        return LastFiring::Earlier;
    }
    match (last.parse::<jiff::Timestamp>(), now.parse::<jiff::Timestamp>()) {
        (Ok(last), Ok(now)) if last.as_second() / 60 - now.as_second() / 60 <= A_CLOCK_STEP_BACK_IS_AT_MOST_SECONDS / 60 => {
            LastFiring::CoversThisMinute
        }
        _ => LastFiring::FarAhead,
    }
}

fn sweep_agents_on_clock(layout: &Layout, policy: Policy, cwd: &std::path::Path, log: Option<&DaemonLog>, now: &str, wake: ClockAgentWake) -> usize {
    let Some(epoch) = crate::events::clock::epoch_from_iso8601(now) else {
        return 0;
    };
    let zone = crate::daemon::settings::operator_zone_of_home(layout.root()).zone;
    let mut fired = 0;
    let mut scheduled = 0;

    for held in crate::agents::identity::unread(layout) {
        crate::daemon::log::note(
            layout,
            &format!(
                "`{}` cannot be loaded, so whether it is scheduled is not known and \
                 it is not fired: {}",
                held.name, held.why
            ),
        );
    }
    for agent in crate::agents::identity::installed(layout) {
        let Some(expression) = agent.schedule.cron_expression() else {
            continue;
        };
        scheduled += 1;
        if !crate::storage::cronreading::fires_at_in(expression, epoch, &zone) {
            continue;
        }
        let record = match crate::agents::index::row_of(layout, &agent.name) {
            Ok(record) => record,
            Err(why) => {
                crate::daemon::log::note(
                    layout,
                    &format!(
                        "`{}` was not fired because when it last fired cannot be read, \
                         and firing it again in the same minute would double it. {why}",
                        agent.name
                    ),
                );
                continue;
            }
        };
        match record.last_cron_fire.as_deref().map(|last| this_minute_against(last, now)) {
            Some(LastFiring::CoversThisMinute) => continue,
            Some(LastFiring::FarAhead) => crate::daemon::log::note(
                layout,
                &format!(
                    "`{}` last fired at {}, which is recorded in the future by more than a clock \
                     correction explains or is not a time at all, so it fires on the clock as it is now.",
                    agent.name,
                    record.last_cron_fire.as_deref().unwrap_or_default()
                ),
            ),
            Some(LastFiring::Earlier) | None => {}
        }
        let entry = match super::registry::Registry::in_this_process(layout.root()).map(|registry| registry.admit_agent_cron(&agent.name, cwd, expression, now)).transpose() {
            Ok(entry) => entry,
            Err(why) => {
                crate::daemon::log::note(layout, &why);
                continue;
            }
        };
        if let Err(why) = crate::agents::index::record_cron_fire(layout, &agent.name, now, policy) {
            crate::daemon::log::note(
                layout,
                &format!(
                    "`{}` was not fired because this firing could not be recorded, and without \
                     the record the next tick in the same minute would fire it again. It is retried at the next tick while its schedule still matches. If this keeps happening, another Resolute command or the daemon may be holding the agent index. Wait for that index writer to finish; `resolute agent status {}` reads the index. {why}",
                    agent.name, agent.name
                ),
            );
            continue;
        }

        let turn = match wake(layout, cwd, &agent, expression) {
            Ok(turn) => turn,
            Err(outcome) => {
                report_not_woken(layout, policy, log, &agent.name, expression, &outcome);
                continue;
            }
        };
        let work_layout = layout.clone();
        let work_name = agent.name.clone();
        let work_expression = expression.to_string();
        let log_path = log.map(|log| log.path().to_path_buf());
        let queued = dispatch_clock_agent(layout.root().to_path_buf(), agent.name.clone(), u32::MAX, move || {
            let _entry = entry;
            let held_log = log_path.and_then(|path| DaemonLog::open(&path, false).ok());
            let log = held_log.as_ref();
            match turn() {
                crate::agents::wake::Outcome::Woke { session }
                | crate::agents::wake::Outcome::Worked { session, .. } => {
                    if let Some(log) = log {
                        log.write(&format!(
                            "agent cron: `{work_name}` woke on `{work_expression}` in session {session}"
                        ));
                    }
                }
                crate::agents::wake::Outcome::Unworked { session, reason } => {
                    if let Some(log) = log {
                        log.write(&format!(
                            "agent cron: `{work_name}` woke in session {session} and reached no model: {reason}"
                        ));
                    }
                    crate::agents::notices::raise(
                        &work_layout,
                        &work_name,
                        &format!("its scheduled run on `{work_expression}` woke in session {session} and did not finish: {reason}"),
                        policy,
                    );
                }
                outcome => report_not_woken(&work_layout, policy, log, &work_name, &work_expression, &outcome),
            }
        });
        match queued {
            Ok(_) => fired += 1,
            Err(why) => crate::agents::notices::raise(layout, &agent.name, &format!("its scheduled run on `{expression}` could not start its worker: {why}; the minute was recorded and will not be started twice"), policy),
        }
    }
    for agent in crate::agents::identity::installed(layout) {
        let ready = crate::agents::waiting::ready_for_clock(layout, &agent.name, policy).unwrap_or_else(|why| {
            crate::daemon::log::note(layout, &format!("agent wakes: `{}` held wakes were left queued: {why}", agent.name));
            false
        });
        if !ready || crate::agents::inflight::sessions_open(&agent.name) >= agent.runtime.max_concurrent_sessions {
            continue;
        }
        let work_layout = layout.clone();
        let name = agent.name.clone();
        let result = dispatch_clock_agent(layout.root().to_path_buf(), name.clone(), agent.runtime.max_concurrent_sessions, move || {
            if let Some(outcome) = crate::agents::wake::wake_one_waiting(&work_layout, &agent) {
                crate::daemon::log::note(&work_layout, &format!("agent wakes: `{}` ran a held wake: {}", agent.name, skipped_reason(&outcome)));
            }
        });
        if let Err(why) = result { crate::daemon::log::note(layout, &format!("agent wakes: `{name}` could not start its held-wake worker: {why}")); }
    }
    if let Some(log) = log {
        log.debug(&format!(
            "agent cron: swept {scheduled} scheduled agent(s) at {}, {fired} dispatched",
            &now[..16.min(now.len())]
        ));
    }
    fired
}

pub(super) fn skipped_reason(outcome: &crate::agents::wake::Outcome) -> String {
    match outcome {
        crate::agents::wake::Outcome::NotArmed { state } => {
            format!("the agent is {}", state.as_str())
        }
        crate::agents::wake::Outcome::Refused { why } => why.clone(),
        crate::agents::wake::Outcome::OverBudget { message } => message.clone(),
        crate::agents::wake::Outcome::NoManifest { detail } => detail.clone(),
        crate::agents::wake::Outcome::Woke { session }
        | crate::agents::wake::Outcome::Worked { session, .. }
        | crate::agents::wake::Outcome::Unworked { session, .. } => format!("it woke in session {session}"),
    }
}

#[cfg(test)]
mod held_store {
    #[test]
    fn a_held_store_that_cannot_be_listed_is_said_once() {
        let dir = crate::storage::scratch::root().join(format!("held-store-listing-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = crate::storage::stores::Roots::under_home(&layout);
        roots.ensure().unwrap();
        let log = super::super::log::DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let policy = crate::storage::perms::Policy::default();
        let (mut held, mut opened_as, mut closed) = (None, None, None);
        super::hold_the_automation_store(&mut held, &mut opened_as, &mut closed, &roots, policy, &log);
        assert!(held.is_some() && closed.is_some(), "the control failed: the store did not open, or its left runs were not closed");
        let closed_first = closed.clone();
        let automation = crate::storage::automations::Draft {
            name: "standup".to_string(),
            cron: "0 9 * * *".to_string(),
            instructions: "Summarize yesterday's commits.".to_string(),
            delivery: "dashboard".to_string(),
            enabled: true,
            ..crate::storage::automations::Draft::default()
        };
        held.as_ref().unwrap().create(&automation).unwrap();
        rusqlite::Connection::open(roots.get(crate::storage::stores::Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE))
            .unwrap()
            .execute_batch("UPDATE automations SET name = x'00ff';")
            .unwrap();
        let reopens = crate::storage::automations::Automations::at(roots.get(crate::storage::stores::Store::Automations), policy).is_ok();
        let first = held.is_some();
        for _ in 0..3 {
            super::hold_the_automation_store(&mut held, &mut opened_as, &mut closed, &roots, policy, &log);
        }
        let written = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first && reopens, "the control failed: no store was held before the listing broke, or the broken store no longer opens");
        let said = written.lines().filter(|line| line.contains("stopped answering")).count();
        assert_eq!(said, 1, "a held store that cannot be listed was said again on every tick:\n{written}");
        assert_eq!(closed, closed_first, "reopening the same automations file closed a stopped daemon's runs again");
    }

    #[test]
    fn a_store_moved_to_another_file_has_a_stopped_daemons_runs_closed() {
        let dir = crate::storage::scratch::root().join(format!("held-store-moved-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(dir.join("first")));
        let second = crate::storage::stores::Roots::under_home(&crate::storage::Layout::at(dir.join("second")));
        first.ensure().unwrap();
        second.ensure().unwrap();
        let policy = crate::storage::perms::Policy::default();
        drop(crate::storage::automations::Automations::at(second.get(crate::storage::stores::Store::Automations), policy).unwrap());
        let file = second.get(crate::storage::stores::Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE);
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch("INSERT INTO runs (id, automation_id, started_at, state, generation) VALUES (7, 1, 100, 'started', 'a-stopped-daemon');")
            .unwrap();
        let log = super::super::log::DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let (mut held, mut opened_as, mut closed) = (None, None, None);
        super::hold_the_automation_store(&mut held, &mut opened_as, &mut closed, &first, policy, &log);
        assert!(held.is_some() && closed.is_some(), "the control failed: the first store did not open");
        held = None;
        super::hold_the_automation_store(&mut held, &mut opened_as, &mut closed, &second, policy, &log);
        let state: String = rusqlite::Connection::open(&file).unwrap().query_row("SELECT state FROM runs WHERE id = 7", [], |row| row.get(0)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(state, "started", "a stopped daemon's run in the store the configuration moved to was left open");
    }
}

#[cfg(test)]
mod delivery_keys {
    #[test]
    fn the_delivery_connection_and_finished_run_delivery_are_each_said_once_when_both_keep_failing() {
        let dir = crate::storage::scratch::root().join(format!("delivery-keys-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = crate::storage::stores::Roots::under_home(&layout);
        let log = super::super::log::DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        for _ in 0..3 {
            super::delivery_connection_failed(&log, &roots, "busy");
            super::finished_runs_undeliverable(&log, &roots, "waits for the scheduler");
        }
        let written = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let count = |text: &str| written.lines().filter(|line| line.contains(text)).count();
        assert_eq!(count("delivery connection could not be made ready"), 1, "the delivery connection's failure was said again on every tick:\n{written}");
        assert_eq!(count("finished runs could not be delivered"), 1, "finished-run delivery's failure was said again on every tick:\n{written}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scheduled_work_that_could_not_start_says_it_is_tried_on_the_next_tick() {
        let dir = crate::storage::scratch::root().join(format!("cron-worker-refused-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = super::super::log::DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let mut said = false;
        super::said_whether_it_ran(&log, "noon", "Reminders", &mut said, Err(std::io::Error::other("no thread was available")));
        drop(log);
        let written = crate::security::outbound::read_text_within(&dir.join("daemon.log"), 1 << 20).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(written.contains("Reminders could not start on their worker and will be tried on the next tick: no thread was available"), "{written}");
    }

    use super::*;

    #[test]
    fn a_firing_that_cannot_be_recorded_is_not_made() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-cron-unrecorded-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        let _registry = crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new());
        let install = crate::agents::identity::install_dir(&layout, "scout").expect("an agent directory");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(
            install.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"scout reads.\"\n\n[memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"cron\"\ncron = \"* * * * *\"\n",
        )
        .unwrap();
        assert_eq!(crate::agents::identity::installed(&layout).len(), 1, "the fixture agent did not load");
        let agents = layout.agents();
        std::fs::set_permissions(&agents, std::fs::Permissions::from_mode(0o555)).unwrap();
        let unwritable = crate::agents::index::record_cron_fire(&layout, "scout", &crate::events::clock::iso8601(1_601_078_400), Policy::default()).is_err();
        let fired = sweep(&layout, Policy::default(), &dir, None);
        std::fs::set_permissions(&agents, std::fs::Permissions::from_mode(0o755)).unwrap();
        let said = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(unwritable, "the control failed: the agent index could still be written");
        assert_eq!(fired, 0, "the agent fired with no record of it, so the next tick in the same minute fires it again");
        assert!(said.contains("`scout` was not fired because this firing could not be recorded, and without the record the next tick in the same minute would fire it again. It is retried at the next tick while its schedule still matches. If this keeps happening, another Resolute command or the daemon may be holding the agent index. Wait for that index writer to finish; `resolute agent status scout` reads the index."), "{said}");
    }

    #[test]
    fn restart_admission_holds_a_clock_firing_before_recording_it() {
        use std::sync::mpsc;
        use std::time::Duration;
        let root = crate::storage::scratch::root().join(format!("restart-clock-{}", crate::session::live::new_id()));
        let layout = Layout::at(&root);
        let policy = Policy::default();
        let dir = crate::agents::identity::install_dir(&layout, "ticker").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"ticker\"\nversion = \"1.0.0\"\nsummary = \"Ticks\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"helper\"\npersona = \"Ticks.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"cron\"\ncron = \"* * * * *\"\n").unwrap();
        crate::agents::index::activate(&layout, "ticker", policy).unwrap();
        let registry = super::super::registry::Registry::new(&root, super::super::perm::Broker::new());
        assert!(registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let (woken, woke) = mpsc::channel();
        let wake: ClockAgentWake = Arc::new(move |_, _, _, _| {
            woken.send(()).unwrap();
            Err(Box::new(crate::agents::wake::Outcome::Refused { why: "counted without a model".into() }))
        });
        let home = root.clone();
        let now = crate::events::clock::now_iso8601();
        let at = now.clone();
        let clock = std::thread::spawn(move || sweep_agents_on_clock(&Layout::at(&home), policy, &home, None, &at, wake));
        let folder = root.join("restart-held");
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !std::fs::read_dir(&folder).is_ok_and(|entries| entries.count() == 1) {
            assert!(std::time::Instant::now() < until, "the clock firing was not held durably");
            std::thread::sleep(Duration::from_millis(5));
        }
        let held = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
        let request: serde_json::Value = serde_json::from_slice(&std::fs::read(held).unwrap()).unwrap();
        assert_eq!(request["kind"], "agent_cron");
        assert_eq!(request["at"], now);
        assert!(crate::agents::index::get(&layout, "ticker").unwrap().last_cron_fire.is_none());
        assert!(woke.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(!clock.is_finished());
        registry.release_restart_hold();
        woke.recv_timeout(Duration::from_secs(5)).unwrap();
        clock.join().unwrap();
        assert_eq!(crate::agents::index::get(&layout, "ticker").unwrap().last_cron_fire.as_deref(), Some(now.as_str()));
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn contended_ticks_neither_record_nor_start_a_firing() {
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(Some(std::time::Duration::from_millis(300))));
        let root = crate::storage::scratch::root().join(format!("clock-contention-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = Layout::at(&root);
        let policy = Policy::default();
        let dir = crate::agents::identity::install_dir(&layout, "ticker").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"ticker\"\nversion = \"1.0.0\"\nsummary = \"Ticks\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"helper\"\npersona = \"Ticks.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"cron\"\ncron = \"* * * * *\"\n").unwrap();
        crate::agents::index::activate(&layout, "ticker", policy).unwrap();
        let index = crate::agents::index::path(&layout);
        let before = std::fs::read(&index).unwrap();
        let held = crate::storage::lock::exclusive(&index);
        assert!(held.was_taken());
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = woken.clone();
        let wake: ClockAgentWake = Arc::new(move |_, _, _, _| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(Box::new(crate::agents::wake::Outcome::Refused { why: "counted".into() }))
        });
        let now = crate::events::clock::now_iso8601();
        for _ in 0..2 {
            assert_eq!(sweep_agents_on_clock(&layout, policy, &root, None, &now, wake.clone()), 0);
        }
        let after = std::fs::read(&index).unwrap();
        let while_held = woken.load(std::sync::atomic::Ordering::SeqCst);
        drop(held);
        assert_eq!(while_held, 0, "an unrecorded firing started under contention");
        assert_eq!(after, before, "a tick wrote without holding the index");
        sweep_agents_on_clock(&layout, policy, &root, None, &now, wake.clone());
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(crate::agents::index::get(&layout, "ticker").unwrap().last_cron_fire.as_deref(), Some(now.as_str()));
        sweep_agents_on_clock(&layout, policy, &root, None, &now, wake);
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1, "same-minute firing duplicated");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_clock_set_back_does_not_fire_a_minute_already_fired_again() {
        let root = crate::storage::scratch::root().join(format!("clock-set-back-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        let policy = Policy::default();
        let _registry = crate::daemon::registry::Registry::new(root.clone(), crate::daemon::perm::Broker::new());
        let dir = crate::agents::identity::install_dir(&layout, "ticker").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"ticker\"\nversion = \"1.0.0\"\nsummary = \"Ticks\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"helper\"\npersona = \"Ticks.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"cron\"\ncron = \"*/5 * * * *\"\n",
        )
        .unwrap();
        assert_eq!(crate::agents::identity::installed(&layout).len(), 1, "the fixture agent did not load");
        crate::agents::index::record_cron_fire(&layout, "ticker", &crate::events::clock::iso8601(1_602_333_000), policy).unwrap();
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counting = Arc::clone(&woken);
        let wake: ClockAgentWake = Arc::new(move |_, _, _, _| {
            counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(Box::new(crate::agents::wake::Outcome::Refused { why: "counted".into() }))
        });
        sweep_agents_on_clock(&layout, policy, &root, None, &crate::events::clock::iso8601(1_602_332_700), wake.clone());
        let after_the_step_back = woken.load(std::sync::atomic::Ordering::SeqCst);
        sweep_agents_on_clock(&layout, policy, &root, None, &crate::events::clock::iso8601(1_602_333_300), wake.clone());
        let after_the_next_minute = woken.load(std::sync::atomic::Ordering::SeqCst);
        crate::agents::index::record_cron_fire(&layout, "ticker", &crate::events::clock::iso8601(1_633_869_000), policy).unwrap();
        sweep_agents_on_clock(&layout, policy, &root, None, &crate::events::clock::iso8601(1_602_333_600), wake);
        let after_a_firing_recorded_a_year_ahead = woken.load(std::sync::atomic::Ordering::SeqCst);
        let logged = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(after_the_step_back, 0, "a minute at or before the last firing fired again after the clock was set back");
        assert_eq!(after_the_next_minute, 1, "the control failed: the next due minute did not fire");
        assert_eq!(after_a_firing_recorded_a_year_ahead, 2, "a firing once recorded by a clock far ahead silenced the agent");
        assert!(logged.contains("recorded in the future"), "the far-ahead firing was passed over without a word:\n{logged}");
    }

    #[test]
    fn a_last_firing_ahead_is_skipped_only_within_an_hour_and_an_unreadable_one_is_not_trusted() {
        let now = &crate::events::clock::iso8601(1_602_329_400);
        assert_eq!(this_minute_against(&crate::events::clock::iso8601(1_602_329_441), now), LastFiring::CoversThisMinute);
        assert_eq!(this_minute_against(&crate::events::clock::iso8601(1_602_329_340), now), LastFiring::Earlier);
        assert_eq!(this_minute_against(&crate::events::clock::iso8601(1_602_333_059), now), LastFiring::CoversThisMinute);
        assert_eq!(this_minute_against(&crate::events::clock::iso8601(1_602_333_060), now), LastFiring::FarAhead);
        assert_eq!(this_minute_against("zzzz-not-a-time-at-all", now), LastFiring::FarAhead);
        assert_eq!(this_minute_against("9999-99-99T99:99", now), LastFiring::FarAhead);
    }

    #[test]
    fn a_sweep_with_no_agents_fires_nothing_and_does_not_panic() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-cron-empty-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        assert_eq!(sweep(&layout, Policy::default(), &dir, None), 0);
        let started = start(
            layout,
            Policy::default(),
            Arc::new(DaemonLog::stderr_only()),
            None,
            None,
        );
        assert!(started.is_ok(), "the scheduler would not start");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn dispatch_clock_maintenance(active: Arc<AtomicBool>, work: impl FnOnce() + Send + 'static) -> std::io::Result<bool> {
    if active.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() { return Ok(false); }
    struct ClockWorkGuard(Arc<AtomicBool>);
    impl Drop for ClockWorkGuard { fn drop(&mut self) { self.0.store(false, Ordering::SeqCst); } }
    let guard = ClockWorkGuard(active);
    std::thread::Builder::new().name("scheduled-work".into()).spawn(move || { let _guard = guard; work(); })?;
    Ok(true)
}

type ClockAgentJobs = std::sync::Mutex<std::collections::HashMap<(std::path::PathBuf, String), std::sync::Weak<std::sync::atomic::AtomicU32>>>;
fn clock_agent_jobs() -> &'static ClockAgentJobs {
    static ACTIVE: std::sync::OnceLock<ClockAgentJobs> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

#[cfg(test)]
std::thread_local! { static CLOCK_AGENT_DISPATCHES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

fn dispatch_clock_agent(home: std::path::PathBuf, name: String, limit: u32, work: impl FnOnce() + Send + 'static) -> std::io::Result<bool> {
    let active = {
        let mut agents = clock_agent_jobs().lock().unwrap_or_else(|why| why.into_inner());
        agents.retain(|_, held| held.strong_count() > 0);
        let entry = agents.entry((home, name)).or_default();
        match entry.upgrade() {
            Some(held) => held,
            None => { let held = Arc::new(std::sync::atomic::AtomicU32::new(0)); *entry = Arc::downgrade(&held); held }
        }
    };
    if active.try_update(Ordering::SeqCst, Ordering::SeqCst, |count| (count < limit).then(|| count + 1)).is_err() { return Ok(false); }
    struct AgentClockSlot(Arc<std::sync::atomic::AtomicU32>);
    impl Drop for AgentClockSlot { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); } }
    let guard = AgentClockSlot(active);
    std::thread::Builder::new().name("scheduled-agent".into()).spawn(move || { let _guard = guard; work(); })?;
    #[cfg(test)]
    CLOCK_AGENT_DISPATCHES.with(|count| count.set(count.get() + 1));
    Ok(true)
}

#[cfg(test)]
mod scheduling_guards {
    use super::*;
    use std::sync::{mpsc, Condvar, Mutex};
    use std::time::Duration;

    type HeldGate = Arc<(Mutex<bool>,Condvar)>;

    fn held_work() -> (HeldGate, impl FnOnce() + Send + 'static, mpsc::Receiver<()>) {
        let gate=Arc::new((Mutex::new(false),Condvar::new()));let held=gate.clone();let (began,started)=mpsc::channel();
        let work=move || { began.send(()).unwrap();let (lock,changed)=&*held;let mut release=lock.lock().unwrap();while !*release { release=changed.wait(release).unwrap(); } };
        (gate,work,started)
    }
    fn release(gate: &HeldGate) { let (lock,changed)=&**gate;*lock.lock().unwrap()=true;changed.notify_all(); }

    #[test]
    fn scheduled_workers_honor_the_agents_configured_session_count() {
        let (one,first,started_one)=held_work();let (two,second,started_two)=held_work();
        let root=crate::storage::scratch::root().join(format!("cron-capacity-{}-{}",std::process::id(),crate::session::live::new_id()));let a=root.clone();let b=root.clone();
        let first=std::thread::spawn(move || dispatch_clock_agent(a,"helper".into(),2,first).unwrap());
        started_one.recv_timeout(Duration::from_secs(5)).unwrap();
        let second=std::thread::spawn(move || dispatch_clock_agent(b,"helper".into(),2,second).unwrap());
        started_two.recv_timeout(Duration::from_secs(5)).unwrap();
        let third=dispatch_clock_agent(root,"helper".into(),2,||{}).unwrap();
        release(&one);release(&two);assert!(first.join().unwrap());assert!(second.join().unwrap());
        assert!(!third,"the scheduler ignored the configured worker count");
    }

    #[test]
    fn a_busy_clock_worker_does_not_create_overlapping_work() {
        for agent_lane in [false,true] {
            let (gate,work,started)=held_work();let active=Arc::new(AtomicBool::new(false));let first=active.clone();
            let root=crate::storage::scratch::root().join(format!("cron-bounded-{}-{}",std::process::id(),crate::session::live::new_id()));let home=root.clone();
            let clock=std::thread::spawn(move || if agent_lane { dispatch_clock_agent(home,"one".into(),1,work).unwrap() } else { dispatch_clock_maintenance(first,work).unwrap() });
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let repeated=if agent_lane { dispatch_clock_agent(root,"one".into(),1,||{}).unwrap() } else { dispatch_clock_maintenance(active,||{}).unwrap() };
            release(&gate);clock.join().unwrap();
            assert!(!repeated,"a busy lane admitted overlapping work instead of bounding the worker count");
        }
    }

    #[test]
    fn a_slow_delivery_does_not_hold_the_next_minute_check() {
        let (gate,delivery,started)=held_work();let (minute,ticks)=mpsc::channel();let active=Arc::new(AtomicBool::new(false));
        let clock=std::thread::spawn(move || {
            minute.send(0).unwrap();dispatch_clock_maintenance(active.clone(),delivery).unwrap();
            minute.send(60).unwrap();dispatch_clock_maintenance(active,||{}).unwrap();
        });
        assert_eq!(ticks.recv_timeout(Duration::from_secs(5)).unwrap(),0);started.recv_timeout(Duration::from_secs(5)).unwrap();
        let next=ticks.recv_timeout(Duration::from_millis(300));release(&gate);clock.join().unwrap();
        assert_eq!(next.ok(),Some(60),"a blocked delivery kept the clock thread from checking the next minute");
    }
    #[test]
    fn clock_ticks_do_not_spawn_workers_for_only_skipped_message_wakes() {
        let root=crate::storage::scratch::root().join(format!("clock-skipped-42-{}-{:?}",std::process::id(),std::thread::current().id()));
        let layout=Layout::at(&root);let policy=Policy::default();
        let _registry=crate::daemon::registry::Registry::new(root.clone(),crate::daemon::perm::Broker::new());
        let agent="clock-held-42";
        let dir=crate::agents::identity::install_dir(&layout,agent).unwrap();std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE),format!("[agent]\nname = \"{agent}\"\nversion = \"1.0.0\"\nsummary = \"Held helper\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"helper\"\npersona = \"Helps.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[runtime]\nmax_concurrent_sessions = 3\n")).unwrap();
        assert_eq!(crate::agents::identity::installed(&layout).len(),1);
        let held=crate::agents::waiting::Waiting { causal_depth:0, wake:crate::agents::schedule::Wake::AgentMessage {from:"peer".into(),depth:1},cwd:root.clone(),replay:crate::agents::waiting::Replay::Preload {reason:"message".into()},priority:0 };
        crate::agents::waiting::hold_wake(&layout,agent,held,policy).unwrap();
        let running=crate::agents::inflight::session_opened(agent);
        let wake:ClockAgentWake=Arc::new(|_,_,_,_| panic!("event-driven agent was scheduled as cron"));
        let count=CLOCK_AGENT_DISPATCHES.with(|count|count.get());
        for _ in 0..3 { sweep_agents_on_clock(&layout,policy,&root,None,&crate::events::clock::iso8601(1_602_309_600),wake.clone()); }
        assert_eq!(CLOCK_AGENT_DISPATCHES.with(|count|count.get()),count,"clock dispatched work that take_next skips");
        let manifest=dir.join(crate::agents::identity::MANIFEST_FILE);
        let body=std::fs::read_to_string(&manifest).unwrap().replace("max_concurrent_sessions = 3", "max_concurrent_sessions = 1");std::fs::write(&manifest,body).unwrap();
        let path=dir.join(crate::agents::waiting::WAITING_FILE);
        let mut row:serde_json::Value=serde_json::from_str(std::fs::read_to_string(&path).unwrap().trim()).unwrap();row["held_since"]=serde_json::json!(crate::agents::wake::epoch_now().saturating_sub(3601));std::fs::write(&path,format!("{row}\n")).unwrap();
        for _ in 0..3 { sweep_agents_on_clock(&layout,policy,&root,None,&crate::events::clock::iso8601(1_602_309_600),wake.clone()); }
        assert_eq!(crate::agents::notices::take_for(&layout,agent,policy).unwrap().len(),1,"session limit suppressed the hour notice");
        assert_eq!(CLOCK_AGENT_DISPATCHES.with(|count|count.get()),count);
        drop(running);
        sweep_agents_on_clock(&layout,policy,&root,None,&crate::events::clock::iso8601(1_602_309_600),wake);
        assert_eq!(CLOCK_AGENT_DISPATCHES.with(|count|count.get()),count+1,"released held wake was never dispatched");
        let until=std::time::Instant::now()+Duration::from_secs(5);
        while clock_agent_jobs().lock().unwrap().iter().any(|((home,_),job)| home==&root&&job.strong_count()>0) {
            assert!(std::time::Instant::now()<until,"fixture worker did not finish");std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("six real clock ticks: zero worker spawns, one hour notice at session limit; session release dispatches once");
    }

    #[test]
    fn a_long_agent_turn_does_not_hold_another_agents_minute() {
        let (gate,turn,started)=held_work();let turn=Mutex::new(Some(turn));let (other,ran)=mpsc::channel();
        let root=crate::storage::scratch::root().join(format!("cron-worker-{}-{}",std::process::id(),crate::session::live::new_id()));
        let layout=Layout::at(&root);
        let _registry=crate::daemon::registry::Registry::new(root.clone(),crate::daemon::perm::Broker::new());
        for (name,minute) in [("first",0),("second",1)] {
            let dir=crate::agents::identity::install_dir(&layout,name).unwrap();std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE),format!("[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Scheduled helper\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"helper\"\npersona = \"Helps.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"cron\"\ncron = \"{minute} 10 * * *\"\n")).unwrap();
        }
        assert_eq!(crate::agents::identity::installed(&layout).len(),2);
        let wake: ClockAgentWake=Arc::new(move |_,_,agent,_| {
            let name=agent.name.clone();
            let held: Option<Box<dyn FnOnce()+Send>>=if name=="first" { turn.lock().unwrap().take().map(|turn| Box::new(turn) as Box<dyn FnOnce()+Send>) } else { None };
            let other=other.clone();
            Ok(Box::new(move || {
                match held { Some(turn)=>turn(), None if name!="first"=>other.send(60).unwrap(), None=>{} }
                crate::agents::wake::Outcome::Woke {session:name}
            }))
        });
        let home=root.clone();let clock=std::thread::spawn(move || {
            sweep_agents_on_clock(&layout,Policy::default(),&home,None,&crate::events::clock::iso8601(1_599_127_200),wake.clone());
            sweep_agents_on_clock(&layout,Policy::default(),&home,None,&crate::events::clock::iso8601(1_599_127_260),wake);
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();let second=ran.recv_timeout(Duration::from_millis(300));
        release(&gate);clock.join().unwrap();
        let until=std::time::Instant::now()+Duration::from_secs(5);
        while clock_agent_jobs().lock().unwrap().iter().any(|((home,_),job)| home==&root && job.strong_count()>0) {
            assert!(std::time::Instant::now()<until,"fixture workers did not finish");std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(second.ok(),Some(60),"the first model turn kept another agent off its scheduled minute");
    }
}
