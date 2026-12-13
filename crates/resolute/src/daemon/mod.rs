pub mod accept;
pub mod automate;
pub mod browser;
pub mod canaries;
pub mod carried;
pub mod conn;
pub mod cron;
pub mod dashboard;
pub mod files;
pub mod dashboard_tls;
pub mod deploy;
pub mod device_record;
pub mod credentials;
pub mod devices;
pub mod physical_devices;
pub mod home_address;
pub mod home_network;
pub mod updates;
pub mod restart;
pub mod backups;
pub mod levels;
pub mod device_door;
pub mod log;
pub mod mail_config;
pub mod marks;
pub mod models;
pub mod modeswitch;
pub mod operators_file;
pub mod page_identity;
pub mod perm;
pub mod pidfile;
pub mod platform_asks;
pub mod platform_pairing;
pub mod platforms;
pub mod project_ids;
pub mod protocol;
pub mod registry;
pub mod reminders;
pub mod sessionctl;
pub mod sessions;
pub mod settings;
pub mod settings_input;
pub mod smart_devices;
pub mod socket;
pub mod space;
pub mod state;
pub mod store_watch;
pub mod stores;
pub mod webhook;
pub mod workspace;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;

use log::DaemonLog;
use sessions::{DetachReason, SessionSupervisor};
use state::{Lifecycle, LifecycleState};

#[derive(Clone, Debug)]
pub struct DaemonSettings {
    pub layout: crate::storage::Layout,
    pub shutdown_grace_secs: u64,
    pub max_concurrent_sessions: i64,
    pub max_concurrent_tool_executions: i64,
    pub session_memory_budget_mb: i64,
    pub total_memory_budget_mb: i64,
    pub foreground: bool,
    pub log_level: log::Level,
    pub log_lifecycle: crate::storage::logrotate::LogLifecycle,
    pub perms: crate::storage::perms::Policy,
    pub mcp: crate::mcp::provider::Settings,
    pub stores: crate::storage::stores::Roots,
    pub config: Option<crate::config::Config>,
}

pub struct Daemon {
    settings: DaemonSettings,
    lifecycle: Lifecycle,
    log: Arc<DaemonLog>,
    supervisor: Arc<dyn SessionSupervisor>,
    registry: Option<registry::Registry>,
    mcp: Option<Arc<crate::mcp::listen::Control>>,
    started: Instant,
    connections: Arc<AtomicU64>,
    socket_checks: AtomicU64,
    shutdown: Arc<Notify>,
    restart: Arc<restart::Scheduler>,
}

#[derive(Debug)]
pub enum DaemonError {
    Socket(socket::SocketError),
    PidFile(pidfile::PidFileError),
    Io(std::io::Error),
    Unreadable(String),
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DaemonError::Socket(e) => write!(f, "{e}"),
            DaemonError::PidFile(e) => write!(f, "{e}"),
            DaemonError::Io(e) => write!(f, "{e}"),
            DaemonError::Unreadable(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl Daemon {
    pub fn new(
        settings: DaemonSettings,
        log: Arc<DaemonLog>,
        supervisor: Arc<dyn SessionSupervisor>,
    ) -> Self {
        Daemon {
            restart: restart::for_home(settings.layout.root()),
            settings,
            lifecycle: Lifecycle::new(),
            log,
            supervisor,
            registry: None,
            mcp: None,
            started: Instant::now(),
            connections: Arc::new(AtomicU64::new(0)),
            socket_checks: AtomicU64::new(0),
            shutdown: Arc::new(Notify::new()),
        }
    }

    pub fn with_registry(
        settings: DaemonSettings,
        log: Arc<DaemonLog>,
        registry: registry::Registry,
    ) -> Self {
        let lifecycle = Lifecycle::new();
        let registry = registry.following_lifecycle(lifecycle.clone());
        let supervisor: Arc<dyn SessionSupervisor> = Arc::new(registry.clone());
        let mcp = Arc::new(crate::mcp::listen::Control::new(
            registry.clone(),
            settings.layout.clone(),
            settings.mcp.clone(),
            settings.perms,
        ));
        Daemon {
            registry: Some(registry),
            mcp: Some(mcp),
            lifecycle,
            ..Daemon::new(settings, log, supervisor)
        }
    }

    pub fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn transition(&self, next: LifecycleState) {
        if let Some(from) = self.lifecycle.advance(next) {
            self.log.write(&format!("state {from} -> {next}"));
        }
    }

    pub async fn run(&self) -> Result<(), DaemonError> {
        crate::storage::Layout::this_process_runs_on(self.layout().root());
        crate::sandbox::kill::become_subreaper().map_err(DaemonError::Io)?;
        if let Some(said) = crate::security::bridge::this_process_holds_its_hard_open_file_limit() { self.log.error(&said); }
        self.log.write("starting");
        let exe = std::env::current_exe().map_err(DaemonError::Io)?;
        match crate::update::apply::recover_unconfirmed(&exe) {
            Ok(crate::update::apply::Recovery::Restored(said)) => { self.log.write(&said); crate::output::tell_whoever_acted(&said.to_string()); return Err(DaemonError::Unreadable(said)); }
            Err(why) => { self.log.error(&why); crate::output::tell_whoever_acted(&why.to_string()); return Err(DaemonError::Unreadable(why)); }
            Ok(crate::update::apply::Recovery::Notice(said)) => { self.log.write(&said); crate::output::tell_whoever_acted(&said.to_string()); }
            Ok(_) => {}
        }
        self.log
            .write(&crate::sandbox::kill::reap_what_a_departed_daemon_left(
                std::process::id(),
            ));

        let layout = self.layout();
        log::writes_for(&layout, &self.log);
        let _pid_guard =
            pidfile::PidFile::acquire(&self.settings.layout.pid()).map_err(DaemonError::PidFile)?;

        if let Err(err) = crate::storage::tree::ensure(&layout) {
            self.log
                .error(&format!("cannot create the storage tree: {err}"));
        }
        match crate::tools::paths::git_registry::install(&layout.root().join("git-automation")) {
            Ok(recovered) => recovered.iter().filter_map(crate::tools::paths::git_registry::Inspection::notice).for_each(|notice| self.log.write(&notice)),
            Err(why) => self.log.error(&why),
        }
        match devices::retire_pin_keys(layout.root()) {
            Ok(true) => self.log.write("Paired devices remain approved; every browser enters the user password at each open."),
            Ok(false) => {},
            Err(why) => self.log.error(&format!("The operator must repair the device record before unsupported PIN keys can be removed: {why}")),
        }
        match crate::projects::identity::notes_from_giving_ids(layout.root()) {
            Ok(notes) => notes.iter().for_each(|note| self.log.write(note)),
            Err(why) => self.log.error(&why),
        }
        if let Err(err) = crate::storage::prompts::Library::check_library_location(
            &layout,
            self.settings.stores.get(crate::storage::stores::Store::Prompts),
        ) {
            self.log.error(&format!("the prompt library at its old place was not moved: {err}"));
        }
        match self.settings.stores.ensure() {
            Ok(created) => {
                for said in crate::storage::starters::populate(
                    &self.settings.stores,
                    &created,
                    self.settings.perms,
                ) {
                    self.log.write(&said);
                }
            }
            Err(err) => self
                .log
                .error(&format!("cannot create the operator stores: {err}")),
        }

        for notice in crate::sandbox::recovery::start(&layout).map_err(DaemonError::Io)? {
            self.log.warn(&notice);
        }

        if let Some(why) = what_this_binary_cannot_read(&layout) {
            self.log.error(&why);
            return Err(DaemonError::Unreadable(why));
        }
        if let Some(config) = &self.settings.config {
            for notice in crate::cli::doctor::process_argument_faults(config) {
                self.log.warn(&notice);
                if let Some(registry) = &self.registry {
                    registry.hold_held_out(notice);
                }
            }
        }
        if let Some(said) = crate::sandbox::environment::held_back_sentence(self.settings.config.as_ref()) {
            self.log.write(&said);
        }
        if let Some(held_out) = sessions_held_out(&layout) {
            self.log.warn(&held_out);
            if let Some(registry) = &self.registry {
                registry.hold_held_out(held_out);
            }
        }
        let held_out_stores = stores_held_out(&layout, &self.settings.stores, self.settings.perms);
        reminders::tell_the_reminder_channel_once(layout.root(), held_out_stores.iter().map(|(_, _, sentence)| sentence.as_str()).collect(), self.log.clone());
        for (store, why, sentence) in held_out_stores {
            self.log.warn(&sentence);
            match store {
                crate::storage::stores::Store::Automations => log::once_a_change().already_said(&cron::automations_about(&self.settings.stores), format!("automations: {why}")),
                crate::storage::stores::Store::Schedule => log::once_a_change().already_said(&reminders::schedule_about(&self.settings.stores), reminders::unreadable_schedule(&why)),
                _ => {}
            }
            if let Some(registry) = &self.registry {
                registry.hold_held_out_store(store, sentence, self.settings.perms);
            }
        }

        self.sweep_logs(&layout);
        let _ = crate::storage::perms::sweep(&layout, self.settings.perms, &self.log);
        if let Some(warning) = crate::install::requirements::concurrency_warning(
            self.settings.max_concurrent_sessions,
            self.settings.session_memory_budget_mb,
            crate::install::requirements::machine_ram_bytes(),
        ) {
            self.log.warn(&warning);
        }

        for said in crate::agents::index::let_go_of_agents_a_stopped_daemon_left(&layout, self.settings.perms) {
            self.log.write(&said);
        }
        for said in crate::agents::index::arm_the_always_on(&layout, self.settings.perms) {
            self.log.write(&said);
        }

        let recovered = self.supervisor.recover_crashed();
        if let Some(summary) = sessions::recovery_summary(&recovered) {
            self.log.write(&summary);
            if let Some(registry) = &self.registry {
                registry.hold_recovery_notice(summary);
            }
        }

        crate::cli::team_cmd::land_held_updates(&layout);

        let listener = socket::acquire(&self.settings.layout.socket(), &crate::setup::systemd::unit_name_for(&self.settings.layout)).map_err(DaemonError::Socket)?;
        if listener.owned_path.is_some() {
            set_mode(
                &self.settings.layout.socket(),
                self.settings
                    .perms
                    .mode_for(crate::storage::perms::Class::Data),
            );
        }
        self.log.write(&format!(
            "listening on {} via {}",
            self.settings.layout.socket().display(),
            listener.mode.as_str()
        ));
        if let Some(registry) = &self.registry {
            let (layout, policy, log) = (layout.clone(), registry.session_file_policy(), self.log.clone());
            let sweeping = std::thread::Builder::new().name("crash-left-containers".to_string()).spawn(move || {
                for said in crate::tools::orchestrate::stop_what_a_killed_daemon_left(&layout, policy) {
                    log.write(&format!("crash recovery: {said}"));
                }
            });
            if let Err(err) = sweeping {
                self.log.error(&format!("crash recovery: the containers a stopped daemon left were not looked for, so any are still running: {err}"));
            }
        }
        let socket_identity = pidfile::identity(&self.settings.layout.socket());
        if crate::setup::systemd::started_by_its_unit(&self.settings.layout)
            && let Some(said) = grace_outlasts_the_unit(self.settings.shutdown_grace_secs)
        {
            self.log.log(log::Level::Warn, &said);
        }

        self.transition(LifecycleState::Running);

        if self.settings.mcp.enabled {
            match self.mcp.as_ref().map(|mcp| mcp.start()) {
                Some(Ok(notes)) => {
                    for note in notes {
                        self.log.write(&note);
                    }
                }
                Some(Err(why)) => self.log.error(&format!("MCP server did not start: {why}")),
                None => self
                    .log
                    .error("`[mcp_server] enabled` is set but this daemon owns no sessions."),
            }
        }

        let sampler = match canaries::start(self.layout(), self.settings.perms, self.log.clone()) {
            Ok(sampler) => Some(sampler),
            Err(err) => {
                self.log
                    .error(&format!("canary sampler did not start: {err}"));
                None
            }
        };

        let loaded = match self.settings.config.clone() {
            Some(config) => Some(config),
            None => match crate::config::load_for_the_daemon(self.layout().root()) {
                Ok(config) => Some(config),
                Err(err) => {
                    self.log.error(&format!(
                        "The configuration could not be read, so the daemon starts without the \
                         secrets it would keep back, the dashboard settings and the platform \
                         connectors it names: {err}. Run `resolute config check`."
                    ));
                    None
                }
            },
        };
        crate::sandbox::redaction::daemon_keeps_back(crate::sandbox::redaction::from_config(
            loaded.as_ref(),
        ));
        crate::sandbox::redaction::daemon_reads_its_secrets_again(self.layout().root());
        match crate::projects::person::detectors_at(self.layout().root()) {
            Ok(detectors) => crate::sandbox::redaction::watch_for_held_keys(self.layout().root(), &detectors),
            Err(why) => self.log.error(&why),
        }

        let surface = match (self.registry.clone(), self.mcp.clone()) {
            (Some(registry), Some(mcp)) => match browser::mint_a_launch_secret() {
                Ok(launch) => Some(Arc::new(browser::Surface {
                    registry,
                    mcp,
                    stores: Arc::new(self.settings.stores.clone()),
                    policy: self.settings.perms,
                    access: Arc::new(browser::Access::new(launch, browser::UNREACHED_GRACE).at_home(self.layout().root())),
                })),
                Err(err) => {
                    self.log.error(&format!(
                        "dashboard: no launch token, so nothing may reach it: {err}"
                    ));
                    None
                }
            },
            _ => None,
        };

        if let Ok(exe) = std::env::current_exe() {
            match crate::update::apply::finish_a_placement_a_crash_cut_short(&exe, &crate::security::signing::embedded_key()) {
                Ok(true) => self.log.write("An update that a crash interrupted had placed the new binary but not its signature; its signature is now beside it."),
                Ok(false) => {}
                Err(why) => self.log.error(&format!("Whether an interrupted update left the installed binary without its signature could not be checked: {why}")),
            }
        }

        let page_access = surface.as_ref().map(|surface| Arc::clone(&surface.access));
        if let Some(registry) = self.registry.as_ref() { registry.replay_restart_requests(); }
        let dashboard = dashboard::start(loaded.as_ref(), self.log.clone(), surface);
        let operator_jobs = self
            .registry
            .clone()
            .map(|registry| (self.settings.stores.clone(), registry));
        let cron = match cron::start(
            self.layout(),
            self.settings.perms,
            self.log.clone(),
            operator_jobs,
            page_access,
        ) {
            Ok(cron) => Some(cron),
            Err(err) => {
                self.log
                    .error(&format!("agent cron scheduler did not start: {err}"));
                None
            }
        };

        let store_watch = self.registry.clone().and_then(|registry| {
            store_watch::watch_the_stores(self.settings.stores.clone(), registry, self.log.clone())
                .map_err(|err| self.log.error(&format!("store watch did not start: {err}")))
                .ok()
        });

        let connectors =
            platforms::start(self.layout(), loaded, self.settings.perms, self.log.clone());

        let (listener, socket_identity) = self.serve(listener, socket_identity).await;
        let owned_path = listener.owned_path.clone();

        drop(connectors);
        drop(dashboard);
        drop(store_watch);
        drop(sampler);
        let scheduled = cron.as_ref().map(cron::Cron::scheduled_work).unwrap_or_default();
        drop(cron);

        tokio::select! {
            _ = self.shutdown_sequence(&scheduled) => {}
            _ = refuse_while_draining(&listener, self.registry.clone()) => {}
        }
        drop(listener);

        if let Some(path) = owned_path
            && pidfile::identity(&path) == socket_identity {
                let _ = std::fs::remove_file(path);
            }

        self.transition(LifecycleState::Stopped);
        self.log.write("stopped");
        Ok(())
    }

    fn admit_and_serve(&self, stream: tokio::net::UnixStream) {
        let Some(uid) = peer_uid(&stream) else {
            self.log.error("refused a connection whose account the kernel did not report: the daemon admits only the operator who owns it, and it cannot tell who this is. If this is your own client, retry it; if it repeats, check the daemon log for the system error.");
            return;
        };
        if !crate::sandbox::kill::uid_permitted(uid, own_uid()) {
            self.log.error(&format!(
                "refused a connection from uid {uid}: the daemon runs as uid {}, \
                 and admits only the operator who owns it. If this is your \
                 own daemon, run the client as that user.",
                own_uid()
            ));
            return;
        }
        let peer = stream
            .peer_cred()
            .map(|cred| match cred.pid() {
                Some(pid) => format!("uid {} pid {pid}", cred.uid()),
                None => format!("uid {}", cred.uid()),
            })
            .unwrap_or_default();
        let Some(stream) = accept::admit(stream, &self.log) else {
            return;
        };
        let n = self.connections.fetch_add(1, Ordering::SeqCst) + 1;
        self.log.write(&format!("client connected (total {n})"));
        let mcp = self.mcp.clone();
        let stores = Arc::new(self.settings.stores.clone());
        let policy = self.settings.perms;
        match self.registry.clone() {
            Some(registry) => match stream.into_std() {
                Ok(stream) => {
                    let _ = stream.set_nonblocking(false);
                    let mcp = mcp.unwrap_or_else(|| {
                        Arc::new(crate::mcp::listen::Control::new(
                            registry.clone(),
                            self.settings.layout.clone(),
                            self.settings.mcp.clone(),
                            self.settings.perms,
                        ))
                    });
                    let spawned = std::thread::Builder::new()
                        .name(format!("conn-{n}"))
                        .spawn(move || {
                            conn::serve_peer(
                                stream, registry, mcp, stores, policy, peer,
                            )
                        });
                    if let Err(err) = spawned {
                        self.log
                            .error(&format!("cannot serve the connection: {err}"));
                    }
                }
                Err(err) => self
                    .log
                    .error(&format!("cannot take the connection: {err}")),
            },
            None => drop(stream),
        }
    }

    async fn serve(&self, mut listener: socket::Listener, mut identity: Option<(u64, u64)>) -> (socket::Listener, Option<(u64, u64)>) {
        let mut socket_check = tokio::time::interval(Duration::from_secs(1));
        let mut sigterm = unix_signal(SignalKind::terminate());
        let mut sigint = unix_signal(SignalKind::interrupt());
        let mut sigquit = unix_signal(SignalKind::quit());
        let mut sighup = unix_signal(SignalKind::hangup());
        let mut sigusr1 = unix_signal(SignalKind::user_defined1());
        let mut sigusr2 = unix_signal(SignalKind::user_defined2());
        let mut unexamined_log: Option<String> = None;
        let mut refusals = accept::Refusals::on("the control socket");

        loop {
            tokio::select! {
                _ = socket_check.tick() => {
                    if let Some(registry) = &self.registry { self.restart.tick(registry, &self.lifecycle); }
                    let path = self.settings.layout.socket();
                    let current = pidfile::identity(&path);
                    if current.is_none() || current != identity {
                        match socket::recreate(&path) {
                            Ok(replacement) => {
                                set_mode(&path, self.settings.perms.mode_for(crate::storage::perms::Class::Data));
                                identity = pidfile::identity(&path);
                                let retired = std::mem::replace(&mut listener, replacement);
                                while let Ok(Ok((stream, _addr))) =
                                    tokio::time::timeout(Duration::ZERO, retired.listener.accept()).await
                                {
                                    self.admit_and_serve(stream);
                                }
                                self.log.write(&format!("Recreated missing `daemon.socket_path` at {}. Existing session connections remain open.", path.display()));
                            }
                            Err(why) => {
                                self.log.error(&format!("The control socket could not be recovered: {why}. Stopping to protect what occupies `daemon.socket_path`."));
                                break;
                            }
                        }
                    }
                    self.socket_checks.fetch_add(1, Ordering::SeqCst);
                    match crate::storage::logrotate::oversized(&self.layout(), self.settings.log_lifecycle) {
                        Ok(true) => self.sweep_logs(&self.layout()),
                        Ok(false) => unexamined_log = None,
                        Err(err) => {
                            let said = err.to_string();
                            if unexamined_log.as_deref() != Some(said.as_str()) {
                                self.log.error(&said);
                                unexamined_log = Some(said);
                            }
                        }
                    }
                },
                accepted = listener.listener.accept() => match accepted {
                    Ok((stream, _addr)) => {
                        if let Some(again) = refusals.took_one() {
                            self.log.write(&again);
                        }
                        self.admit_and_serve(stream)
                    }
                    Err(err) => {
                        let (pause, tell) = refusals.accept_failed(&err);
                        if let Some(said) = tell {
                            self.log.error(&said);
                        }
                        tokio::time::sleep(pause).await;
                    }
                },

                _ = sigterm.recv() => { self.log.write("SIGTERM received"); break }
                _ = sigint.recv()  => { self.log.write("SIGINT received");  break }
                _ = sigquit.recv() => { self.log.write("SIGQUIT received"); break }

                _ = sighup.recv() => {
                    self.sweep_logs(&self.layout());
                    match self.log.reopen() {
                        Ok(()) => self.log.write("SIGHUP: log reopened"),
                        Err(err) => self.log.error(&format!("SIGHUP: cannot reopen log: {err}")),
                    }
                }

                _ = sigusr1.recv() => {
                    let dump = self.diagnostic_dump();
                    self.log.write(&dump);
                    if let Some(registry) = &self.registry {
                        registry.tell_every_attached_client(&dump);
                    }
                }

                _ = sigusr2.recv() => self.log.write("SIGUSR2 received: reserved, no action"),

                _ = self.shutdown.notified() => {
                    self.log.write("shutdown requested");
                    break
                }
            }
        }
        (listener, identity)
    }

    async fn shutdown_sequence(&self, scheduled: &cron::ScheduledWork) {
        self.transition(LifecycleState::Draining);

        self.supervisor.notify_shutdown();
        let grace = Duration::from_secs(self.settings.shutdown_grace_secs);

        if grace.is_zero() {
            self.log.write("grace period is 0: detaching immediately");
        } else {
            self.log
                .write(&format!("draining, grace period {}s", grace.as_secs()));
            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                if self.supervisor.working_count() == 0 && scheduled.under_way().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        for cut in scheduled.under_way() {
            self.log.write(&format!("scheduled work cut by the stop after the grace period: {cut}"));
        }

        self.transition(LifecycleState::Detaching);
        if let Some(registry) = &self.registry {
            registry.stop_admitting_tools();
        }
        let detached = self.supervisor.detach_remaining();
        for session in &detached {
            self.log.write(&format!(
                "session {} detached ({})",
                session.id,
                DetachReason::Shutdown.as_str()
            ));
            let _ = session.reason;
        }
        if let Some(registry) = &self.registry {
            let layout = self.layout();
            for session in &detached {
                if let Some(said) = crate::tools::orchestrate::stop_for_a_shutdown(&layout, registry.session_file_policy(), &session.id) {
                    self.log.write(&said);
                }
            }
        }

        self.log
            .write(&format!("drained: {} session(s) detached", detached.len()));
        self.log.write(&crate::sandbox::kill::reap_on_stop(
            crate::sandbox::kill::SIGKILL_GRACE,
        ));
        if let Some(registry) = &self.registry {
            device_door::summarize_refusals_before_the_stop(registry.home());
        }
        self.log.say_the_refusals_it_held_back();
    }

    pub fn socket_checks(&self) -> u64 {
        self.socket_checks.load(Ordering::SeqCst)
    }

    fn layout(&self) -> crate::storage::Layout {
        self.settings.layout.clone()
    }

    fn sweep_logs(&self, layout: &crate::storage::Layout) {
        if let Err(why) = pidfile::check_path(&layout.daemon_log(), "daemon.log_path") {
            self.log.error(&why.to_string());
            return;
        }
        match crate::storage::logrotate::sweep(
            layout,
            self.settings.log_lifecycle,
            self.settings.perms,
        ) {
            Ok(swept) => {
                if swept.rotated {
                    match self.log.reopen() {
                        Ok(()) => self.log.write("daemon log rotated"),
                        Err(err) => self.log.error(&format!(
                            "the daemon log was rotated and a fresh one could not be \
                             opened, so these lines go to the rotated file: {err}"
                        )),
                    }
                }
                for path in &swept.compressed {
                    self.log.write(&format!("compressed {}", path.display()));
                }
                for path in &swept.deleted {
                    self.log
                        .write(&format!("deleted expired {}", path.display()));
                }
            }
            Err(err) => self
                .log
                .error(&format!("log lifecycle sweep failed: {err}")),
        }
    }

    pub fn diagnostic_dump(&self) -> String {
        let by_state = self
            .registry
            .as_ref()
            .map(|registry| registry.what_the_daemon_is_doing())
            .and_then(|status| status.get("sessions_by_state").cloned())
            .and_then(|held| held.as_object().cloned())
            .map(|held| {
                held.iter()
                    .map(|(state, count)| format!("{state}={count}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let memory = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status
                    .lines()
                    .find_map(|line| line.strip_prefix("VmRSS:"))
                    .map(|rest| rest.trim().to_string())
            })
            .unwrap_or_else(|| "unknown".to_string());
        format!(
            "diagnostic dump: state={} uptime={}s memory={} connections={} active_sessions={} \
             detached_sessions={} sessions_by_state({}) limits(sessions={} tools={} session_mem={}MB total_mem={}MB)",
            self.lifecycle.get(),
            self.started.elapsed().as_secs(),
            memory,
            self.connections.load(Ordering::SeqCst),
            self.supervisor.active_count(),
            self.supervisor.detached_count(),
            by_state,
            self.settings.max_concurrent_sessions,
            self.settings.max_concurrent_tool_executions,
            self.settings.session_memory_budget_mb,
            self.settings.total_memory_budget_mb,
        )
    }

    pub fn request_shutdown(&self) {
        self.shutdown.notify_one();
    }
}

pub fn unit_stop_timeout_secs() -> Option<u64> {
    include_str!("../../packaging/systemd/resolute.service")
        .lines()
        .find_map(|line| line.trim().strip_prefix("TimeoutStopSec="))
        .and_then(|held| held.trim().parse().ok())
}

pub fn grace_outlasts_the_unit(grace_secs: u64) -> Option<String> {
    let unit = unit_stop_timeout_secs()?;
    (grace_secs + 10 >= unit).then(|| {
        format!(
            "daemon.shutdown_grace_secs is {grace_secs}s, and the service unit stops waiting after \
             {unit}s and kills the daemon, so a session still finishing then is cut off. Give the \
             unit room with `systemctl --user edit <unit>.service` and a `TimeoutStopSec={}` line, \
             or lower the grace.",
            grace_secs + 10
        )
    })
}

pub fn uptime_words(secs: u64) -> String {
    let (days, hours, minutes, seconds) = (secs / 86_400, secs / 3_600 % 24, secs / 60 % 60, secs % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, _) => format!("{minutes}m {seconds}s"),
        (0, _, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

pub fn sessions_held_out(layout: &crate::storage::Layout) -> Option<String> {
    let listing = std::fs::read_dir(layout.sessions()).ok()?;
    let mut too_new: Vec<(String, u64)> = Vec::new();
    let mut unlisted: Vec<String> = Vec::new();
    for entry in listing {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                unlisted.push(err.to_string());
                continue;
            }
        };
        let id = entry.file_name().to_string_lossy().to_string();
        if let Ok(raw) = std::fs::read_to_string(layout.session_meta(&id))
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some((version, oldest)) = crate::session::Meta::reader_versions(&value)
            && oldest > crate::session::SESSION_LOG_VERSION as u64
        {
            too_new.push((id, version));
        }
    }
    too_new.sort();
    let mut said = Vec::new();
    if !too_new.is_empty() {
        said.push(format!(
            "{} session{} written in a log format newer than this binary supports (v{}) {} held out and every other session is served: {}. This binary refuses to open {}; update Resolute to read {}.",
            too_new.len(),
            if too_new.len() == 1 { "" } else { "s" },
            crate::session::SESSION_LOG_VERSION,
            if too_new.len() == 1 { "is" } else { "are" },
            too_new.iter().map(|(id, version)| format!("{id} (v{version})")).collect::<Vec<_>>().join(", "),
            if too_new.len() == 1 { "it" } else { "them" },
            if too_new.len() == 1 { "it" } else { "them" },
        ));
    }
    if !unlisted.is_empty() {
        said.push(format!(
            "{} entr{} in {} could not be read and {} skipped: {}. Give the account the daemon runs as read access to {}.",
            unlisted.len(),
            if unlisted.len() == 1 { "y" } else { "ies" },
            layout.sessions().display(),
            if unlisted.len() == 1 { "was" } else { "were" },
            unlisted.join("; "),
            if unlisted.len() == 1 { "it" } else { "them" },
        ));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

pub fn stores_held_out(
    layout: &crate::storage::Layout,
    stores: &crate::storage::stores::Roots,
    policy: crate::storage::perms::Policy,
) -> Vec<(crate::storage::stores::Store, String, String)> {
    use crate::storage::stores::Store;
    let mut held_out: Vec<(Store, String)> = Vec::new();
    let library = stores.get(Store::Prompts).join(crate::storage::prompts::FILE);
    let opened = match library == layout.prompts_db() {
        true => crate::storage::prompts::Library::open(layout, policy),
        false => crate::storage::prompts::Library::open_at(&library, policy),
    };
    if let Err(
        err @ (crate::storage::prompts::Error::SchemaTooNew { .. }
        | crate::storage::prompts::Error::Invalid(_)),
    ) = opened
    {
        held_out.push((Store::Prompts, err.to_string()));
    }
    if let Err(crate::storage::automations::Error::Invalid(why)) =
        crate::storage::automations::Automations::at(stores.get(Store::Automations), policy)
    {
        held_out.push((Store::Automations, why));
    }
    if let Err(crate::storage::schedule::Error::Invalid(why)) =
        crate::storage::schedule::Schedule::at(stores.get(Store::Schedule), policy)
    {
        held_out.push((Store::Schedule, why));
    }
    held_out
        .into_iter()
        .map(|(store, why)| {
            let sentence = format!("{why} The daemon started without {}, and it is refused until this is fixed; everything else is served. The manual says what to do under \"When a session record cannot be used\".", feature_of(store));
            (store, why, sentence)
        })
        .collect()
}

fn feature_of(store: crate::storage::stores::Store) -> &'static str {
    use crate::storage::stores::Store;
    match store {
        Store::Prompts => "the prompt library",
        Store::Automations => "automations",
        Store::Schedule => "the calendar and its reminders",
        Store::Notes => "notes",
    }
}

pub fn a_held_out_store_opens(
    layout: &crate::storage::Layout,
    stores: &crate::storage::stores::Roots,
    store: crate::storage::stores::Store,
    policy: crate::storage::perms::Policy,
) -> bool {
    use crate::storage::stores::Store;
    match store {
        Store::Prompts => {
            let kept_at = stores.get(Store::Prompts);
            crate::storage::prompts::Library::check_library_location(layout, kept_at).is_ok()
                && crate::storage::prompts::would_open(&kept_at.join(crate::storage::prompts::FILE))
        }
        Store::Automations => crate::storage::automations::Automations::at(stores.get(Store::Automations), policy).is_ok(),
        Store::Schedule => crate::storage::schedule::Schedule::at(stores.get(Store::Schedule), policy).is_ok(),
        Store::Notes => true,
    }
}

pub fn stores_that_do_not_read(roots: &crate::storage::stores::Roots) -> Vec<String> {
    stores_that_do_not_read_by_store(roots).into_iter().map(|(_, said)| said).collect()
}

pub fn stores_that_do_not_read_by_store(roots: &crate::storage::stores::Roots) -> Vec<(crate::storage::stores::Store, String)> {
    use crate::storage::stores::{Store, AUTOMATIONS_FILE, PROMPTS_FILE, SCHEDULE_FILE};
    [
        (Store::Prompts, PROMPTS_FILE, crate::storage::prompts::SCHEMA_VERSION, "Prompt library", "the prompt library"),
        (Store::Automations, AUTOMATIONS_FILE, crate::storage::automations::SCHEMA_VERSION, "Automation store", "automations"),
        (Store::Schedule, SCHEDULE_FILE, crate::storage::schedule::SCHEMA_VERSION, "Schedule store", "the calendar and its reminders"),
    ]
    .into_iter()
    .filter_map(|(store, file, reads, label, feature)| {
        let path = roots.get(store).join(file);
        match std::fs::symlink_metadata(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) => return Some((store, format!("{label} at {} cannot be examined ({err}), so the daemon cannot open {feature}.", path.display()))),
            Ok(_) => {}
        }
        let read = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|conn| {
                let writer = crate::storage::stores::recorded_schema_version(&conn)?;
                writer.map(|writer| crate::storage::stores::schema_min_reader(&conn, writer).map(|oldest| (writer, oldest))).transpose()
            });
        match read {
            Err(err) => Some((store, format!("{label} at {} cannot be read ({err}), so the daemon cannot open {feature}.", path.display()))),
            Ok(Some((found, oldest))) if oldest > reads => Some((store, format!(
                "{label} schema v{found} at {} is newer than this binary reads (v{reads}), so the daemon holds out {feature}; update Resolute to read it.",
                path.display()
            ))),
            Ok(_) => None,
        }
    })
    .collect()
}

pub fn what_this_binary_cannot_read(layout: &crate::storage::Layout) -> Option<String> {
    let unlisted = |err: std::io::Error| {
        format!(
            "{} cannot be read, so this binary cannot tell whether it can read every session \
             in it: {err}. The daemon did not start. Give the account the daemon runs as read \
             access to it.",
            layout.sessions().display()
        )
    };
    if let Err(err) = std::fs::read_dir(layout.sessions())
        && err.kind() != std::io::ErrorKind::NotFound
    {
        return Some(unlisted(err));
    }
    None
}

pub const SHUTTING_DOWN: &str = "Daemon shutting down. Try again in a moment.";

async fn refuse_while_draining(listener: &socket::Listener, registry: Option<registry::Registry>) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let refusal = protocol::encode(
        &protocol::ServerMessage::Error {
            message: SHUTTING_DOWN.to_string(),
        }
        .to_json(),
    );
    let mut refusals = accept::Refusals::on("the control socket while the daemon drains");
    loop {
        let stream = match listener.listener.accept().await {
            Ok((stream, _addr)) => {
                refusals.took_one();
                stream
            }
            Err(err) => {
                tokio::time::sleep(refusals.accept_failed(&err).0).await;
                continue;
            }
        };
        let registry = registry.clone();
        let refusal = refusal.clone();
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut first = String::new();
            let asked = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::io::BufReader::new(read.take(conn::MOST_BYTES_IN_A_MESSAGE as u64)).read_line(&mut first),
            )
            .await;
            let status = matches!(asked, Ok(Ok(_)))
                && matches!(protocol::ClientMessage::parse(&first), Ok(protocol::ClientMessage::DaemonStatus));
            let answer = match (status, registry) {
                (true, Some(registry)) => protocol::encode(
                    &protocol::ServerMessage::Reply {
                        data: registry.what_the_daemon_is_doing(),
                    }
                    .to_json(),
                ),
                _ => refusal,
            };
            let _ = write.write_all(answer.as_bytes()).await;
            let _ = write.shutdown().await;
        });
    }
}

fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(mode);
        let _ = std::fs::set_permissions(path, perms);
    }
}

fn peer_uid(stream: &tokio::net::UnixStream) -> Option<u32> {
    stream.peer_cred().ok().map(|cred| cred.uid())
}

fn own_uid() -> u32 {
    unsafe { libc::getuid() }
}

fn unix_signal(kind: SignalKind) -> tokio::signal::unix::Signal {
    match signal(kind) {
        Ok(s) => s,
        Err(_) => signal(SignalKind::user_defined2()).expect("signal handlers unavailable"),
    }
}

fn sessions_admitted(most: i64, total_memory_mb: i64, per_session_mb: i64) -> usize {
    let by_memory = total_memory_mb / per_session_mb.max(1);
    most.min(by_memory).max(1) as usize
}

pub fn sessions_that_fit_under(config: Option<&crate::config::Config>) -> usize {
    let int_or = |key: &str, default: i64| -> i64 {
        config
            .and_then(|config| config.get(key))
            .and_then(|e| e.node.as_integer())
            .unwrap_or(default)
    };
    sessions_admitted(
        int_or("daemon.max_concurrent_sessions", 10),
        int_or("daemon.total_memory_budget_mb", 4096),
        int_or("daemon.session_memory_budget_mb", 512),
    )
}

impl DaemonSettings {
    pub fn sessions_that_fit(&self) -> usize {
        sessions_admitted(
            self.max_concurrent_sessions,
            self.total_memory_budget_mb,
            self.session_memory_budget_mb,
        )
    }

    pub fn from_config(config: &crate::config::Config, home: &std::path::Path) -> Self {
        let int_or = |key: &str, default: i64| -> i64 {
            config
                .get(key)
                .and_then(|e| e.node.as_integer())
                .unwrap_or(default)
        };

        DaemonSettings {
            layout: crate::storage::Layout::at(home).as_configured(Some(config)),
            shutdown_grace_secs: int_or("daemon.shutdown_grace_secs", 30).max(0) as u64,
            max_concurrent_sessions: int_or("daemon.max_concurrent_sessions", 10),
            max_concurrent_tool_executions: int_or("daemon.max_concurrent_tool_executions", 20),
            session_memory_budget_mb: int_or("daemon.session_memory_budget_mb", 512),
            total_memory_budget_mb: int_or("daemon.total_memory_budget_mb", 4096),
            foreground: true,
            log_level: config
                .get("daemon.log_level")
                .and_then(|e| e.node.as_str())
                .and_then(log::Level::parse)
                .unwrap_or(log::Level::Info),
            log_lifecycle: crate::storage::logrotate::LogLifecycle::from_config(config),
            perms: crate::storage::perms::Policy::from_config(
                config.get("file_permissions").and_then(|e| e.node.as_str()),
            )
            .unwrap_or_default(),
            mcp: crate::mcp::provider::Settings::from_config(
                config,
                &crate::storage::Layout::at(home),
            ),
            stores: crate::storage::stores::Roots::resolve(
                &crate::storage::Layout::at(home),
                config,
            ),
            config: Some(config.clone()),
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_daemon_is_running_before_anything_that_starts_work_is_started() {
        let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/mod.rs")).unwrap();
        let body = &source[source.find("pub async fn run(&self)").expect("the daemon's run")..];
        let body = &body[..body.find("\n    }\n").expect("run ends")];
        let running = body.find("self.transition(LifecycleState::Running)").expect("run moves the daemon to Running");
        for starts in ["mcp.start()", "canaries::start(", "dashboard::start(", "cron::start(", "platforms::start("] {
            let at = body.find(starts).unwrap_or_else(|| panic!("the control failed: run no longer calls {starts}"));
            assert!(running < at, "{starts} is started before the daemon is Running, so work it starts in the daemon's first minute (a cron agent due then, an MCP or page request) is refused as shutting down");
        }
    }
    #[test]
    fn the_daemon_raises_its_open_file_limit_before_it_serves_anything() {
        let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/mod.rs")).unwrap();
        let body = &source[source.find("pub async fn run(&self)").expect("the daemon's run")..];
        let body = &body[..body.find("\n    }\n").expect("run ends")];
        let raised = body.find("if let Some(said) = crate::security::bridge::this_process_holds_its_hard_open_file_limit() { self.log.error(&said); }").expect("the daemon's run never raises its soft open-file limit, so it keeps the low soft limit it was started with and runs out of descriptors under load");
        let starting = body.find("self.log.write(\"starting\")").expect("the control failed: run no longer says it is starting");
        assert!(raised < starting, "the open-file limit is raised after the daemon starts work");
    }
    #[test]
    fn a_grace_the_service_unit_would_cut_short_is_said_at_start() {
        assert_eq!(super::unit_stop_timeout_secs(), Some(310), "the service unit's stop timeout was not read from the unit that ships");
        assert!(super::grace_outlasts_the_unit(30).is_none(), "the default grace was warned about");
        let said = super::grace_outlasts_the_unit(300).expect("a grace the unit cuts short was not warned about");
        assert!(said.contains("300s") && said.contains("310s") && said.contains("TimeoutStopSec=310"), "{said}");
    }


    #[test]
    fn asking_whether_a_held_out_prompt_library_opens_writes_nothing() {
        let root = crate::storage::scratch::root().join(format!("held-prompts-look-{}", crate::session::live::new_id()));
        let layout = crate::storage::Layout::at(&root);
        let roots = crate::storage::stores::Roots::under_home(&layout);
        let library = roots.get(crate::storage::stores::Store::Prompts).join(crate::storage::prompts::FILE);
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::write(&library, b"not a database").unwrap();
        let bad = super::a_held_out_store_opens(&layout, &roots, crate::storage::stores::Store::Prompts, crate::storage::perms::Policy::default());
        let kept = std::fs::read(&library).unwrap();
        std::fs::remove_file(&library).unwrap();
        let moved_away = super::a_held_out_store_opens(&layout, &roots, crate::storage::stores::Store::Prompts, crate::storage::perms::Policy::default());
        let made = library.exists();
        let _ = std::fs::remove_dir_all(&root);
        assert!(!bad, "the control failed: a library that is not a database was said to open");
        assert_eq!(kept, b"not a database", "asking whether a held-out library opens changed it");
        assert!(moved_away, "a library moved away was not said to open");
        assert!(!made, "asking whether a held-out library opens made a new library: a status call wrote a store");
    }

    #[test]
    fn the_daemon_starts_on_the_configuration_it_was_given_rather_than_reading_it_again() {
        let config = crate::config::from_str_for_test("[daemon]\nshutdown_grace_secs = 7\n");
        let settings = DaemonSettings::from_config(&config, std::path::Path::new("/nonexistent-home"));
        assert_eq!(
            settings.config.as_ref().and_then(|c| c.get("daemon.shutdown_grace_secs")).and_then(|e| e.node.as_integer()),
            Some(7),
            "the daemon was not handed the configuration it was built from"
        );
    }
    use super::*;

    #[test]
    fn the_memory_budget_can_hold_the_session_limit_down() {
        let mut settings = DaemonSettings::from_config(
            &crate::config::from_str_for_test(""),
            std::path::Path::new("/tmp/resolute-settings-probe"),
        );
        assert_eq!(settings.sessions_that_fit(), 8, "4096 / 512 holds ten sessions to eight");
        settings.total_memory_budget_mb = 100_000;
        assert_eq!(settings.sessions_that_fit(), 10);
        settings.total_memory_budget_mb = 100;
        assert_eq!(settings.sessions_that_fit(), 1, "a budget too small for one still admits one");
    }

    #[test]
    fn the_two_daemon_limits_are_accepted_and_read() {
        let config = crate::config::from_str_for_test(
            "[daemon]\nmax_concurrent_tool_executions = 3\ntotal_memory_budget_mb = 1024\n",
        );
        let settings = DaemonSettings::from_config(&config, std::path::Path::new("/tmp/p"));
        assert_eq!(settings.max_concurrent_tool_executions, 3);
        assert_eq!(settings.total_memory_budget_mb, 1024);
        assert_eq!(settings.sessions_that_fit(), 2);
    }
}
