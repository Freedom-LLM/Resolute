use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::storage::atomic;
use crate::storage::perms::{Class, Policy};

use super::subagent::{FailureReason, Report, SpawnParams};

pub type Connect =
    Arc<dyn Fn() -> Result<Box<dyn crate::gateway::BackendAdapter>, String> + Send + Sync>;

#[derive(Clone)]
pub struct Detached {
    pub connect: Connect,
    pub model_id: String,
    pub installed: Vec<crate::gateway::store::Entry>,
    pub config: Option<crate::config::Config>,
}

impl std::fmt::Debug for Detached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Detached")
            .field("model_id", &self.model_id)
            .finish_non_exhaustive()
    }
}

pub fn inbox(layout: &crate::storage::Layout, parent: &str) -> std::path::PathBuf {
    layout.session(parent).join("subagent_inbox")
}

fn slot(layout: &crate::storage::Layout, parent: &str, call_id: &str) -> std::path::PathBuf {
    let safe: String = call_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    inbox(layout, parent).join(format!("{safe}.json"))
}

#[allow(clippy::too_many_arguments)]
fn background_children() -> &'static std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> {
    static CHILDREN: std::sync::OnceLock<std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>> =
        std::sync::OnceLock::new();
    CHILDREN.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

pub fn background_children_still_working() -> usize {
    let mut held = background_children().lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|child| !child.is_finished());
    held.len()
}

pub fn let_background_children_finish() {
    let waiting: Vec<std::thread::JoinHandle<()>> =
        std::mem::take(&mut *background_children().lock().unwrap_or_else(|e| e.into_inner()));
    for child in waiting {
        let _ = child.join();
    }
    let (count, done) = children_working();
    let mut held = count.lock().unwrap_or_else(|e| e.into_inner());
    while *held > 0 {
        held = done.wait(held).unwrap_or_else(|e| e.into_inner());
    }
}

#[cfg(test)]
std::thread_local! { pub(crate) static REFUSED_START: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

pub(crate) fn start(
    layout: crate::storage::Layout,
    policy: Policy,
    parent_id: String,
    call_id: String,
    child_id: String,
    params: SpawnParams,
    detached: Detached,
    grants: super::turn::Grants,
    cwd: std::path::PathBuf,
    registration: Option<crate::daemon::registry::ChildRegistration>,
    agent_slot: Option<crate::agents::inflight::Running>,
) -> std::io::Result<()> {
    #[cfg(test)]
    if REFUSED_START.with(std::cell::Cell::get) { return Err(std::io::Error::other("detached start refused")); }
    let inbox_dir = inbox(&layout, &parent_id);
    std::fs::create_dir_all(&inbox_dir)?;

    let config = crate::config::held::held_now();
    keep_working(format!("subagent-{child_id}"), move || {
        let _agent_slot = agent_slot;
        let registration = registration;
        let _held_config = config.map(|(project, config)| {
            crate::config::held::hold_for_this_session(&project, config)
        });
        let _registry_scope = registration.as_ref().map(|registered| registered.enter());
        let _processes = crate::sandbox::kill::session_processes_scoped(&child_id);
        let report = run_headless(&layout, policy, &child_id, &params, &detached, grants, &cwd, registration.as_ref());
        if let Err(err) = deliver_or_say_why(&layout, policy, &parent_id, &call_id, &child_id, &report) {
            crate::daemon::log::fault(&layout, &format!("The subagent result could not be delivered: {err}. Inspect the child session log."));
        }
    })
}

fn children_working() -> &'static (std::sync::Mutex<usize>, std::sync::Condvar) {
    static WORKING: std::sync::OnceLock<(std::sync::Mutex<usize>, std::sync::Condvar)> = std::sync::OnceLock::new();
    WORKING.get_or_init(|| (std::sync::Mutex::new(0), std::sync::Condvar::new()))
}

struct Working;

impl Working {
    fn begins() -> Working {
        *children_working().0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Working
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        let (count, done) = children_working();
        let mut held = count.lock().unwrap_or_else(|e| e.into_inner());
        *held = held.saturating_sub(1);
        done.notify_all();
    }
}

fn keep_working(name: String, work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let working = Working::begins();
    let child = std::thread::Builder::new().name(name).spawn(move || {
        let _working = working;
        work();
    })?;
    let mut children = background_children().lock().unwrap_or_else(|e| e.into_inner());
    children.retain(|running| !running.is_finished());
    children.push(child);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_headless(
    layout: &crate::storage::Layout,
    policy: Policy,
    child_id: &str,
    params: &SpawnParams,
    detached: &Detached,
    mut grants: super::turn::Grants,
    cwd: &std::path::Path,
    registration: Option<&crate::daemon::registry::ChildRegistration>,
) -> Report {
    let threshold = detached
        .config
        .as_ref()
        .map(crate::events::log::threshold_from_config)
        .unwrap_or(4096);
    let mut child =
        match crate::session::live::LiveSession::resume(layout, policy, threshold, child_id) {
            Ok(child) => child,
            Err(err) => {
                return Report::failed(
                    child_id,
                    FailureReason::FatalError,
                    Some(format!("the child session could not be opened: {err}")),
                );
            }
        };
    let adapter = match (detached.connect)() {
        Ok(adapter) => adapter,
        Err(why) => return ended_before_it_ran(&mut child, why),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => return ended_before_it_ran(&mut child, format!("no runtime for the child: {err}")),
    };

    let control = registration.map(|registered| registered.session());
    if let Some(registered) = registration {
        registered.observe(&mut child);
        grants.route = registered.permission_route();
    }
    let adapter = ChildAdapter { inner: adapter, control: control.clone() };
    let mut screen = crate::cli::ui::screen::Screen::at(
        ChildIo { control: control.clone() },
        crate::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new()),
        crate::cli::ui::statusbar::Readouts::default(),
        crate::cli::ui::palette::Paint::Off,
        layout.root().to_path_buf(),
    );
    let mut budgets = match grants.budgets_now.take() {
        Some(held) => held.for_a_child(),
        None => detached
            .config
            .as_ref()
            .map(crate::tools::budget::Budgets::from_config)
            .unwrap_or_default(),
    };
    let mut context = super::spawn::a_childs_context_from_its_model(
        &mut child,
        &detached.installed,
        &detached.model_id,
        detached.config.as_ref(),
    );
    let prefix = match crate::cli::agent::child_prefix(
        layout,
        cwd,
        &detached.model_id,
        &detached.installed,
        params.mode.as_slice(),
        &grants.loaded_modes,
        grants.agent_tools.as_ref().map(|(agent, _)| agent.as_str()),
        crate::agents::origin::withholds_the_shared_memory(layout, child.id()),
    ) {
        Ok(prefix) => prefix,
        Err(why) => return ended_before_it_ran(&mut child, why),
    };

    let mut mcp = crate::mcp::stdio::Registry::default();
    mcp.cancel = control.as_ref().map(|session| session.cancellation());
    let mut hooks = detached
        .config
        .as_ref()
        .map(crate::hooks::runner::Runner::from_config)
        .unwrap_or_default();
    hooks.working_in(cwd);
    let skills: Vec<crate::skills::manifest::SkillManifest> = Vec::new();
    let redactor = crate::sandbox::redaction::from_config(detached.config.as_ref());
    child.set_redactor(redactor.clone());

    let mut unrecorded: Vec<String> = child
        .transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated)
        .err()
        .map(|why| super::spawn::refused_by_the_log(&child, "its start", &why))
        .into_iter()
        .collect();

    let deadline = params
        .timeout_sec
        .map(|secs| std::time::Instant::now() + std::time::Duration::from_secs(secs as u64));
    let connect = |id: &str| {
        match params.model {
            Some(_) => crate::cli::agent::connect_to_installed(id, detached.config.as_ref(), &detached.installed),
            None => crate::cli::agent::connect_to(id, detached.config.as_ref(), &detached.installed),
        }
            .map(|inner| Box::new(ChildAdapter { inner, control: control.clone() }) as Box<dyn crate::gateway::BackendAdapter>)
    };
    let loaded_modes = grants.loaded_modes.clone();
    let fallback = super::turn::FallbackChain::new(
        &crate::cli::agent::fallback_for(
            &detached.model_id,
            &detached.installed,
            detached.config.as_ref(),
        ),
        &grants.mode_fallback,
        &detached.installed,
        &connect,
    );
    let sampling = crate::cli::agent::mode_sampling(
        &loaded_modes,
        params.mode.as_slice(),
        crate::gateway::sampling::ModeOrigin::Chosen,
        &[],
        detached.config.as_ref(),
        &detached.installed,
        &detached.model_id,
    );
    let grandchildren = super::spawn::ModelContext {
        adapter: &adapter,
        model_id: &detached.model_id,
        runtime: &runtime,
        config: detached.config.as_ref(),
        installed: &detached.installed,
        detached: Some(detached.clone()),
    };
    let turn_cap = [
        grants.turn_cap,
        params.max_turns.map(|turns| turns as usize),
        crate::cli::agent::mode_turn_limit(&loaded_modes, params.mode.as_slice(), &[]),
    ]
    .into_iter()
    .flatten()
    .min();
    let ran = super::turn::run(
        &mut screen,
        &super::spawn::first_prompt(params),
        &adapter,
        &detached.model_id,
        &runtime,
        &mut child,
        &prefix,
        &mut budgets,
        cwd,
        &redactor,
        &mut grants,
        &mut mcp,
        &mut hooks,
        &skills,
        &mut context,
        &super::turn::TurnOptions {
            spawn: Some(&grandchildren),
            max_cycles: turn_cap,
            capped_by_parent: true,
            deadline,
            fallback: Some(&fallback),
            capabilities: detached
                .installed
                .iter()
                .find(|e| e.manifest.id == detached.model_id)
                .map(|e| &e.manifest),
            sampling,
            adapter: None,
            per_turn_budget: crate::cli::agent::mode_per_turn_budget(
                &loaded_modes,
                params.mode.as_slice(),
                &[],
            ),
            operator_skill: None,
            prompt_from_the_operator: false,
            prompt_from_the_paired_owner: None,
        },
    );

    let text = super::spawn::last_model_text(&child);
    let outcome = if let Err(err) = ran {
        Some((FailureReason::FatalError, err.to_string()))
    } else {
        super::spawn::why_the_child_did_not_answer(&child, params, deadline, false)
    };

    let outcome = if control.as_ref().is_some_and(|session| session.stopped()) {
        Some((FailureReason::Killed, "The child was stopped by its operator.".to_string()))
    } else {
        outcome
    };
    let (state, recorded_as, said, report) = match outcome {
        None => (
            crate::session::state::State::Completed,
            crate::session::state::Reason::TaskComplete,
            crate::session::state::Reason::TaskComplete.as_str(),
            Report::completed(child_id, text.unwrap_or_default()),
        ),
        Some((reason, detail)) => (
            match reason {
                FailureReason::Killed => crate::session::state::State::Killed,
                _ => crate::session::state::State::Failed,
            },
            reason.recorded_as(),
            reason.as_str(),
            Report::failed(child_id, reason, text.or(Some(detail))),
        ),
    };
    if let Some(reason) = control.as_ref().filter(|session| session.stopped()).and_then(|session| session.the_kill_reason()) {
        child.killed_because(&reason);
    }
    if let Err(why) = child.end_saying(state, recorded_as, said) {
        unrecorded.push(super::spawn::refused_by_the_log(&child, "its ending", &why));
    }
    let mut report = report.noting(unrecorded);
    report.operator_notices = child.events().iter()
        .filter(|event| event.event_type == "call_notice" && event.payload.get("kind").and_then(Value::as_str) == Some("refusal"))
        .filter_map(|event| event.payload.get("message").and_then(Value::as_str).map(str::to_string))
        .collect();
    report
}

fn ended_before_it_ran(child: &mut crate::session::live::LiveSession, why: String) -> Report {
    let unrecorded = super::spawn::end_failed(child, &why);
    Report::failed(child.id(), FailureReason::FatalError, Some(why)).noting(unrecorded)
}

pub fn deliver(
    layout: &crate::storage::Layout,
    policy: Policy,
    parent_id: &str,
    call_id: &str,
    child_id: &str,
    report: &Report,
) -> std::io::Result<()> {
    let mut result = report.to_result_payload();
    result.insert("child_session_id".into(), Value::from(child_id));
    let body = json!({
        "call_id": call_id,
        "child_session": child_id,
        "success": report.succeeded(),
        "subagent_result": Value::Object(result),
    });
    let path = slot(layout, parent_id, call_id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let (redactor, _) = crate::session::copies::session_text_policy(layout, parent_id).map_err(std::io::Error::other)?;
    let body = crate::session::copies::redact_copy_value(&redactor, &body);
    atomic::write_replace(
        &path,
        serde_json::to_vec(&body)?.as_slice(),
        policy,
        Class::Data,
    )
}

fn deliver_or_say_why(
    layout: &crate::storage::Layout,
    policy: Policy,
    parent_id: &str,
    call_id: &str,
    child_id: &str,
    report: &Report,
) -> std::io::Result<()> {
    let Err(err) = deliver(layout, policy, parent_id, call_id, child_id, report) else {
        return Ok(());
    };
    let said = format!(
        "Sub-agent {child_id} finished, but its report could not be delivered ({err}), so \
         what it found is only in its own session log."
    );
    let mut result = Report::failed(child_id, FailureReason::FatalError, Some(said)).to_result_payload();
    result.insert("child_session_id".into(), Value::from(child_id));
    let body = json!({
        "call_id": call_id,
        "child_session": child_id,
        "success": false,
        "subagent_result": Value::Object(result),
    });
    atomic::write_replace(
        &slot(layout, parent_id, call_id),
        serde_json::to_vec(&body)?.as_slice(),
        policy,
        Class::Data,
    )
    .map_err(|second| std::io::Error::other(format!("{err}; and saying so failed too: {second}")))
}

pub struct Delivered {
    pub call_id: String,
    pub child_session: String,
    pub success: bool,
    pub result: Map<String, Value>,
    inbox_file: std::path::PathBuf,
}

impl Delivered {
    pub fn taken(&self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.inbox_file) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub fn report_file(&self) -> &std::path::Path {
        &self.inbox_file
    }
}

#[derive(Default)]
pub struct Drained {
    pub delivered: Vec<Delivered>,
    pub faults: Vec<String>,
}

pub const SET_ASIDE: &str = "unreadable";

fn keep_undeliverable_report(path: &std::path::Path, why: &str) -> String {
    let aside = path.with_extension(format!("json.{SET_ASIDE}"));
    match std::fs::rename(path, &aside) {
        Ok(()) => format!(
            "A background sub-agent's report at {} {why}, so it was not delivered. It is \
             kept at {} for you to read.",
            path.display(),
            aside.display()
        ),
        Err(err) => format!(
            "A background sub-agent's report at {} {why}, so it was not delivered, and \
             it could not be set aside ({err}); it is reported again next turn.",
            path.display()
        ),
    }
}

pub fn drain(layout: &crate::storage::Layout, parent_id: &str) -> Drained {
    let dir = inbox(layout, parent_id);
    let mut drained = Drained::default();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return drained,
        Err(err) => {
            drained.faults.push(format!(
                "{} cannot be listed ({err}), so no background sub-agent's report was \
                 taken this turn. It is tried again next turn.",
                dir.display()
            ));
            return drained;
        }
    };
    let mut out = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) => text,
            Err(err) => {
                drained.faults.push(format!(
                    "A background sub-agent's report at {} cannot be read ({err}). It is \
                     left where it is and tried again next turn.",
                    path.display()
                ));
                continue;
            }
        };
        let Ok(body) = serde_json::from_str::<Value>(&text) else {
            drained.faults.push(keep_undeliverable_report(&path, "is not JSON"));
            continue;
        };
        let Some(call_id) = body.get("call_id").and_then(Value::as_str) else {
            drained
                .faults
                .push(keep_undeliverable_report(&path, "names no call it answers"));
            continue;
        };
        out.push(Delivered {
            call_id: call_id.to_string(),
            child_session: body
                .get("child_session")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            success: body
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            result: body
                .get("subagent_result")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            inbox_file: path,
        });
    }
    out.sort_by(|a, b| a.call_id.cmp(&b.call_id));
    drained.delivered = out;
    drained.faults.sort();
    drained
}

pub(crate) struct ChildIo {
    pub(crate) control: Option<Arc<crate::daemon::registry::Session>>,
}

impl crate::cli::ui::screen::Io for ChildIo {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> { Ok(0) }
    fn write(&mut self, _bytes: &[u8]) -> std::io::Result<()> {
        if self.control.as_ref().is_some_and(|session| session.stopped()) {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "the child was stopped"));
        }
        Ok(())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    fn size(&self) -> crate::cli::ui::term::Size { crate::cli::ui::term::Size { width: 80, height: 24 } }
    fn poll(&mut self, _timeout_ms: u64) -> bool { false }
    fn tty(&self) -> crate::cli::ui::term::Tty { crate::cli::ui::term::Tty::Piped }
    fn has_operator(&self) -> bool { false }
    fn take_revocations(&mut self) -> Vec<crate::cli::ui::screen::Revocation> {
        self.control.as_ref().map(|session| session.child_revocations()).unwrap_or_default()
    }
}

pub(crate) struct ChildAdapter<A> {
    pub(crate) inner: A,
    pub(crate) control: Option<Arc<crate::daemon::registry::Session>>,
}

struct ChildStream<'a> {
    inner: crate::gateway::BoxStream<'a, Result<crate::gateway::StreamChunk, crate::gateway::AdapterError>>,
    control: Option<Arc<crate::daemon::registry::Session>>,
    tick: std::pin::Pin<Box<tokio::time::Sleep>>,
    ended: bool,
}

impl tokio_stream::Stream for ChildStream<'_> {
    type Item = Result<crate::gateway::StreamChunk, crate::gateway::AdapterError>;
    fn poll_next(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        use std::future::Future;
        if self.ended { return std::task::Poll::Ready(None); }
        if self.control.as_ref().is_some_and(|session| session.stopped()) {
            self.ended = true;
            return std::task::Poll::Ready(None);
        }
        if self.tick.as_mut().poll(cx).is_ready() {
            self.tick.as_mut().reset(tokio::time::Instant::now() + std::time::Duration::from_millis(20));
            let _ = self.tick.as_mut().poll(cx);
        }
        self.inner.as_mut().poll_next(cx)
    }
}

impl<A> crate::gateway::BackendAdapter for ChildAdapter<A>
where A: std::ops::Deref + Send + Sync, A::Target: crate::gateway::BackendAdapter {
    fn id(&self) -> &str { self.inner.id() }
    fn endpoint(&self) -> crate::gateway::EndpointIdentity { self.inner.endpoint() }
    fn complete(&self, request: crate::gateway::CompletionRequest) -> crate::gateway::BoxStream<'_, Result<crate::gateway::StreamChunk, crate::gateway::AdapterError>> {
        Box::pin(ChildStream { inner: self.inner.complete(request), control: self.control.clone(), tick: Box::pin(tokio::time::sleep(std::time::Duration::from_millis(20))), ended: false })
    }
    fn list_models(&self) -> crate::gateway::BoxFuture<'_, Result<Vec<crate::gateway::ModelInfo>, crate::gateway::AdapterError>> { self.inner.list_models() }
    fn health_check(&self) -> crate::gateway::BoxFuture<'_, Result<bool, crate::gateway::AdapterError>> { self.inner.health_check() }
    fn capabilities(&self) -> crate::gateway::AdapterCapabilities { self.inner.capabilities() }
}

pub struct Headless;

impl crate::cli::ui::screen::Io for Headless {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }

    fn write(&mut self, _bytes: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    fn size(&self) -> crate::cli::ui::term::Size {
        crate::cli::ui::term::Size {
            width: 80,
            height: 24,
        }
    }

    fn poll(&mut self, _timeout_ms: u64) -> bool {
        false
    }

    fn tty(&self) -> crate::cli::ui::term::Tty {
        crate::cli::ui::term::Tty::Piped
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn detached_child_report_records_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"call_id":"call","child_session":"s_child","success":true,"subagent_result":{"content":"kept"}}"#, |fixture, fifo| {
            let home = fixture.parent().unwrap().join("report-home");
            let layout = crate::storage::Layout::at(&home);
            let target = super::inbox(&layout, "s_parent").join("result.json");
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::rename(fixture, &target).unwrap();
            let drained = super::drain(&layout, "s_parent");
            assert_eq!(drained.delivered.len(), usize::from(!fifo));
            assert_eq!(drained.faults.len(), usize::from(fifo));
            if fifo {
                let why = &drained.faults[0];
                assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
            }
            std::fs::rename(&target, fixture).unwrap();
            std::fs::remove_dir_all(home).unwrap();
        });
    }

    #[test]
    fn a_background_child_another_thread_joined_first_is_still_waited_for() {
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let marked = std::sync::Arc::clone(&finished);
        super::keep_working("waited-for".into(), move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            marked.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .unwrap();
        let elsewhere = std::thread::spawn(super::let_background_children_finish);
        std::thread::sleep(std::time::Duration::from_millis(50));
        super::let_background_children_finish();
        assert!(
            finished.load(std::sync::atomic::Ordering::SeqCst),
            "waiting for the background children returned while one was still working, because another thread had taken its handle first"
        );
        elsewhere.join().unwrap();
    }

    use super::*;

    fn rig(tag: &str) -> (std::path::PathBuf, crate::storage::Layout) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-detached-{}-{:?}-{tag}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.session("s_parent")).unwrap();
        let meta = serde_json::json!({"session_id":"s_parent", "state":"created", "project_path":root, "model_id":"test/model", "last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta("s_parent"), meta.to_string()).unwrap();
        (root, layout)
    }

    #[test]
    fn a_child_that_cannot_reach_its_model_ends_its_own_log() {
        let (root, layout) = rig("no-model");
        let parent = crate::session::live::LiveSession::start(&layout, Policy::default(), 4096, "/proj", "test/model", Map::new(), None, None, None, None).unwrap();
        let params = SpawnParams::new("look around");
        let child = crate::session::live::LiveSession::start_child(
            &layout,
            Policy::default(),
            4096,
            "/proj",
            "test/model",
            parent.id(),
            &params,
            Map::new(),
            None,
        )
        .expect("the child session");
        let child_id = child.id().to_string();
        drop(child);
        let detached = Detached {
            connect: Arc::new(|| Err("the provider refused the key".to_string())),
            model_id: "test/model".into(),
            installed: Vec::new(),
            config: None,
        };
        let report = run_headless(
            &layout,
            Policy::default(),
            &child_id,
            &params,
            &detached,
            super::super::turn::Grants::default(),
            &root,
            None,
        );
        assert!(!report.succeeded(), "a child that never reached its model reported success");
        let meta = crate::session::Meta::read(&layout, &child_id).expect("the child's meta");
        assert_eq!(
            meta.state,
            crate::session::state::State::Failed,
            "a child that never reached its model left its log without an ending"
        );
        let log = std::fs::read_to_string(layout.session(&child_id).join("events.jsonl")).expect("the child's log");
        assert!(
            log.contains("\"session_end\"") && log.contains("the provider refused the key"),
            "the child's log does not say how it ended:\n{log}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_report_that_cannot_be_delivered_leaves_the_parent_a_report_saying_so() {
        let (root, layout) = rig("undeliverable");
        std::fs::create_dir_all(inbox(&layout, "s_parent")).unwrap();
        std::fs::write(root.join("config.toml"), "this is = = not toml\n").unwrap();
        assert!(
            deliver(&layout, Policy::default(), "s_parent", "call_1", "s_child", &Report::completed("s_child", "found it")).is_err(),
            "the fixture's configuration did not break delivery, so nothing here was measured"
        );

        deliver_or_say_why(
            &layout,
            Policy::default(),
            "s_parent",
            "call_1",
            "s_child",
            &Report::completed("s_child", "found it"),
        )
        .expect("the parent was left nothing");
        let drained = drain(&layout, "s_parent").delivered;
        assert_eq!(drained.len(), 1, "the parent's inbox holds no report of the child");
        let said = drained[0].result.values().map(Value::to_string).collect::<String>();
        assert!(!drained[0].success && drained[0].child_session == "s_child", "{said}");
        assert!(said.contains("could not be delivered"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_report_waits_in_the_parents_inbox_and_is_taken_exactly_once() {
        let (root, layout) = rig("inbox");
        std::fs::create_dir_all(layout.session("s_parent")).unwrap();

        deliver(
            &layout,
            Policy::default(),
            "s_parent",
            "call_1",
            "s_child",
            &Report::completed("s_child", "the child's findings"),
        )
        .expect("the report is delivered");

        let first = drain(&layout, "s_parent").delivered;
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].call_id, "call_1");
        assert_eq!(first[0].child_session, "s_child");
        assert!(first[0].success);
        assert_eq!(
            first[0].result["report"],
            json!("the child's findings"),
            "the REPORT itself travels: {:?}",
            first[0].result
        );

        assert_eq!(
            drain(&layout, "s_parent").delivered.len(),
            1,
            "a report read and not yet recorded by its parent was gone, so a parent \
             whose log refused it has lost it"
        );
        first[0].taken().expect("the report file is removed");
        assert!(drain(&layout, "s_parent").delivered.is_empty(), "taken once");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_children_finishing_together_do_not_overwrite_each_other() {
        let (root, layout) = rig("two");
        std::fs::create_dir_all(layout.session("s_parent")).unwrap();

        deliver(
            &layout,
            Policy::default(),
            "s_parent",
            "call_a",
            "s_one",
            &Report::completed("s_one", "first"),
        )
        .expect("the report is delivered");
        deliver(
            &layout,
            Policy::default(),
            "s_parent",
            "call_b",
            "s_two",
            &Report::completed("s_two", "second"),
        )
        .expect("the report is delivered");

        let delivered = drain(&layout, "s_parent").delivered;
        assert_eq!(delivered.len(), 2);
        assert_eq!(delivered[0].call_id, "call_a", "stable order");
        assert_eq!(delivered[1].call_id, "call_b");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_child_delivers_its_reason_rather_than_nothing() {
        let (root, layout) = rig("failed");
        std::fs::create_dir_all(layout.session("s_parent")).unwrap();

        deliver(
            &layout,
            Policy::default(),
            "s_parent",
            "call_1",
            "s_child",
            &Report::failed(
                "s_child",
                FailureReason::Timeout,
                Some("got half way".to_string()),
            ),
        )
        .expect("the report is delivered");

        let delivered = drain(&layout, "s_parent").delivered;
        assert!(!delivered[0].success);
        assert_eq!(delivered[0].result["failure_reason"], json!("timeout"));
        assert_eq!(
            delivered[0].result["report"],
            json!("got half way"),
            "the partial REPORT survives, as it must"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_report_that_does_not_parse_is_set_aside_and_named_not_deleted() {
        let (root, layout) = rig("garbled");
        let dir = inbox(&layout, "s_parent");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("call_1.json"), "{ not json").unwrap();
        std::fs::write(dir.join("call_2.json"), "{\"success\": true}").unwrap();

        let drained = drain(&layout, "s_parent");
        assert!(drained.delivered.is_empty());
        assert_eq!(drained.faults.len(), 2, "{:?}", drained.faults);
        assert!(drained.faults.iter().any(|f| f.contains("is not JSON")), "{:?}", drained.faults);
        assert!(
            drained.faults.iter().any(|f| f.contains("names no call it answers")),
            "{:?}",
            drained.faults
        );
        for call in ["call_1", "call_2"] {
            let kept = dir.join(format!("{call}.json.{SET_ASIDE}"));
            assert!(kept.is_file(), "{} was not kept", kept.display());
        }
        let again = drain(&layout, "s_parent");
        assert!(again.faults.is_empty(), "a set-aside report is reported every turn: {:?}", again.faults);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_call_id_cannot_walk_out_of_the_inbox() {
        let (root, layout) = rig("escape");
        let path = slot(&layout, "s_parent", "../../etc/passwd");
        assert!(
            path.starts_with(inbox(&layout, "s_parent")),
            "{}",
            path.display()
        );
        assert!(!path.to_string_lossy().contains(".."));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_headless_terminal_reads_nothing_and_has_a_usable_width() {
        use crate::cli::ui::screen::Io;
        let mut io = Headless;
        let mut buf = [0u8; 8];
        assert_eq!(
            io.read(&mut buf).unwrap(),
            0,
            "end of input, so a prompt denies"
        );
        assert!(!io.poll(50));
        assert!(io.size().width > 0, "the renderer divides by this");
    }
}
