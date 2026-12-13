use serde_json::{Map, Value, json};

use crate::storage::Layout;
use crate::storage::perms::Policy;

use super::state::{self, ACTIVE, COMPLETE, Canary, KILLED};
use super::{
    AlertSpec, CompletionSpec, CreateVerdict, Declaration, MIN_INTERVAL_SEC, PER_AGENT_LIMIT,
    PER_DAEMON_LIMIT, sample,
};

pub type Events = Vec<(String, Map<String, Value>)>;

#[derive(Debug)]
pub struct Ran {
    pub result: Map<String, Value>,
    pub events: Events,
}

impl Ran {
    fn plain(result: Map<String, Value>) -> Ran {
        Ran {
            result,
            events: Vec::new(),
        }
    }
}

pub fn preflight(args: &Value) -> Result<(), String> {
    let Some(action) = args.get("action").and_then(Value::as_str) else {
        return Err("Canary: `action` is required".to_string());
    };
    let needed = crate::tools::schema::required_action_args("Canary", action).ok_or_else(|| format!("Canary: `{action}` is not an action. Use {}.", super::ACTIONS.join(", ")))?;
    let missing: Vec<&str> = needed
        .iter()
        .copied()
        .filter(|name| match *name {
            "interval_sec" => args.get("interval_sec").and_then(Value::as_i64).is_none(),
            other => args
                .get(other)
                .and_then(Value::as_str)
                .is_none_or(|v| v.trim().is_empty()),
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Canary: action `{action}` requires {}.",
        missing.join(", ")
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Operator,
    Agent,
    Model,
}

impl By {
    pub fn as_str(self) -> &'static str {
        match self {
            By::Operator => "operator",
            By::Agent => "agent",
            By::Model => "model",
        }
    }

    pub fn in_a_session(agent: Option<&str>) -> By {
        match agent {
            Some(_) => By::Agent,
            None => By::Model,
        }
    }
}

#[derive(Clone, Copy)]
struct Scope<'a> {
    session: &'a str,
    agent: Option<&'a str>,
    by: By,
    refused: &'a std::cell::Cell<bool>,
}

impl Scope<'_> {
    fn the_canaries_it_works(&self, layout: &Layout) -> Vec<Canary> {
        if self.by == By::Operator {
            return state::for_agent(layout, self.agent);
        }
        state::all(layout)
            .into_iter()
            .filter(|canary| self.works_for(layout, &canary.session))
            .collect()
    }

    fn works_for(&self, layout: &Layout, session: &str) -> bool {
        session == self.session || started_by(layout, session, self.session)
    }

    fn named(&self, layout: &Layout, name: &str) -> Option<Canary> {
        let yours = self.the_canaries_it_works(layout);
        yours.iter()
            .find(|c| c.id == name)
            .or_else(|| yours.iter().find(|c| c.name == name && c.active()))
            .or_else(|| yours.iter().find(|c| c.name == name))
            .cloned()
    }

    fn counts(&self, layout: &Layout, canary: &Canary) -> bool {
        canary.active() && self.works_for(layout, &canary.session)
    }
}

fn started_by(layout: &Layout, child: &str, parent: &str) -> bool {
    crate::session::Meta::read(layout, child).and_then(|meta| meta.parent_session).as_deref() == Some(parent)
}

fn interval(asked: i64) -> Result<u32, String> {
    u32::try_from(asked.max(0)).map_err(|_| {
        format!(
            "Canary: `interval_sec` is {asked}, and it must be a whole number of seconds no \
             larger than {}.",
            u32::MAX
        )
    })
}

pub fn run(
    layout: &Layout,
    policy: Policy,
    session_id: &str,
    agent: Option<&str>,
    by: By,
    args: &Map<String, Value>,
) -> Result<Ran, String> {
    run_marked(layout, policy, session_id, agent, by, args, &std::cell::Cell::new(false))
}

fn run_marked(
    layout: &Layout,
    policy: Policy,
    session_id: &str,
    agent: Option<&str>,
    by: By,
    args: &Map<String, Value>,
    refused: &std::cell::Cell<bool>,
) -> Result<Ran, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Canary: `action` is required")?;

    let scope = Scope { session: session_id, agent, by, refused };
    match action {
        "create" => create(layout, policy, scope, args),
        "list" => list(layout, scope),
        "poll" => poll(layout, policy, scope, args),
        "kill" => kill(layout, policy, scope, args),
        "update" => update(layout, policy, scope, args),
        "clear" => clear(layout, policy, scope, args),
        other => Err(format!(
            "Canary: `{other}` is not an action. Use {}.",
            super::ACTIONS.join(", ")
        )),
    }
}

fn readable_target(layout: &Layout, session_id: &str, target: &str) -> Result<String, String> {
    let Some(project) = crate::session::Meta::read(layout, session_id).map(|meta| meta.project_path) else {
        return Err(format!(
            "Canary: session {session_id} has no recorded project, so `{target}` cannot be \
             resolved to a path this session may read."
        ));
    };
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match crate::tools::paths::normalize(target, std::path::Path::new(&project), home.as_deref()) {
        Ok(inside) => inside.to_str().map(str::to_string).ok_or_else(|| {
            format!(
                "Canary: `{}` is not valid UTF-8, so it cannot be passed on as the path that was checked. Rename it to UTF-8, or work on it yourself.",
                inside.display()
            )
        }),
        Err(crate::tools::paths::PathError::Escape { resolved, .. })
            if crate::sandbox::policy::declared_as_scratch(std::path::Path::new(&resolved)) => {
                Err(crate::storage::obstacle::refuse("Canary: outside-project scratch is refused because this reader uses the host view, not Bash's private /tmp. Put the log in the project and create its canary there; the operator can choose the project location.".to_string()))
            }
        Err(crate::tools::paths::PathError::Escape { resolved, .. }) => Err(crate::storage::obstacle::refuse(format!(
            "Canary: refusing to watch `{target}`. It resolves to {resolved}, outside this \
             project, and a canary reads its target on every tick for as long as it lives, \
             long after this call was approved. Watch a path inside the project."
        ))),
        Err(other) => {
            if matches!(other, crate::tools::paths::PathError::UnresolvedLink { .. }) { crate::storage::obstacle::refuse(()); }
            Err(format!("Canary: refusing to watch `{target}`: {other}"))
        },
    }
}

const HOST_READING_UNKNOWN: &str = "UNKNOWN: this host does not expose this reading to Resolute, so a rule on it never fires";

fn create(
    layout: &Layout,
    policy: Policy,
    scope: Scope<'_>,
    args: &Map<String, Value>,
) -> Result<Ran, String> {
    let (session_id, agent) = (scope.session, scope.agent);
    let name = text(args, "name")?;
    let target_type = text(args, "target_type")?;
    let target = text(args, "target")?;
    let interval_sec = interval(
        args.get("interval_sec")
            .and_then(Value::as_i64)
            .ok_or("Canary: `interval_sec` is required for create")?,
    )?;
    let metrics = strings(args, "metrics");
    let alert_conditions = strings(args, "alert_conditions");
    let completion_criteria = strings(args, "completion_criteria");
    let extract_pattern = args
        .get("extract_pattern")
        .and_then(Value::as_str)
        .filter(|p| !p.trim().is_empty())
        .map(str::to_string);
    let report_to = args
        .get("report_to")
        .and_then(Value::as_str)
        .unwrap_or(super::REPORT_TO_DEFAULT)
        .to_string();
    only_its_session_reads(&report_to, "Nothing was created.")?;

    if let Some(pattern) = &extract_pattern {
        regex::Regex::new(pattern)
            .map_err(|err| format!("Canary: `extract_pattern` is not a valid regex: {err}"))?;
    }

    let _creating = state::lock_canary_creation(layout).map_err(|why| format!("Canary: {why} Nothing was created."))?;
    if scope.named(layout, &name).is_some_and(|c| c.active()) {
        return Err(format!(
            "Canary: `{name}` is already an active canary. Kill it first, or choose \
             another name."
        ));
    }

    let existing = state::all(layout);
    let (reserved_for_agent, reserved_for_daemon) = {
        let held = reserved().lock().unwrap_or_else(|e| e.into_inner());
        let others: Vec<&Place> = held.iter().filter(|place| place.taken_on != std::thread::current().id()).collect();
        (others.iter().filter(|place| scope.works_for(layout, &place.session)).count(), others.len())
    };
    let watched = |id: &str| (target_type == "job" && id == target) || existing.iter().any(|c| c.active() && c.target_type == "job" && c.target == id);
    let active_for_agent = (existing.iter().filter(|c| scope.counts(layout, c)).count()
        + reserved_for_agent
        + crate::tools::jobs::unwatched_background(Some(scope.session), watched)) as u32;
    let active_for_daemon = (existing.iter().filter(|c| c.active()).count()
        + reserved_for_daemon
        + crate::tools::jobs::unwatched_background(None, watched)) as u32;

    let declaration = Declaration {
        interval_sec,
        metrics: metrics.clone(),
        alert_conditions: alert_conditions.clone(),
        completion_criteria: completion_criteria.clone(),
        target_type: target_type.clone(),
        extract_pattern: extract_pattern.clone(),
    };
    let verdict = super::check_create(
        &declaration,
        active_for_agent,
        active_for_daemon,
        PER_AGENT_LIMIT,
        PER_DAEMON_LIMIT,
        MIN_INTERVAL_SEC,
    );
    if !verdict.accepted() {
        if matches!(verdict, CreateVerdict::TooManyForAgent { .. } | CreateVerdict::TooManyForDaemon { .. }) { scope.refused.set(true); }
        return Err(format!("Canary: {verdict}"));
    }

    let alerts = alert_conditions
        .iter()
        .map(|raw| AlertSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()?;
    let completion = completion_criteria
        .iter()
        .map(|raw| CompletionSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()?;

    let target = match target_type.as_str() {
        "file" | "directory" => readable_target(layout, session_id, &target)?,
        "process" => a_running_process(scope, &target)?,
        "job" => a_running_job_of(session_id, &target)?,
        _ => target,
    };
    let granted_target = matches!(target_type.as_str(), "file" | "directory").then(|| target.clone());

    let now = sample::now_unix();
    let canary = Canary {
        id: new_id(),
        name: name.clone(),
        agent: agent.map(str::to_string),
        session: session_id.to_string(),
        project: crate::session::Meta::read(layout, session_id).map(|meta| meta.project_path),
        target_type,
        target,
        granted_target,
        interval_sec,
        metrics,
        extract_pattern,
        alerts,
        completion,
        report_to,
        status: ACTIVE.to_string(),
        created_at: crate::events::clock::now_iso8601(),
        created_unix: now,
        last_check: None,
        checks: 0,
        reports: 0,
        cursor: state::Cursor::default(),
        final_metrics: Map::new(),
        completed_by: None,
        killed_by: None,
        reason: None,
        pending: Vec::new(),
    };
    state::save(layout, policy, &canary).map_err(|err| format!("Canary: cannot save: {err}"))?;

    let mut result = Map::new();
    result.insert("canary_id".into(), canary.id.clone().into());
    result.insert("status".into(), canary.status.clone().into());
    if let CreateVerdict::OkWithWarning(warning) = verdict {
        result.insert("warning".into(), warning.into());
    }
    let watched: Vec<&str> = canary.alerts.iter().filter_map(|spec| super::host::MEASUREMENTS.iter().find(|(_, rule)| spec.name() == *rule).map(|(metric, _)| *metric)).collect();
    if !watched.is_empty() {
        let read = super::host::read(std::path::Path::new("/"), layout.root());
        let readings: Map<String, Value> = watched.into_iter().map(|metric| (metric.to_string(), match read.get(metric) {
            Some(value) if !value.is_null() => value.clone(),
            _ => json!(HOST_READING_UNKNOWN),
        })).collect();
        result.insert("host_readings_now".into(), Value::Object(readings));
    }
    if !matches!(
        crate::daemon::socket::what_is_at_the_path(&layout.socket()),
        crate::daemon::socket::WhatIsAtThePath::ADaemonThatIsServing
    ) {
        result.insert("sampling".into(), NOTHING_SAMPLES_IT.into());
    }
    Ok(Ran::plain(result))
}

const NOTHING_SAMPLES_IT: &str = "Saved as active, but no daemon is running for this home, and only \
the daemon samples a canary: nothing is checked, alerted on or completed until one starts \
(`resolute daemon start`).";

fn only_its_session_reads(report_to: &str, nothing_done: &str) -> Result<(), String> {
    if super::REPORT_TO.contains(&report_to) {
        return Ok(());
    }
    Err(format!(
        "Canary: `report_to` can only be `session`, not `{report_to}`. This build hands a \
         canary's reports, alerts and completion to the session that created it, when that \
         session next runs, and to nothing else. {nothing_done}"
    ))
}

fn a_running_process(scope: Scope<'_>, target: &str) -> Result<String, String> {
    let Ok(pid) = target.trim().parse::<u32>() else {
        return Err(format!(
            "Canary: a process target is a process id, and `{target}` is not one. Find the id \
             with `pgrep` and give the number."
        ));
    };
    if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
        return Err(format!(
            "Canary: no process {pid} is running, so there is nothing to watch. A canary on it \
             would report at once that it had exited."
        ));
    }
    if scope.by != By::Operator && !crate::sandbox::kill::a_process_of(scope.session, pid) {
        return Err(format!(
            "Canary: process {pid} is not one this session started, and a canary watches only this \
             session's own work. Watch a background job of this session instead: `target_type` `job` \
             with the job's id, which Process `list` shows. The manual explains what a canary may \
             watch under \"Reporting and canaries\"."
        ));
    }
    Ok(pid.to_string())
}

fn a_running_job_of(session_id: &str, target: &str) -> Result<String, String> {
    let target = target.trim();
    if !crate::tools::jobs::job_owned_by(target, session_id) {
        return Err(format!(
            "Canary: no background job of this session has the id `{target}`. A job target is the \
             id a background job was given, such as a `background_session_id`; Process `list` shows them."
        ));
    }
    if !crate::tools::jobs::running_now(target).is_some_and(|now| now.alive) {
        return Err(format!("Canary: job `{target}` has already ended, so there is nothing to watch."));
    }
    Ok(target.to_string())
}

fn the_only_watch_on_a_running_job(layout: &Layout, canary: &Canary) -> bool {
    canary.target_type == "job"
        && canary.active()
        && crate::tools::jobs::running_now(&canary.target).is_some_and(|now| now.alive)
        && !state::all(layout)
            .iter()
            .any(|other| other.id != canary.id && other.active() && other.target_type == "job" && other.target == canary.target)
}

fn a_running_job_keeps_its_watch(name: &str, canary: &Canary, what: &str) -> String {
    let ends = match crate::tools::jobs::a_call_that_ends_with_its_answer(&canary.target) {
        true => "The watch ends when the MCP server answers the call; nothing stops the call before then.",
        false => "To end the watch, stop the job with Process `kill`.",
    };
    format!(
        "Canary: `{name}` is the only canary on job `{}`, which is still running, so it cannot be \
         {what} while the job runs. {ends} To change its rules, call Process with action `canary`, \
         the job's id and the new rules: they replace these in the same call. The manual explains \
         how under \"When a canary cannot be created or changed\".",
        canary.target
    )
}

pub fn run_in_a_session_marked(
    layout: &Layout,
    policy: Policy,
    session_id: &str,
    agent: Option<&str>,
    by: By,
    args: &Map<String, Value>,
    egress: &crate::security::egress::Allowlist,
) -> (Result<Ran, String>, bool) {
    let refused = std::cell::Cell::new(false);
    let result = (|| {
        let creates_a_probe = args.get("action").and_then(Value::as_str) == Some("create")
            && args.get("target_type").and_then(Value::as_str) == Some("http");
        if creates_a_probe { a_probe_the_session_may_make(egress, &text(args, "target")?)?; }
        run_marked(layout, policy, session_id, agent, by, args, &refused)
    })();
    (result, refused.get())
}

fn a_probe_the_session_may_make(
    egress: &crate::security::egress::Allowlist,
    url: &str,
) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|err| format!("Canary: `{url}` is not a URL an http canary can fetch: {err}"))?;
    let (Some(host), Some(port)) = (parsed.host_str(), parsed.port_or_known_default()) else {
        return Err(format!("Canary: `{url}` names no host and port to fetch."));
    };
    let fetched = format!(
        "An http canary makes the daemon fetch `{url}` on every check, and a fetch the agent \
         chose reaches only hosts named in `[network] egress_allowlist` in your config.toml"
    );
    if egress.configuration_is_unreadable() {
        return Err(format!(
            "Canary: refused. {fetched}, and config.toml could not be read, so that list is \
             not being applied. The operator runs `resolute config check`; say the canary was refused."
        ));
    }
    if !egress.is_configured() {
        return Err(format!(
            "Canary: refused. {fetched}; that list is not configured. The operator can add `\"{host}:{port}\"` to \
             it; say which host the canary needs."
        ));
    }
    match crate::security::egress::decide(crate::security::egress::Egress::Allowlist, egress, host, port) {
        crate::security::egress::Decision::Allow => Ok(()),
        crate::security::egress::Decision::Deny(_) => Err(format!(
            "Canary: refused. {fetched}, and `{host}:{port}` is not one of them. Add \
             `\"{host}:{port}\"` to it to permit this canary."
        )),
    }
}

fn a_probe_the_creating_session_may_still_make(layout: &Layout, canary: &Canary) -> Result<(), String> {
    let Some(meta) = crate::session::Meta::read(layout, &canary.session) else {
        return Err(format!(
            "The session that created it, {}, is no longer on this machine, so the \
             `[network] egress_allowlist` its fetches were held to cannot be read.",
            canary.session
        ));
    };
    let egress = crate::security::bridge::allowlist_for(std::path::Path::new(&meta.project_path));
    a_probe_the_session_may_make(&egress, &canary.target)
        .map_err(|why| why.trim_start_matches("Canary: refused. ").to_string())
}

fn a_job_nothing_will_start_again(layout: &Layout, canary: &Canary) -> Option<String> {
    if canary.target_type != "job" || !crate::tools::jobs::unknown_since_a_restart(&canary.target) {
        return None;
    }
    let session_dir = layout.session(&canary.session);
    let recorded = crate::storage::atomic::read_record_text(&session_dir.join(crate::tools::orchestrate::STOPPED_AT_SHUTDOWN))
        .is_ok_and(|record| record.lines().any(|line| line.trim() == canary.target));
    let why = match crate::session::Meta::read(layout, &canary.session) {
        Some(meta) if meta.state.is_terminal() => "has ended",
        Some(_) if recorded => return None,
        Some(_) => "holds no record of it to start again on resume",
        None if session_dir.exists() && !a_meta_left_unreadable(&layout.session_meta(&canary.session)) => return None,
        None if session_dir.exists() => "has a record that has stayed unreadable",
        None => "is gone",
    };
    Some(format!(
        "Canary `{}` was stopped: this daemon has no record of container `{}` since it restarted, and session {} {why}, \
         so nothing will start the container again and watch it, and its state would stay unknown.",
        canary.name, canary.target, canary.session
    ))
}

const AN_UNREADABLE_META_SETTLES_WITHIN: std::time::Duration = std::time::Duration::from_secs(120);

fn a_meta_left_unreadable(meta: &std::path::Path) -> bool {
    let changed = |path: &std::path::Path| std::fs::symlink_metadata(path).and_then(|held| held.modified()).ok();
    changed(meta)
        .or_else(|| meta.parent().and_then(changed))
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age >= AN_UNREADABLE_META_SETTLES_WITHIN)
}

fn new_id() -> String {
    format!("c_{}", &crate::session::live::new_id()[2..])
}

fn list(layout: &Layout, scope: Scope<'_>) -> Result<Ran, String> {
    let now = sample::now_unix();
    let rows: Vec<Value> = scope.the_canaries_it_works(layout)
        .iter()
        .map(|c| c.row(now))
        .collect();
    let mut result = Map::new();
    result.insert("canaries".into(), Value::Array(rows));
    let unread = state::unreadable(layout);
    if !unread.is_empty() {
        result.insert("unreadable".into(), json!(unread));
    }
    Ok(Ran::plain(result))
}

fn poll(
    layout: &Layout,
    policy: Policy,
    scope: Scope<'_>,
    args: &Map<String, Value>,
) -> Result<Ran, String> {
    let name = text(args, "name")?;
    let mut canary = resolve(layout, scope, &name)?;

    if !canary.active() {
        let mut result = Map::new();
        result.insert(
            "metrics_snapshot".into(),
            Value::Object(canary.final_metrics.clone()),
        );
        result.insert("alerts".into(), Value::Array(Vec::new()));
        result.insert("status".into(), canary.status.clone().into());
        if let Some(reason) = &canary.reason {
            result.insert("reason".into(), reason.clone().into());
        }
        return Ok(Ran::plain(result));
    }

    let (tick, events) = check(layout, policy, &mut canary)?;

    let mut result = Map::new();
    result.insert("metrics_snapshot".into(), Value::Object(tick.metrics));
    result.insert(
        "alerts".into(),
        Value::Array(
            tick.alerts
                .iter()
                .map(|fired| {
                    json!({
                        "alert": fired.alert,
                        "alert_value": fired.alert_value,
                        "threshold": fired.threshold.clone().map_or(Value::Null, Value::from),
                    })
                })
                .collect(),
        ),
    );
    result.insert("status".into(), canary.status.clone().into());
    if !canary.active()
        && let Some(reason) = &canary.reason
    {
        result.insert("reason".into(), reason.clone().into());
    }
    Ok(Ran { result, events })
}

pub(crate) fn settle_stopped_job(layout: &Layout, policy: Policy, session: &str, job: &str) -> Result<Events, String> {
    let mut events = Vec::new();
    for canary in state::all(layout).into_iter().filter(|canary| canary.active() && canary.session == session && canary.target_type == "job" && canary.target == job) {
        let _held = state::lock_canary_state(layout, &canary.id)?;
        let mut fresh = state::load(layout, &canary.id)?;
        if !fresh.active() { continue; }
        fresh.status = COMPLETE.to_string();
        fresh.completed_by = Some("process_exit".into());
        fresh.final_metrics.insert("alive".into(), json!(false));
        if let Some(job) = crate::tools::jobs::running_now(job) { fresh.final_metrics.insert("runtime_sec".into(), json!(job.runtime_sec)); }
        fresh.last_check = Some(crate::events::clock::now_iso8601());
        let mut kept = vec![("canary_complete".into(), sample::complete_payload(&fresh, "process_exit", &fresh.final_metrics))];
        sample::save_events(layout, policy, &mut fresh, &mut kept).map_err(|why| format!("The job stopped but its watch could not be settled: {why}. The operator checks the canary store permissions and polls the watch again."))?;
        events.extend(kept);
    }
    Ok(events)
}

pub fn check(
    layout: &Layout,
    policy: Policy,
    canary: &mut Canary,
) -> Result<(sample::Tick, Events), String> {
    let _held = state::lock_canary_state(layout, &canary.id)?;
    *canary = state::load(layout, &canary.id)?;
    if !canary.active() {
        return Ok((sample::Tick { metrics: canary.final_metrics.clone(), ..Default::default() }, Vec::new()));
    }
    let unrecordable = state::report_policy(layout, canary).err();
    let missing_project = crate::session::Meta::read(layout, &canary.session)
        .is_some_and(|meta| !std::path::Path::new(&meta.project_path).is_dir())
        && !canary.project.as_deref().is_some_and(|project| std::path::Path::new(project).is_dir());
    let for_now = !missing_project && unrecordable.is_some() && (layout.session_meta(&canary.session).exists() || canary.project.as_deref().is_some_and(|project| std::path::Path::new(project).is_dir()));
    if canary.target_type == "http"
        && canary.active()
        && let Err(why) = a_probe_the_creating_session_may_still_make(layout, canary)
    {
        canary.status = state::KILLED.to_string();
        canary.killed_by = Some("daemon".to_string());
        canary.reason = Some(format!("Canary `{}` was stopped before this check. {why}", canary.name));
    }
    if canary.active()
        && let Some(why) = a_job_nothing_will_start_again(layout, canary)
    {
        canary.status = state::KILLED.to_string();
        canary.killed_by = Some("daemon".to_string());
        canary.reason = Some(why);
    }
    if let Some(why) = &unrecordable {
        if for_now && canary.active() {
            return Err(format!("Canary `{}`: this check was not taken, because its report could not be kept under its session's or project's own rules. {why}", canary.name));
        }
        if canary.active() {
            canary.status = state::KILLED.to_string();
            canary.killed_by = Some("daemon".to_string());
            canary.reason = Some(if missing_project {
                format!("Canary `{}` was stopped because its recorded project directory is missing, so its reports cannot be kept under its rules. {why} The operator can set a new canary from a running session.", canary.name)
            } else {
                format!("Canary `{}` was stopped because neither the session that set it nor its project is there any more, so its reports cannot be kept under their rules. {why} The operator can set a new canary from a running session.", canary.name)
            });
        }
        canary.last_check = Some(crate::events::clock::now_iso8601());
        let reason = canary.reason.clone().unwrap_or_default();
        let killed_by = canary.killed_by.clone().unwrap_or_else(|| "daemon".to_string());
        let mut events = vec![("canary_killed".to_string(), sample::killed_payload(canary, &killed_by, &reason))];
        sample::save_events(layout, policy, canary, &mut events).map_err(|err| format!("Canary: cannot save: {err}"))?;
        return Ok((sample::Tick::default(), events));
    }
    let project = crate::session::Meta::read(layout, &canary.session).map(|meta| meta.project_path).or_else(|| canary.project.clone()).map(std::path::PathBuf::from);
    let mut tick = sample::tick_at(canary, project.as_deref().unwrap_or(layout.root()));
    canary.last_check = Some(crate::events::clock::now_iso8601());

    let mut events: Events = Vec::new();
    let report = sample::report_payload(canary, &tick.metrics);
    events.push(("canary_report".to_string(), report));

    for fired in &tick.alerts {
        let mut payload = sample::alert_payload(canary, fired);
        if let Some(runtime) = tick.metrics.get("runtime_sec") { payload.insert("runtime_sec".into(), runtime.clone()); }
        match super::effects::prepare(layout, canary, fired) {
            Ok(Some(_)) => {
                payload.insert("control_action".into(), json!(fired.then));
                payload.insert("action_note".into(), json!("The control is queued durably and waits for its triggering alert to reach the creating session's log; that session applies its ordinary tool permissions."));
            }
            Ok(None) => {}
            Err(why) => { payload.insert("action_note".into(), json!(why)); }
        }
        events.push(("canary_alert".to_string(), payload));
    }

    let line = json!({
        "ts": canary.last_check.clone().unwrap_or_default(),
        "metrics": Value::Object(tick.metrics.clone()),
        "alerts": events.iter().filter(|(kind, _)| kind == "canary_alert").map(|(_, payload)| Value::Object(payload.clone())).collect::<Vec<_>>(),
    });
    state::append_report(layout, policy, &canary.id, &line)
        .map_err(|err| format!("Canary: cannot append a report: {err}"))?;
    canary.reports += 1;

    if canary.target_type == "job" && tick.alerts.iter().any(|fired| fired.then == "stop")
        && crate::tools::jobs::running_now(&canary.target).is_some_and(|job| !job.alive)
    {
        tick.metrics.insert("alive".into(), json!(false));
        tick.completed = Some("process_exit".into());
    }

    if canary.status == state::KILLED {
        let killed_by = canary.killed_by.clone().unwrap_or_else(|| "daemon".to_string());
        let reason = canary.reason.clone().unwrap_or_default();
        events.push((
            "canary_killed".to_string(),
            sample::killed_payload(canary, &killed_by, &reason),
        ));
    }

    if let Some(criteria) = &tick.completed {
        canary.status = COMPLETE.to_string();
        canary.completed_by = Some(criteria.clone());
        canary.final_metrics = tick.metrics.clone();
        events.push((
            "canary_complete".to_string(),
            sample::complete_payload(canary, criteria, &tick.metrics),
        ));
    }

    sample::save_events(layout, policy, canary, &mut events).map_err(|err| format!("Canary: cannot save: {err}"))?;
    Ok((tick, events))
}

fn kill(
    layout: &Layout,
    policy: Policy,
    scope: Scope<'_>,
    args: &Map<String, Value>,
) -> Result<Ran, String> {
    let by = scope.by;
    let name = text(args, "name")?;
    let mut canary = resolve(layout, scope, &name)?;
    let _held = state::lock_canary_state(layout, &canary.id)?;
    canary = state::load(layout, &canary.id)?;
    if !canary.active() {
        let mut result = Map::new();
        result.insert("killed".into(), Value::Bool(false));
        result.insert("status".into(), canary.status.clone().into());
        return Ok(Ran::plain(result));
    }
    if by != By::Operator && the_only_watch_on_a_running_job(layout, &canary) {
        scope.refused.set(true);
        return Err(a_running_job_keeps_its_watch(&name, &canary, "killed"));
    }

    canary.status = KILLED.to_string();
    canary.killed_by = Some(by.as_str().to_string());
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| match by {
            By::Operator => "killed by the operator, who gave no reason".to_string(),
            By::Agent | By::Model => "killed by the agent, which gave no reason".to_string(),
        });
    canary.reason = Some(reason.clone());
    let killed_by = canary.killed_by.clone().unwrap_or_default();
    let mut events = vec![("canary_killed".to_string(), sample::killed_payload(&canary, &killed_by, &reason))];
    sample::save_events(layout, policy, &mut canary, &mut events).map_err(|err| format!("Canary: cannot save: {err}"))?;
    let mut result = Map::new();
    result.insert("killed".into(), Value::Bool(true));
    result.insert("canary_id".into(), canary.id.clone().into());
    Ok(Ran {
        result,
        events,
    })
}

fn update(
    layout: &Layout,
    policy: Policy,
    scope: Scope<'_>,
    args: &Map<String, Value>,
) -> Result<Ran, String> {
    let by = scope.by;
    let name = text(args, "name")?;
    let mut canary = resolve(layout, scope, &name)?;
    let _held = state::lock_canary_state(layout, &canary.id)?;
    canary = state::load(layout, &canary.id)?;
    if !canary.active() {
        return Err(format!(
            "Canary: `{name}` is {} and cannot be updated.",
            canary.status
        ));
    }
    if args
        .get("target")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.trim().is_empty() && t != canary.target)
    {
        return Err(
            "Canary: a canary's target cannot be changed. Its cumulative counts and rate \
             history belong to the target it was created for. Kill it and create another."
                .to_string(),
        );
    }

    for (key, now) in [
        ("target_type", Some(canary.target_type.as_str())),
        ("extract_pattern", canary.extract_pattern.as_deref()),
    ] {
        if let Some(asked) = args.get(key).and_then(Value::as_str).filter(|v| Some(v.trim()) != now) {
            return Err(format!(
                "Canary: a canary's `{key}` cannot be changed (it is {}; `{asked}` was asked). \
                 Its cumulative counts and rate history were measured under the one it was \
                 created with. Kill it and create another. Nothing was updated.",
                now.map_or("unset".to_string(), |v| format!("`{v}`"))
            ));
        }
    }

    let interval_sec = match args.get("interval_sec").and_then(Value::as_i64) {
        Some(asked) => interval(asked)?,
        None => canary.interval_sec,
    };
    let metrics = match args.get("metrics") {
        Some(_) => strings(args, "metrics"),
        None => canary.metrics.clone(),
    };
    let alert_conditions = match args.get("alert_conditions") {
        Some(_) => strings(args, "alert_conditions"),
        None => canary.alerts.iter().map(|a| condition_text(&a.0)).collect(),
    };
    let completion_criteria = match args.get("completion_criteria") {
        Some(_) => strings(args, "completion_criteria"),
        None => canary
            .completion
            .iter()
            .map(|c| condition_text(&c.0))
            .collect(),
    };

    if alert_conditions.is_empty() && by != By::Operator && the_only_watch_on_a_running_job(layout, &canary) {
        scope.refused.set(true);
        return Err(a_running_job_keeps_its_watch(&name, &canary, "left with no alert conditions"));
    }

    let declaration = Declaration {
        interval_sec,
        metrics: metrics.clone(),
        alert_conditions: alert_conditions.clone(),
        completion_criteria: completion_criteria.clone(),
        target_type: canary.target_type.clone(),
        extract_pattern: canary.extract_pattern.clone(),
    };
    let verdict = super::check_create(
        &declaration,
        0,
        0,
        PER_AGENT_LIMIT,
        PER_DAEMON_LIMIT,
        MIN_INTERVAL_SEC,
    );
    if !verdict.accepted() {
        return Err(format!("Canary: {verdict}"));
    }

    canary.interval_sec = interval_sec;
    canary.metrics = metrics;
    if let Some(report_to) = args.get("report_to").and_then(Value::as_str) {
        only_its_session_reads(report_to, "Nothing was updated.")?;
        canary.report_to = report_to.to_string();
    }
    canary.alerts = alert_conditions
        .iter()
        .map(|raw| AlertSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()?;
    canary.completion = completion_criteria
        .iter()
        .map(|raw| CompletionSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()?;
    state::save(layout, policy, &canary).map_err(|err| format!("Canary: cannot save: {err}"))?;

    let mut result = Map::new();
    result.insert("updated".into(), Value::Bool(true));
    if let CreateVerdict::OkWithWarning(warning) = verdict {
        result.insert("warning".into(), warning.into());
    }
    Ok(Ran::plain(result))
}

fn condition_text(condition: &super::Condition) -> String {
    let raw = if let Some(pattern) = &condition.pattern {
        format!("{}={pattern}", condition.name)
    } else {
        match condition.number {
            Some(number) if number.fract() == 0.0 && number.abs() < 1e15 => format!("{}={}", condition.name, number as i64),
            Some(number) => format!("{}={number}", condition.name),
            None => condition.name.clone(),
        }
    };
    if condition.then == "tell_ai" { raw } else { format!("{raw} => {}", condition.then) }
}

fn clear(
    layout: &Layout,
    policy: Policy,
    scope: Scope<'_>,
    args: &Map<String, Value>,
) -> Result<Ran, String> {
    let by = scope.by;
    let name = text(args, "name")?;
    let mut canary = resolve(layout, scope, &name)?;
    let _held = state::lock_canary_state(layout, &canary.id)?;
    canary = state::load(layout, &canary.id)?;
    if by != By::Operator && the_only_watch_on_a_running_job(layout, &canary) {
        scope.refused.set(true);
        return Err(a_running_job_keeps_its_watch(&name, &canary, "cleared"));
    }
    let cleared = state::clear_reports(layout, policy, &canary.id)
        .map_err(|err| format!("Canary: cannot clear reports: {err}"))?;
    canary.reports = 0;
    state::save(layout, policy, &canary).map_err(|err| format!("Canary: cannot save: {err}"))?;

    let mut result = Map::new();
    result.insert("cleared".into(), Value::Bool(true));
    result.insert("reports_cleared".into(), cleared.into());
    Ok(Ran::plain(result))
}

fn resolve(layout: &Layout, scope: Scope<'_>, name: &str) -> Result<Canary, String> {
    scope.named(layout, name).ok_or_else(|| {
        let mine = scope.the_canaries_it_works(layout);
        let unread = state::unreadable(layout);
        if !unread.is_empty() {
            format!(
                "Canary: no canary named `{name}` could be read. {} on this machine could not \
                 be read, so `{name}` may be one of them and is not being watched: {}",
                match unread.len() {
                    1 => "One canary".to_string(),
                    n => format!("{n} canaries"),
                },
                unread.join("; ")
            )
        } else if mine.is_empty() {
            format!("Canary: there is no canary named `{name}`. You have not created any.")
        } else {
            format!(
                "Canary: there is no canary named `{name}`. Yours are: {}.",
                mine.iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    })
}

fn text(args: &Map<String, Value>, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .map(|v| v.trim().to_string())
        .ok_or_else(|| format!("Canary: `{key}` is required"))
}

fn strings(args: &Map<String, Value>, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

const THE_FILL_IN: &str = "\"canary\": {\"expected_sec\": <how long it should take, in seconds>, \
\"remind_after_sec\": <when to remind you if it is still running, in seconds counted from when the command \
started; the expected time if left out>, \
\"watch\": [<anything else to watch, such as \"disk_full=95\"; [] for nothing else>]}. You are told when the job ends \
either way. The manual explains canaries under \"Reporting and canaries\".";

pub fn a_background_job_needs_a_canary() -> String {
    format!(
        "Nothing was started: a background job needs a canary, the rules that say how long it \
         should take and when you are told about it. Send the same call again with `canary` \
         filled in: {THE_FILL_IN}"
    )
}

pub fn a_moved_job_needs_a_canary(id: &str) -> String {
    format!(
        "It is still running and was moved to the background, and a background job needs a \
         canary. Give it one now: call Process with action `canary`, session_id `{id}`, and \
         {THE_FILL_IN}"
    )
}

pub fn a_left_running_job_needs_a_canary(count: usize) -> String {
    format!(
        "The command finished but left {count} process{} running after it returned (an `&`, `nohup`, \
         `setsid` or `disown`), and work that keeps running is a background job, which needs a canary, so \
         {} stopped. To keep it running, send it again with `background: true` and `canary` filled in: \
         {THE_FILL_IN}",
        if count == 1 { "" } else { "es" },
        if count == 1 { "it was" } else { "they were" }
    )
}

pub fn a_service_cannot_carry_a_canary(launcher: &str) -> String {
    format!(
        "Bash: this command hands its work to `{launcher}`, which runs it outside this job, where no canary \
         can watch it and it cannot be stopped with the job. Run the work itself with `background: true` and \
         `canary` instead. Nothing was run. The manual explains canaries under \"Reporting and canaries\"."
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRules {
    pub expected_sec: u64,
    pub remind_after_sec: u64,
    pub watch: Vec<String>,
    pub interval_sec: u32,
}

const JOB_RULE_KEYS: &[&str] = &["expected_sec", "remind_after_sec", "watch", "interval_sec"];

pub const LONGEST_JOB_SEC: u64 = 7 * 24 * 60 * 60;

#[derive(Clone, Copy, Debug)]
pub enum JobFor<'a> {
    Starting,
    Moved(&'a str),
}

impl JobFor<'_> {
    fn asked(self) -> String {
        match self {
            JobFor::Starting => a_background_job_needs_a_canary(),
            JobFor::Moved(id) => a_moved_job_needs_a_canary(id),
        }
    }

    fn nothing_done(self) -> &'static str {
        match self {
            JobFor::Starting => "Nothing was started.",
            JobFor::Moved(_) => "No canary was given, and the job is still running.",
        }
    }
}

pub fn job_rules(given: Option<&Value>, job: JobFor<'_>) -> Result<JobRules, String> {
    let nothing_done = job.nothing_done();
    let rules = match given {
        None | Some(Value::Null) => return Err(job.asked()),
        Some(Value::Object(rules)) => rules,
        Some(_) => return Err(format!("`canary` is an object of rules. {nothing_done} {THE_FILL_IN}")),
    };
    if let Some(unknown) = rules.keys().find(|key| !JOB_RULE_KEYS.contains(&key.as_str())) {
        return Err(format!(
            "`canary` has no rule `{unknown}`; it takes {}. {nothing_done}",
            JOB_RULE_KEYS.join(", ")
        ));
    }
    let seconds = |key: &str| -> Result<Option<u64>, String> {
        match rules.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value.as_u64().filter(|n| (1..=LONGEST_JOB_SEC).contains(n)).map(Some).ok_or_else(|| {
                format!(
                    "`{key}` in `canary` is a whole number of seconds from 1 to {LONGEST_JOB_SEC} (7 days). {nothing_done}"
                )
            }),
        }
    };
    let Some(expected_sec) = seconds("expected_sec")? else {
        return Err(format!("`expected_sec` in `canary` is required. {nothing_done} {THE_FILL_IN}"));
    };
    let remind_after_sec = seconds("remind_after_sec")?.unwrap_or(expected_sec);
    let watch = match rules.get("watch") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(|text| text.trim().to_string()).ok_or_else(|| {
                    format!("`watch` in `canary` is a list of strings, one condition each. {nothing_done}")
                })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(format!(
                "`watch` in `canary` is a list of strings, one condition each. {nothing_done}"
            ));
        }
    };
    let interval_sec = match seconds("interval_sec")? {
        Some(asked) => interval(asked.min(i64::MAX as u64) as i64)?,
        None => (remind_after_sec / 10).clamp(u64::from(MIN_INTERVAL_SEC), 60) as u32,
    };
    let rules = JobRules { expected_sec, remind_after_sec, watch, interval_sec };
    let verdict = super::check_create(&rules.declaration(), 0, 0, PER_AGENT_LIMIT, PER_DAEMON_LIMIT, MIN_INTERVAL_SEC);
    if !verdict.accepted() {
        return Err(format!("Canary: {verdict} {nothing_done}"));
    }
    Ok(rules)
}

impl JobRules {
    fn alert_conditions(&self) -> Vec<String> {
        std::iter::once(format!("runtime_over={}", self.remind_after_sec))
            .chain(self.watch.iter().cloned())
            .collect()
    }

    fn declaration(&self) -> Declaration {
        Declaration {
            interval_sec: self.interval_sec,
            metrics: Vec::new(),
            alert_conditions: self.alert_conditions(),
            completion_criteria: vec!["process_exit".to_string()],
            target_type: "job".to_string(),
            extract_pattern: None,
        }
    }
}

pub fn a_job_is_watched(layout: &Layout, job_id: &str) -> bool {
    state::all(layout).iter().any(|canary| canary.active() && canary.target_type == "job" && canary.target == job_id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    session: String,
    taken_on: std::thread::ThreadId,
}

#[derive(Debug)]
pub struct Room {
    held: Option<Place>,
}

pub fn room_past_the_limit() -> Room {
    Room { held: None }
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Some(place) = self.held.take() {
            let mut held = reserved().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = held.iter().position(|reservation| *reservation == place) {
                held.remove(at);
            }
        }
    }
}

type Reservations = std::sync::Mutex<Vec<Place>>;

fn reserved() -> &'static Reservations {
    static RESERVED: std::sync::OnceLock<Reservations> = std::sync::OnceLock::new();
    RESERVED.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

pub fn room_for_a_job(layout: &Layout, session_id: &str, agent: Option<&str>, job: JobFor<'_>) -> Result<Room, String> {
    let scope = Scope { session: session_id, agent, by: By::in_a_session(agent), refused: &std::cell::Cell::new(false) };
    drop(state::lock_canary_creation(layout).map_err(|why| {
        format!(
            "Canary: {why} {} The manual explains how under \"When a canary cannot be created or changed\".",
            job.nothing_done()
        )
    })?);
    let mut held = reserved().lock().unwrap_or_else(|e| e.into_inner());
    let existing = state::all(layout);
    let taken_here = held.iter().filter(|place| scope.works_for(layout, &place.session));
    let watched = |id: &str| existing.iter().any(|c| c.active() && c.target_type == "job" && c.target == id);
    let active_for_agent = (existing.iter().filter(|c| scope.counts(layout, c)).count()
        + taken_here.count()
        + crate::tools::jobs::unwatched_background(Some(session_id), watched)) as u32;
    let active_for_daemon = (existing.iter().filter(|c| c.active()).count()
        + held.len()
        + crate::tools::jobs::unwatched_background(None, watched)) as u32;
    let full = if active_for_agent >= PER_AGENT_LIMIT {
        Some(CreateVerdict::TooManyForAgent { active: active_for_agent, limit: PER_AGENT_LIMIT })
    } else if active_for_daemon >= PER_DAEMON_LIMIT {
        Some(CreateVerdict::TooManyForDaemon { active: active_for_daemon, limit: PER_DAEMON_LIMIT })
    } else {
        None
    };
    match full {
        Some(verdict) => Err(format!(
            "Canary: {verdict} Every background job is watched by its own canary, so this is also the \
             limit on background jobs; one ending makes room. {} The manual explains how under \"When a \
             canary cannot be created or changed\".",
            job.nothing_done()
        )),
        None => {
            let place = Place { session: session_id.to_string(), taken_on: std::thread::current().id() };
            held.push(place.clone());
            Ok(Room { held: Some(place) })
        }
    }
}

fn retire_the_rules_it_replaces(layout: &Layout, policy: Policy, scope: Scope<'_>, job_id: &str) -> Result<(), String> {
    let Some(old) = scope.named(layout, job_id).filter(Canary::active) else {
        return Ok(());
    };
    let _held = state::lock_canary_state(layout, &old.id)?;
    let mut old = state::load(layout, &old.id)?;
    old.status = KILLED.to_string();
    old.killed_by = Some("replaced".to_string());
    old.reason = Some("replaced by the rules given for the same job".to_string());
    let payload = sample::killed_payload(&old, "replaced", old.reason.as_deref().unwrap_or_default());
    old.pending.push(sample::queued("canary_killed", payload));
    state::save(layout, policy, &old).map_err(|err| format!("Canary: cannot save: {err}"))
}

pub fn watch_a_job(
    layout: &Layout,
    policy: Policy,
    session_id: &str,
    agent: Option<&str>,
    job_id: &str,
    rules: &JobRules,
) -> Result<Ran, String> {
    let scope = Scope { session: session_id, agent, by: By::in_a_session(agent), refused: &std::cell::Cell::new(false) };
    retire_the_rules_it_replaces(layout, policy, scope, job_id)?;
    let declared = rules.declaration();
    let mut args = Map::new();
    args.insert("name".into(), json!(job_id));
    args.insert("target_type".into(), json!(declared.target_type));
    args.insert("target".into(), json!(job_id));
    args.insert("interval_sec".into(), json!(declared.interval_sec));
    args.insert("alert_conditions".into(), json!(declared.alert_conditions));
    args.insert("completion_criteria".into(), json!(declared.completion_criteria));
    let mut ran = create(layout, policy, scope, &args)?;
    ran.result.insert("expected_sec".into(), json!(rules.expected_sec));
    ran.result.insert("remind_after_sec".into(), json!(rules.remind_after_sec));
    Ok(ran)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_the_canary_path_guard_refuse_host_scratch() {
        let (root, layout) = rig();
        let session = a_session_of_its_own(&root, &layout, "scratch");
        let control = readable_target(&layout, &session, &root.join("log").display().to_string());
        let refused = readable_target(&layout, &session, "/tmp/private-job-log");
        std::fs::remove_dir_all(&root).unwrap();
        assert!(control.is_ok());
        let why = refused.unwrap_err();
        assert!(why.contains("host view") && why.contains("project"), "{why}");
    }

    fn a_session_of_its_own(root: &std::path::Path, layout: &Layout, tag: &str) -> String {
        let session = format!("s_{tag}_{}_{:?}", std::process::id(), std::thread::current().id());
        crate::session::Meta {
            session_id: session.clone(),
            state: crate::session::State::Running,
            project_path: root.display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(layout, Policy::default())
        .expect("a session meta");
        session
    }

    fn rig() -> (std::path::PathBuf, Layout) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-canary-actions-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        let root = root.canonicalize().expect("a canonical root");
        let layout = Layout::at(&root);
        for session in ["s_1", "s_2", "s_3"] {
            crate::session::Meta {
                session_id: session.to_string(),
                state: crate::session::State::Running,
                project_path: root.display().to_string(),
                model_id: "test/model".to_string(),
                parent_session: None,
                last_seq: 0,
                log_version: crate::session::SESSION_LOG_VERSION,
                min_reader: crate::session::SESSION_LOG_VERSION,
            }
            .write(&layout, Policy::default())
            .expect("a session meta");
        }
        (root, layout)
    }

    #[test]
    fn the_canary_every_session_is_taught_to_give_is_one_the_form_takes() {
        let taught = crate::tools::canary::WHAT_EVERY_SESSION_IS_TOLD;
        let at = taught.find("{\"expected_sec\": 3600").expect("the teaching gives no example canary");
        let end = taught[at..].find('}').map(|end| at + end + 1).expect("the example canary is not closed");
        let example: serde_json::Value = serde_json::from_str(&taught[at..end]).unwrap_or_else(|err| panic!("the example canary is not JSON: {err}: {}", &taught[at..end]));
        let taken = super::job_rules(Some(&example), super::JobFor::Starting);
        assert!(taken.is_ok(), "the example canary every session is taught is refused by the form it is taught for: {:?}", taken.err());
        for key in ["expected_sec", "remind_after_sec", "watch"] {
            assert!(taught.contains(&format!("\\\"{key}\\\"")) || taught.contains(&format!("\"{key}\"")), "the teaching does not name the key `{key}`");
            assert!(super::JOB_RULE_KEYS.contains(&key), "the teaching names `{key}`, which the form does not take");
        }
    }

    #[test]
    fn a_session_works_only_its_own_canaries_and_never_another_sessions() {
        let (root, layout) = rig();
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        run(&layout, Policy::default(), "s_1", None, By::Model, &create_args("theirs", &target.display().to_string()))
            .expect("the control failed: the first session could not create its canary");
        let before = state::find_by_name(&layout, None, "theirs").expect("the canary");
        let by_the_other = |pairs: &[(&str, Value)]| run(&layout, Policy::default(), "s_2", None, By::Model, &args(pairs));
        let listed = by_the_other(&[("action", json!("list"))]).expect("a list");
        assert_eq!(listed.result["canaries"], json!([]), "a session listed another session's canary: {:?}", listed.result);
        for action in ["poll", "kill", "clear"] {
            assert!(by_the_other(&[("action", json!(action)), ("name", json!("theirs"))]).is_err(), "a session could {action} another session's canary");
        }
        assert!(
            by_the_other(&[("action", json!("update")), ("name", json!("theirs")), ("completion_criteria", json!(["pattern_found=secret"]))]).is_err(),
            "a session could change another session's canary"
        );
        let after = state::find_by_name(&layout, None, "theirs").expect("the canary");
        assert_eq!(after, before, "another session's call changed the canary");
        assert!(run(&layout, Policy::default(), "s_1", None, By::Model, &args(&[("action", json!("poll")), ("name", json!("theirs"))])).is_ok(), "the control failed: the session that made the canary cannot poll it");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_sessions_of_one_named_agent_each_work_only_their_own_canaries() {
        let (root, layout) = rig();
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        let agent = Some("builder");
        run(&layout, Policy::default(), "s_1", agent, By::Agent, &create_args("first-sessions", &target.display().to_string()))
            .expect("the control failed: the agent's first session could not create its canary");
        let before = state::find_by_name(&layout, agent, "first-sessions").expect("the canary");
        let by_its_other_session = |pairs: &[(&str, Value)]| run(&layout, Policy::default(), "s_2", agent, By::Agent, &args(pairs));
        let listed = by_its_other_session(&[("action", json!("list"))]).expect("a list");
        assert_eq!(listed.result["canaries"], json!([]), "a named agent's session listed the canary its other session made: {:?}", listed.result);
        for action in ["poll", "kill", "clear"] {
            assert!(by_its_other_session(&[("action", json!(action)), ("name", json!("first-sessions"))]).is_err(), "a named agent's session could {action} the canary its other session made");
        }
        assert!(
            by_its_other_session(&[("action", json!("update")), ("name", json!("first-sessions")), ("completion_criteria", json!(["pattern_found=secret"]))]).is_err(),
            "a named agent's session could change the canary its other session made"
        );
        assert_eq!(state::find_by_name(&layout, agent, "first-sessions").expect("the canary"), before, "the other session's call changed the canary");
        assert!(run(&layout, Policy::default(), "s_1", agent, By::Agent, &args(&[("action", json!("poll")), ("name", json!("first-sessions"))])).is_ok(), "the control failed: the session that made the canary cannot poll it");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn a_sub_agent_of(root: &std::path::Path, layout: &Layout, parent: &str, tag: &str) -> String {
        let child = format!("s_{tag}_{}_{:?}", std::process::id(), std::thread::current().id());
        crate::session::Meta {
            session_id: child.clone(),
            state: crate::session::State::Running,
            project_path: root.display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: Some(parent.to_string()),
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(layout, Policy::default())
        .expect("a sub-agent session meta");
        child
    }

    #[test]
    fn a_sub_agents_canaries_count_against_its_parents_allowance_whether_or_not_the_parent_is_a_named_agent() {
        let mut admitted = Vec::new();
        for agent in [None, Some("builder-counts-its-own")] {
            let (root, layout) = rig();
            let target = root.join("watched.log");
            std::fs::write(&target, "x").unwrap();
            let by = By::in_a_session(agent);
            let child = a_sub_agent_of(&root, &layout, "s_1", "counted");
            for n in 0..PER_AGENT_LIMIT {
                run(&layout, Policy::default(), &child, agent, by, &create_args(&format!("child-{n}"), &target.display().to_string()))
                    .expect("the control failed: the sub-agent could not make its ten canaries");
            }
            let listed = run(&layout, Policy::default(), "s_1", agent, by, &args(&[("action", json!("list"))])).expect("a list");
            let works = listed.result["canaries"].as_array().map_or(0, Vec::len);
            let parent = run(&layout, Policy::default(), "s_1", agent, by, &create_args("parent-eleventh", &target.display().to_string()));
            let _ = std::fs::remove_dir_all(&root);
            assert_eq!(works, PER_AGENT_LIMIT as usize, "the control failed: the parent does not work its sub-agent's canaries ({agent:?})");
            admitted.push((agent, parent.is_ok()));
        }
        assert!(admitted.iter().all(|(_, ok)| !ok), "a parent that works its sub-agent's ten canaries was given an eleventh, so the count differs from what it works: {admitted:?}");
    }

    #[test]
    fn a_job_place_a_sub_agent_holds_counts_against_its_parents_allowance_whether_or_not_the_parent_is_a_named_agent() {
        let mut admitted = Vec::new();
        for agent in [None, Some("builder-counts-held-places")] {
            let (root, layout) = rig();
            let target = root.join("watched.log");
            std::fs::write(&target, "x").unwrap();
            let by = By::in_a_session(agent);
            let child = a_sub_agent_of(&root, &layout, "s_1", "holding");
            for n in 0..PER_AGENT_LIMIT - 1 {
                run(&layout, Policy::default(), "s_1", agent, by, &create_args(&format!("parent-{n}"), &target.display().to_string()))
                    .expect("the control failed: the parent could not make its nine canaries");
            }
            let (held, release) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
            let holder = std::thread::spawn({
                let (layout, child, agent) = (layout.clone(), child.clone(), agent.map(str::to_string));
                let (held, release) = (held.0, release.1);
                move || {
                    let room = room_for_a_job(&layout, &child, agent.as_deref(), JobFor::Starting);
                    held.send(room.is_ok()).unwrap();
                    let _ = release.recv();
                    drop(room);
                }
            });
            let took = held.1.recv().unwrap();
            let parent = run(&layout, Policy::default(), "s_1", agent, by, &create_args("parent-tenth", &target.display().to_string()));
            release.0.send(()).unwrap();
            holder.join().unwrap();
            let _ = std::fs::remove_dir_all(&root);
            assert!(took, "the control failed: the sub-agent could not hold a place for its job ({agent:?})");
            admitted.push((agent, parent.is_ok()));
        }
        assert!(admitted.iter().all(|(_, ok)| !ok), "a parent with nine canaries was given a tenth while its sub-agent held a place for a job: {admitted:?}");
    }

    #[test]
    fn unwatched_background_calls_count_against_a_canary_create_as_they_do_against_a_job() {
        let (root, layout) = rig();
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        let session = a_session_of_its_own(&root, &layout, "unwatched-count");
        let calls: Vec<_> = (0..3).map(|n| crate::tools::jobs::a_call(&format!("mcp_unwatched_{n}_{session}"), &session)).collect();
        for n in 0..PER_AGENT_LIMIT - 3 {
            run(&layout, Policy::default(), &session, None, By::Model, &create_args(&format!("held-{n}"), &target.display().to_string()))
                .expect("the control failed: the session could not make its seven canaries");
        }
        let job_refused = room_for_a_job(&layout, &session, None, JobFor::Starting).map(drop).is_err();
        let one_more = run(&layout, Policy::default(), &session, None, By::Model, &create_args("one-more", &target.display().to_string()));
        let for_a_call = run(&layout, Policy::default(), &session, None, By::Model, &args(&[
            ("action", json!("create")), ("name", json!("the-call")), ("target_type", json!("job")), ("target", json!(format!("mcp_unwatched_0_{session}"))),
            ("interval_sec", json!(5)), ("alert_conditions", json!(["runtime_over=60"])), ("completion_criteria", json!(["process_exit"])),
        ]));
        drop(calls);
        let _ = std::fs::remove_dir_all(&root);
        assert!(job_refused, "the control failed: a background job was let start past ten with three unwatched calls and seven canaries");
        assert!(one_more.is_err(), "a Canary create was let past ten with three unwatched background calls and seven canaries, which a background job is refused");
        assert!(for_a_call.is_ok(), "the canary for one of the unwatched calls was refused, though it takes no new place: {:?}", for_a_call.err());
    }

    #[test]
    fn a_named_agents_next_session_keeps_its_own_allowance_when_an_earlier_session_left_canaries_watching() {
        let (root, layout) = rig();
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        let agent = Some("builder-left-ten");
        for n in 0..PER_AGENT_LIMIT {
            run(&layout, Policy::default(), "s_1", agent, By::Agent, &create_args(&format!("left-{n}"), &target.display().to_string()))
                .expect("the control failed: the earlier session could not make its ten canaries");
        }
        let earlier_full = run(&layout, Policy::default(), "s_1", agent, By::Agent, &create_args("one-more", &target.display().to_string()));
        let next = run(&layout, Policy::default(), "s_2", agent, By::Agent, &create_args("its-own", &target.display().to_string()));
        let next_job = room_for_a_job(&layout, "s_2", agent, JobFor::Starting).map(drop);
        let _ = std::fs::remove_dir_all(&root);
        assert!(earlier_full.is_err(), "the control failed: the session that made ten canaries could make an eleventh");
        assert!(next.is_ok(), "a named agent's next session was refused a canary for ten an earlier session left, which it can neither list nor stop: {:?}", next.err());
        assert!(next_job.is_ok(), "a named agent's next session was refused a background job for ten canaries an earlier session left: {next_job:?}");
    }

    #[test]
    fn the_watch_on_a_running_mcp_call_names_the_answer_as_its_end_and_not_a_tool_that_cannot_stop_it() {
        let (root, layout) = rig();
        let id = format!("mcp_watched_{}_{:?}", std::process::id(), std::thread::current().id());
        let session = a_session_of_its_own(&root, &layout, "watched-call");
        let running = crate::tools::jobs::a_call(&id, &session);
        let watching = args(&[
            ("action", json!("create")), ("name", json!("the-call")), ("target_type", json!("job")), ("target", json!(id)),
            ("interval_sec", json!(5)), ("alert_conditions", json!(["runtime_over=60"])), ("completion_criteria", json!(["process_exit"])),
        ]);
        run(&layout, Policy::default(), &session, None, By::Model, &watching).expect("the control failed: the call's canary was not created");
        let refused = run(&layout, Policy::default(), &session, None, By::Model, &args(&[("action", json!("kill")), ("name", json!("the-call"))]));
        drop(running);
        let _ = std::fs::remove_dir_all(&root);
        let why = refused.expect_err("the only canary on a running call was killed");
        assert!(!why.contains("Process `kill`"), "the refusal sends the model to Process `kill`, which cannot stop an MCP call: {why}");
        assert!(why.contains("The watch ends when the MCP server answers the call"), "the refusal does not say how the watch on an MCP call ends: {why}");
    }

    #[test]
    fn a_canary_made_directly_cannot_take_the_place_a_starting_job_holds() {
        let (root, layout) = rig();
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        let session = a_session_of_its_own(&root, &layout, "reserving");
        for n in 0..PER_AGENT_LIMIT - 1 {
            run(&layout, Policy::default(), &session, None, By::Model, &create_args(&format!("held-{n}"), &target.display().to_string())).expect("the control failed: a canary under the limit was refused");
        }
        let (took, taken) = std::sync::mpsc::channel();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let starting = {
            let (layout, session, target) = (layout.clone(), session.clone(), target.clone());
            std::thread::spawn(move || {
                let room = room_for_a_job(&layout, &session, None, JobFor::Starting).expect("the control failed: the last place was not free");
                took.send(()).unwrap();
                finished.recv().unwrap();
                let attached = run(&layout, Policy::default(), &session, None, By::Model, &create_args("the-starting-job", &target.display().to_string()));
                drop(room);
                attached.is_ok()
            })
        };
        taken.recv().unwrap();
        let direct = run(&layout, Policy::default(), &session, None, By::Model, &create_args("taken-directly", &target.display().to_string()));
        finish.send(()).unwrap();
        let attached = starting.join().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(direct.is_err(), "a canary made directly took the last place while a starting job held it, so that job's own canary would be refused after it started");
        assert!(attached, "the control failed: the job holding the place could not attach its canary in it");
    }

    #[test]
    fn a_session_works_the_canaries_its_own_sub_agent_made() {
        let (root, layout) = rig();
        crate::session::Meta {
            session_id: "s_child".to_string(),
            state: crate::session::State::Running,
            project_path: root.display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: Some("s_1".to_string()),
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(&layout, Policy::default())
        .expect("the child's meta");
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        run(&layout, Policy::default(), "s_child", None, By::Model, &create_args("from-the-child", &target.display().to_string())).expect("the child's canary");
        let listed = run(&layout, Policy::default(), "s_1", None, By::Model, &args(&[("action", json!("list"))])).expect("a list");
        assert!(listed.result["canaries"].to_string().contains("from-the-child"), "a session cannot see the canary its own sub-agent made: {:?}", listed.result);
        assert!(run(&layout, Policy::default(), "s_2", None, By::Model, &args(&[("action", json!("poll")), ("name", json!("from-the-child"))])).is_err(), "an unrelated session reached a sub-agent's canary");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_process_canary_watches_only_a_process_its_own_session_started() {
        let (root, layout) = rig();
        let session = a_session_of_its_own(&root, &layout, "process-watch");
        let process = |pid: u32| args(&[
            ("action", json!("create")), ("name", json!(format!("p-{pid}"))), ("target_type", json!("process")),
            ("target", json!(pid.to_string())), ("interval_sec", json!(5)), ("metrics", json!(["alive"])), ("completion_criteria", json!(["process_exit"])),
        ]);
        let not_its_own = run(&layout, Policy::default(), &session, None, By::Model, &process(std::process::id()));
        let (ready, held) = std::sync::mpsc::channel();
        let (release, finish) = std::sync::mpsc::channel();
        let stopping = std::thread::spawn(move || {
            let mut session = crate::sandbox::kill::session_processes_scoped("s_1");
            let _owner = crate::sandbox::kill::own_processes_scoped("s_1");
            ready.send(()).unwrap();
            finish.recv().unwrap();
            session.release_owned_processes();
            match crate::sandbox::kill::spawn_owned(&mut std::process::Command::new("/bin/true")) {
                Err(why) => why.kind() == std::io::ErrorKind::Interrupted,
                Ok(mut child) => { child.wait().unwrap(); false }
            }
        });
        held.recv().unwrap();
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _cleanup = crate::sandbox::kill::session_processes_scoped(&session);
        release.send(()).unwrap();
        assert!(stopping.join().unwrap(), "the control failed: the stopped owner could still launch");
        let mut started = std::process::Command::new("sleep");
        started.arg("30");
        let mut own = crate::sandbox::kill::spawn_owned(&mut started).unwrap();
        let its_own = run(&layout, Policy::default(), &session, None, By::Model, &process(own.id()));
        let _ = own.kill();
        let _ = own.wait();
        let _ = std::fs::remove_dir_all(&root);
        assert!(its_own.is_ok(), "the control failed: a process the session started could not be watched: {:?}", its_own.err());
        assert!(not_its_own.is_err(), "a session set a canary on a process it did not start, which reads that process's liveness, CPU and memory from outside the session's sandbox");
    }

    #[test]
    fn two_starts_at_the_last_place_cannot_both_take_it() {
        let (root, layout) = rig();
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        let session = a_session_of_its_own(&root, &layout, "last-place");
        for at in 0..PER_AGENT_LIMIT - 1 {
            run(&layout, Policy::default(), &session, None, By::Model, &create_args(&format!("held-{at}"), &target.display().to_string()))
                .expect("the control failed: the session could not fill all but one place");
        }
        let first = room_for_a_job(&layout, &session, None, JobFor::Starting);
        let second = room_for_a_job(&layout, &session, None, JobFor::Starting);
        let _ = std::fs::remove_dir_all(&root);
        assert!(first.is_ok(), "the control failed: the last place was not free: {:?}", first.err());
        assert!(second.is_err(), "two jobs starting side by side both took the last place, so one of them runs with no canary once the first attaches");
    }

    #[test]
    fn one_sessions_canaries_do_not_use_up_another_sessions_allowance() {
        let (root, layout) = rig();
        let first = a_session_of_its_own(&root, &layout, "allowance-first");
        let second = a_session_of_its_own(&root, &layout, "allowance-second");
        let target = root.join("watched.log");
        std::fs::write(&target, "x").unwrap();
        for at in 0..PER_AGENT_LIMIT {
            run(&layout, Policy::default(), &first, None, By::Model, &create_args(&format!("held-{at}"), &target.display().to_string()))
                .expect("the control failed: the first session could not fill its own allowance");
        }
        let another = run(&layout, Policy::default(), &second, None, By::Model, &create_args("mine", &target.display().to_string()));
        assert!(another.is_ok(), "a session with no canaries was refused because another session holds ten: {:?}", another.err());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn args(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn create_args(name: &str, target: &str) -> Map<String, Value> {
        args(&[
            ("action", json!("create")),
            ("name", json!(name)),
            ("target_type", json!("file")),
            ("target", json!(target)),
            ("interval_sec", json!(5)),
            ("metrics", json!(["size_bytes"])),
            ("completion_criteria", json!(["file_stalled=3"])),
        ])
    }

    #[test]
    fn a_refused_canary_control_is_said_at_check_time_without_an_intent() {
        let (root, layout) = rig();
        let target = root.join("watch.log");
        std::fs::write(&target, "data").unwrap();
        run(&layout, Policy::default(), "s_1", None, By::Operator, &create_args("watch", target.to_str().unwrap())).unwrap();
        let mut canary = state::find_by_name(&layout, None, "watch").unwrap();
        canary.alerts = vec![super::AlertSpec::parse("file_deleted => pause").unwrap()];
        state::save(&layout, Policy::default(), &canary).unwrap();
        check(&layout, Policy::default(), &mut canary).unwrap();
        std::fs::remove_file(target).unwrap();
        let (_, events) = check(&layout, Policy::default(), &mut canary).unwrap();
        let alert = &events.iter().find(|(kind, _)| kind == "canary_alert").unwrap().1;
        assert!(!alert.contains_key("control_action"), "a refused control remains retryable");
        assert!(alert["action_note"].as_str().is_some_and(|note| note.contains("creating session") && note.contains("operator")), "the refusal lost its repair: {alert:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_nonlive_canary_owner_is_refused_instead_of_kept_for_later() {
        let (root, layout) = rig();
        let session = a_session_of_its_own(&root, &layout, "nonlive-owner");
        let _owner = crate::sandbox::kill::own_processes_scoped(&session);
        let _cleanup = crate::sandbox::kill::session_processes_scoped(&session);
        let job = crate::tools::process::spawn("exec sleep 30", &root, crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &Default::default()).unwrap();
        let mut canary = Canary::from_value(&json!({"canary_id":"c_detached","name":"watch","session":session,"target_type":"job","target":job,"interval_sec":5,"metrics":["alive"],"alert_conditions":["runtime_over=0 => stop"],"status":"active","created_at":"","created_unix":1})).unwrap();
        state::save(&layout, Policy::default(), &canary).unwrap();
        let (_, events) = check(&layout, Policy::default(), &mut canary).unwrap();
        let alert = &events.iter().find(|(kind, _)| kind == "canary_alert").unwrap().1;
        assert!(!alert.contains_key("control_action"));
        assert!(alert["action_note"].as_str().is_some_and(|note| note.contains("Attach to that session") && note.contains("ordinary job control")), "{alert:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_terminal_check_keeps_its_events_in_the_same_saved_state() {
        let (root, layout) = rig();
        let target = root.join("watch.log");
        std::fs::write(&target, "one\n").unwrap();
        let mut sent = create_args("watch", target.to_str().unwrap());
        sent.insert("completion_criteria".into(), json!(["file_stalled=1"]));
        run(&layout, Policy::default(), "s_1", None, By::Operator, &sent).unwrap();
        let mut canary = state::find_by_name(&layout, None, "watch").unwrap();
        for _ in 0..4 {
            let (_, events) = check(&layout, Policy::default(), &mut canary).unwrap();
            let kept = state::load(&layout, &canary.id).unwrap();
            for (kind, payload) in &events {
                assert!(kept.pending.iter().any(|queued| queued["type"] == *kind && queued["payload"] == Value::Object(payload.clone())), "the check committed without its event: {kind}");
            }
            if !kept.active() {
                assert!(events.iter().any(|(kind, _)| kind == "canary_complete"));
                assert_eq!(kept.status, COMPLETE);
                std::fs::remove_dir_all(root).unwrap();
                return;
            }
        }
        panic!("the completion control never fired");
    }

    #[test]
    fn a_sample_loaded_before_an_operator_kill_cannot_revive_the_canary() {
        let (root, layout) = rig();
        std::fs::write(root.join("build.log"), "one\n").unwrap();
        let mut revived = Vec::new();
        for iteration in 0..32 {
            let name = format!("kill-overlap-{iteration}");
            let created = run(&layout, Policy::default(), "s_1", None, By::Operator, &create_args(&name, "build.log")).unwrap();
            let id = created.result["canary_id"].as_str().unwrap().to_string();
            let loaded = std::sync::Arc::new(std::sync::Barrier::new(2));
            let killed = std::sync::Arc::new(std::sync::Barrier::new(2));
            let sampler = std::thread::spawn({
                let (layout, id, loaded, killed) = (layout.clone(), id.clone(), loaded.clone(), killed.clone());
                move || {
                    let mut canary = state::load(&layout, &id).unwrap();
                    loaded.wait();
                    killed.wait();
                    check(&layout, Policy::default(), &mut canary).unwrap();
                }
            });
            loaded.wait();
            std::thread::sleep(std::time::Duration::from_millis(35));
            run(&layout, Policy::default(), "s_1", None, By::Operator, &args(&[("action", json!("kill")), ("name", json!(name)), ("reason", json!("operator ended it"))])).unwrap();
            killed.wait();
            sampler.join().unwrap();
            let final_state = state::load(&layout, &id).unwrap();
            if final_state.status != KILLED || final_state.reason.as_deref() != Some("operator ended it") { revived.push(iteration); }
            state::remove(&layout, &id).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("32 controlled loaded-sample/operator-kill overlaps; revived canaries: {}", revived.len());
        assert!(revived.is_empty(), "a stale sampler erased the operator kill in iterations {revived:?}");
    }

    #[test]
    fn a_canary_is_not_offered_a_reader_that_never_reads_it() {
        let (root, layout) = rig();
        std::fs::write(root.join("build.log"), "one\n").unwrap();
        let mut asked = create_args("to-agent", "build.log");
        asked.insert("report_to".into(), json!("agent"));
        let refused = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &asked)
            .expect_err("a canary was saved to report to the agent, and nothing delivers to an agent");
        assert!(refused.contains("the session that created it"), "{refused}");
        assert!(state::find_by_name(&layout, Some("builder"), "to-agent").is_none(), "the refused canary was saved anyway");
        assert!(
            crate::tools::schema::validate("Canary", &Value::Object(asked.clone())).is_err(),
            "the schema still offers the model `report_to: agent`"
        );
        run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("to-session", "build.log"))
            .expect("the control failed: a canary reporting to its session was refused");
        let moved = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &args(&[
            ("action", json!("update")),
            ("name", json!("to-session")),
            ("report_to", json!("agent")),
        ]))
        .expect_err("an update moved a canary's reports to a reader that never reads them");
        assert!(moved.contains("the session that created it"), "{moved}");
        let summary = crate::tools::NATIVE.iter().find(|tool| tool.name == "Canary").unwrap().summary;
        assert!(!summary.contains("auto-surface the creating agent"), "{summary}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_made_with_no_daemon_running_says_nothing_samples_it_yet() {
        let (root, layout) = rig();
        std::fs::write(root.join("build.log"), "one\n").unwrap();
        let alone = run(&layout, Policy::default(), "s_1", None, By::Agent, &create_args("alone", "build.log"))
            .expect("the canary was refused");
        let said = alone.result.get("sampling").and_then(Value::as_str).unwrap_or_default();
        assert!(
            said.contains("no daemon is running") && said.contains("resolute daemon start"),
            "a canary nothing samples was answered as if it were watched: {:?}",
            alone.result
        );
        let listening = std::os::unix::net::UnixListener::bind(layout.socket()).expect("a socket at the home's path");
        let watched = run(&layout, Policy::default(), "s_1", None, By::Agent, &create_args("watched", "build.log"))
            .expect("the canary was refused");
        drop(listening);
        assert!(
            watched.result.get("sampling").is_none(),
            "a canary a daemon samples was said to be unsampled: {:?}",
            watched.result
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_target_outside_the_project_is_refused_and_one_inside_is_granted_as_resolved() {
        let (root, layout) = rig();
        let refused = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("outside", "/etc/passwd"))
            .expect_err("a canary was created to read /etc/passwd for as long as it lives");
        assert!(refused.contains("outside this project"), "{refused}");
        let climbed = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("climb", "../../../../../../../../../../etc/passwd"))
            .expect_err("a relative target that climbs out of the project was accepted");
        assert!(climbed.contains("outside this project"), "{climbed}");

        std::fs::write(root.join("app.log"), "one\n").unwrap();
        run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("inside", "app.log"))
            .expect("a relative target inside the project was refused");
        let held = state::find_by_name(&layout, Some("builder"), "inside").expect("the canary was saved");
        let expected = root.join("app.log").display().to_string();
        assert_eq!(held.target, expected, "a relative target is read against the daemon's directory, not the project");
        assert_eq!(held.granted_target.as_deref(), Some(expected.as_str()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_interval_past_what_the_canary_can_hold_is_refused_rather_than_cut_to_nothing() {
        let (root, layout) = rig();
        std::fs::write(root.join("app.log"), "one\n").unwrap();
        let mut asked = create_args("long", "app.log");
        asked.insert("interval_sec".into(), json!(4_294_967_306_i64));
        let said = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &asked);
        let held = state::find_by_name(&layout, Some("builder"), "long").map(|canary| canary.interval_sec);
        let _ = std::fs::remove_dir_all(&root);
        let refused = said.map(|_| held).expect_err("an interval the canary cannot hold was taken");
        assert!(refused.contains("interval_sec") && refused.contains("4294967295"), "the refusal does not name the field and its limit: {refused}");
    }

    #[test]
    fn a_target_swapped_for_a_link_out_of_the_project_is_stopped_before_it_is_read() {
        let (root, layout) = rig();
        let log = root.join("watched.log");
        std::fs::write(&log, "fine\n").unwrap();
        run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("swap", log.to_str().unwrap()))
            .expect("a target inside the project was refused");
        let mut held = state::find_by_name(&layout, Some("builder"), "swap").unwrap();
        assert_eq!(sample::read_refused(&held), None, "the control failed: the approved target is refused");

        let outside = crate::storage::scratch::root().join(format!("canary-outside-{}", std::process::id()));
        std::fs::write(&outside, "not approved\n").unwrap();
        std::fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(&outside, &log).unwrap();
        let tick = sample::tick(&mut held);
        let _ = std::fs::remove_file(&outside);
        assert_eq!(held.status, state::KILLED, "a canary kept reading a target that now resolves outside its grant");
        assert!(held.reason.as_deref().is_some_and(|why| why.contains("does not cover")), "{:?}", held.reason);
        assert!(
            tick.metrics.get("size_bytes").is_none_or(serde_json::Value::is_null),
            "the swapped target was measured: {:?}",
            tick.metrics
        );

        held.status = state::ACTIVE.to_string();
        held.granted_target = None;
        assert!(
            sample::read_refused(&held).is_some_and(|why| why.contains("holds no recorded read grant")),
            "a canary with no recorded grant would be read unguarded"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_stopped_for_a_swapped_target_is_reported_killed_and_not_complete() {
        let (root, layout) = rig();
        let log = root.join("watched.log");
        std::fs::write(&log, "fine\n").unwrap();
        run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("swapped", log.to_str().unwrap()))
            .expect("a target inside the project was refused");
        let mut held = state::find_by_name(&layout, Some("builder"), "swapped").unwrap();
        let (_, first) = check(&layout, Policy::default(), &mut held).expect("the first check");
        assert!(first.iter().all(|(kind, _)| kind == "canary_report"), "the control failed: {first:?}");

        let outside = crate::storage::scratch::root().join(format!("canary-swapped-{}", std::process::id()));
        std::fs::write(&outside, "not approved\n").unwrap();
        std::fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(&outside, &log).unwrap();
        let (_, events) = check(&layout, Policy::default(), &mut held).expect("the second check");
        let _ = std::fs::remove_file(&outside);
        let kinds: Vec<&str> = events.iter().map(|(kind, _)| kind.as_str()).collect();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(held.status, state::KILLED, "a canary stopped for reading what nobody approved was saved as {}", held.status);
        assert!(!kinds.contains(&"canary_complete"), "the stop was reported to the session as a completion: {kinds:?}");
        let killed = events.iter().find(|(kind, _)| kind == "canary_killed").unwrap_or_else(|| panic!("the session was not told the canary was stopped: {kinds:?}"));
        assert_eq!(killed.1["killed_by"], json!("daemon"));
        assert!(killed.1["reason"].as_str().is_some_and(|why| why.contains("does not cover")), "{killed:?}");
    }

    #[test]
    fn a_canary_keeps_its_projects_rules_and_stops_when_its_project_is_gone() {
        let (root, layout) = rig();
        let report_lines = |layout: &Layout, id: &str| crate::storage::atomic::read_regular_text(state::reports_path(layout, id)).map(|text| text.lines().count()).unwrap_or_else(|why| if why.kind() == std::io::ErrorKind::NotFound { 0 } else { panic!("the report file could not be read: {why}") });
        let in_a_project = |tag: &str| {
            let project = root.join(format!("{tag}-project"));
            std::fs::create_dir_all(&project).unwrap();
            let session = a_session_of_its_own(&project, &layout, tag);
            let log = project.join(format!("{tag}.log"));
            std::fs::write(&log, "fine\n").unwrap();
            run(&layout, Policy::default(), &session, None, By::Model, &create_args(tag, log.to_str().unwrap())).expect("the control failed: a canary could not be made");
            (project, session, state::find_by_name(&layout, None, tag).expect("the canary was saved"))
        };

        let (_, outlived_session, mut outlived) = in_a_project("outlived");
        std::fs::remove_dir_all(layout.session(&outlived_session)).unwrap();
        let (_, kept_events) = check(&layout, Policy::default(), &mut outlived).expect("a canary whose session ended but whose project is there failed its check");

        let (gone_project, gone_session, mut orphan) = in_a_project("orphan");
        std::fs::remove_dir_all(layout.session(&gone_session)).unwrap();
        std::fs::remove_dir_all(&gone_project).unwrap();
        let (_, events) = check(&layout, Policy::default(), &mut orphan).expect("a canary with nothing left to keep its rules failed its check instead of stopping");
        let saved = state::load(&layout, &orphan.id).expect("the stopped canary was saved");

        let (http_project, http_session, mut probed) = in_a_project("probed");
        probed.target_type = "http".to_string();
        probed.target = "https://host.example/health".to_string();
        state::save(&layout, Policy::default(), &probed).unwrap();
        std::fs::remove_dir_all(layout.session(&http_session)).unwrap();
        std::fs::remove_dir_all(&http_project).unwrap();
        let probed_check = check(&layout, Policy::default(), &mut probed);
        let probed_saved = state::load(&layout, &probed.id).expect("the probe canary is still saved");

        let (away_project, _, mut away) = in_a_project("away");
        std::fs::remove_dir_all(&away_project).unwrap();
        let skipped = check(&layout, Policy::default(), &mut away);
        let away_saved = state::load(&layout, &away.id).expect("the canary is still saved");

        let (configured_project, _, mut configured) = in_a_project("configured");
        std::fs::create_dir_all(configured_project.join(".resolute")).unwrap();
        let config_path = configured_project.join(".resolute/config.toml");
        std::fs::write(&config_path, "[invalid").unwrap();
        let failed_tick = check(&layout, Policy::default(), &mut configured);
        assert!(failed_tick.is_err(), "an unreadable configuration was used");
        assert_eq!(state::load(&layout, &configured.id).unwrap().status, state::ACTIVE);
        assert_eq!(report_lines(&layout, &configured.id), 0);
        std::fs::write(&config_path, "").unwrap();
        check(&layout, Policy::default(), &mut configured).expect("a repaired configuration did not allow the next check");
        assert_eq!(report_lines(&layout, &configured.id), 1);

        std::fs::write(layout.root().join("config.toml"), "[model]\napi_key = \"private-report-secret\"\n").unwrap();
        let (redactor, _) = state::report_policy(&layout, &outlived).expect("the project fallback policy could not be read");
        assert!(!redactor.redact("private-report-secret").0.contains("private-report-secret"), "the project fallback ignored the data root's user configuration");
        std::fs::write(layout.root().join("config.toml"), "[invalid").unwrap();
        assert!(state::report_policy(&layout, &outlived).is_err(), "the project fallback ignored unreadable user configuration");

        let (outlived_reports, orphan_reports, away_reports) = (report_lines(&layout, &outlived.id), report_lines(&layout, &orphan.id), report_lines(&layout, &away.id));
        let _ = std::fs::remove_dir_all(&root);

        assert!(outlived.status == state::ACTIVE && outlived_reports == 1 && kept_events.iter().any(|(kind, _)| kind == "canary_report"), "a canary stopped watching or reporting when the session that set it ended: {} {outlived_reports} {kept_events:?}", outlived.status);
        assert_eq!(saved.status, state::KILLED, "a canary whose session and project are both gone keeps sampling with no rules to keep its reports by");
        assert!(saved.reason.as_deref().is_some_and(|why| why.contains("nor its project") && why.contains("new canary")), "{:?}", saved.reason);
        assert!(events.iter().any(|(kind, _)| kind == "canary_killed") && events.iter().all(|(kind, _)| kind != "canary_report" && kind != "canary_alert"), "{events:?}");
        assert_eq!(orphan_reports, 0, "a report was written with no project or session rules to redact it by");
        assert!(probed_check.is_ok() && probed_saved.status == state::KILLED, "a web canary stopped by an earlier check, with nothing left to keep its rules, fails every tick instead of its stop being saved: {probed_check:?} {}", probed_saved.status);
        assert!(skipped.is_ok() && away_saved.status == state::KILLED && away_reports == 0, "a canary whose recorded project is gone did not stop: {skipped:?} {} {away_reports}", away_saved.status);
        assert!(away_saved.reason.as_deref().is_some_and(|why| why.contains("project directory is missing")), "{:?}", away_saved.reason);
    }

    fn a_job_canary_on_a_container_this_daemon_never_saw(root: &std::path::Path, layout: &Layout, name: &str, session: &str) -> Canary {
        let log = root.join(format!("{name}.log"));
        std::fs::write(&log, "x\n").unwrap();
        run(layout, Policy::default(), session, None, By::Model, &create_args(name, log.to_str().unwrap())).expect("the control failed: a canary could not be made");
        let mut held = state::find_by_name(layout, None, name).expect("the canary was saved");
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        held.target_type = "job".to_string();
        held.target = format!("{seed:032x}{:08x}{:024x}", std::process::id(), name.len());
        held.completion = vec![CompletionSpec::parse("process_exit").unwrap()];
        state::save(layout, Policy::default(), &held).unwrap();
        held
    }

    fn with_state(layout: &Layout, session: &str, to: crate::session::State) {
        let mut meta = crate::session::Meta::read(layout, session).expect("the session meta");
        meta.state = to;
        meta.write(layout, Policy::default()).expect("the session meta was written");
    }

    #[test]
    fn a_job_canary_whose_container_nothing_will_start_again_is_stopped_once_naming_the_container_and_the_session() {
        let (root, layout) = rig();
        let mut waiting = a_job_canary_on_a_container_this_daemon_never_saw(&root, &layout, "resumable", "s_1");
        with_state(&layout, "s_1", crate::session::State::Detached);
        std::fs::write(layout.session("s_1").join(crate::tools::orchestrate::STOPPED_AT_SHUTDOWN), format!("{}\n", waiting.target)).unwrap();
        let (_, kept) = check(&layout, Policy::default(), &mut waiting).expect("a check");
        assert_eq!(waiting.status, state::ACTIVE, "the control failed: a container a resume will start again stopped its canary: {kept:?}");

        let mut ended = a_job_canary_on_a_container_this_daemon_never_saw(&root, &layout, "ended", "s_2");
        with_state(&layout, "s_2", crate::session::State::Killed);
        let (_, first) = check(&layout, Policy::default(), &mut ended).expect("the first check");
        let (_, second) = check(&layout, Policy::default(), &mut ended).expect("the second check");

        let mut unrecorded = a_job_canary_on_a_container_this_daemon_never_saw(&root, &layout, "unrecorded", "s_3");
        with_state(&layout, "s_3", crate::session::State::Detached);
        let (_, untold) = check(&layout, Policy::default(), &mut unrecorded).expect("a check");
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(ended.status, state::KILLED, "a job canary on a container nothing will start again, its session ended, stays active and unknown for ever: {first:?}");
        let killed: Vec<_> = first.iter().chain(&second).filter(|(kind, _)| kind == "canary_killed").collect();
        assert_eq!(killed.len(), 1, "the session was not told exactly once that the canary was stopped: {first:?} {second:?}");
        let why = killed[0].1["reason"].as_str().unwrap_or_default();
        assert!(why.contains(&ended.target) && why.contains("s_2"), "the stop does not name the container and the session: {why}");
        assert_eq!(killed[0].1["killed_by"], json!("daemon"));
        assert_eq!(unrecorded.status, state::KILLED, "a job canary on a container its detached session holds no record of stays active and unknown for ever: {untold:?}");
    }

    #[test]
    fn a_job_canary_is_stopped_when_the_record_names_other_containers_or_the_session_meta_stays_unreadable() {
        let (root, layout) = rig();
        let mut other = a_job_canary_on_a_container_this_daemon_never_saw(&root, &layout, "named-elsewhere", "s_1");
        with_state(&layout, "s_1", crate::session::State::Detached);
        std::fs::write(layout.session("s_1").join(crate::tools::orchestrate::STOPPED_AT_SHUTDOWN), format!("{}\n", "ab".repeat(32))).unwrap();
        let (_, kept_for_another) = check(&layout, Policy::default(), &mut other).expect("a check");

        let mut fresh = a_job_canary_on_a_container_this_daemon_never_saw(&root, &layout, "fresh-unreadable", "s_2");
        let meta = layout.session("s_2").join("meta.json");
        std::fs::write(&meta, "{").unwrap();
        let while_fresh = check(&layout, Policy::default(), &mut fresh).map(|(_, events)| events).unwrap_or_default();
        let fresh_status = state::load(&layout, &fresh.id).expect("the canary is still saved").status;
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        std::fs::File::options().write(true).open(&meta).unwrap().set_modified(long_ago).unwrap();
        let (_, once_stale) = check(&layout, Policy::default(), &mut fresh).expect("a check");
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(other.status, state::KILLED, "a job canary stays unknown for ever because its session's record names other containers: {kept_for_another:?}");
        assert!(fresh_status == state::ACTIVE && while_fresh.iter().all(|(kind, _)| kind != "canary_killed"), "the control failed: a canary was stopped the moment its session's meta could not be read, before any grace: {while_fresh:?} {fresh_status}");
        assert_eq!(fresh.status, state::KILLED, "a job canary stays unknown for ever because its session's meta stays unreadable: {once_stale:?}");
    }

    #[test]
    fn a_canary_with_a_host_rule_says_what_the_host_reads_now() {
        let (root, layout) = rig();
        let log = root.join("watched.log");
        std::fs::write(&log, "start\n").unwrap();
        let mut asked = create_args("hot_watch", log.to_str().unwrap());
        asked.insert("alert_conditions".into(), json!(["cpu_temperature_above=90", "free_disk_below=1"]));
        let created = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &asked).expect("create");
        let readings = created.result["host_readings_now"].as_object().unwrap_or_else(|| panic!("the creation does not say what the host reads now: {:?}", created.result));
        for metric in ["cpu_temperature_c", "free_disk_bytes"] {
            let reading = &readings[metric];
            assert!(reading.is_number() || reading.as_str().is_some_and(|said| said.starts_with("UNKNOWN")), "{metric}: {reading}");
        }
        assert!(readings["free_disk_bytes"].is_number(), "the control failed: free disk under the data root cannot be read here");
        let plain = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args("plain_watch", log.to_str().unwrap())).expect("create");
        assert!(plain.result.get("host_readings_now").is_none(), "a canary with no host rule is given host readings");
    }

    #[test]
    fn stopping_a_job_settles_its_watch_before_another_poll() {
        let (root, layout) = rig();
        let value = json!({"canary_id":"c_stopped","name":"watched","session":"s_1","target_type":"job","target":"abc123","interval_sec":5,"status":"active","created_at":"","created_unix":1});
        let canary = Canary::from_value(&value).unwrap();
        state::save(&layout, Policy::default(), &canary).unwrap();
        assert!(settle_stopped_job(&layout, Policy::default(), "s_2", "abc123").unwrap().is_empty());
        assert!(state::load(&layout, "c_stopped").unwrap().active());
        let events = settle_stopped_job(&layout, Policy::default(), "s_1", "abc123").unwrap();
        assert_eq!(events.len(), 1);
        let after = state::load(&layout, "c_stopped").unwrap();
        assert_eq!(after.status, COMPLETE);
        assert_eq!(after.final_metrics["alive"], false);
        assert_eq!(after.pending[0]["type"], "canary_complete");
        assert!(settle_stopped_job(&layout, Policy::default(), "s_1", "abc123").unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_canary_control_accepts_its_returned_id_and_keeps_session_scope() {
        let (root, layout) = rig();
        let log = root.join("handles.log");
        std::fs::write(&log, "one\n").unwrap();
        let created = run(&layout, Policy::default(), "s_1", None, By::Model, &create_args("watched", log.to_str().unwrap())).unwrap();
        let id = created.result["canary_id"].as_str().unwrap();
        for action in ["poll", "update", "clear", "kill"] {
            let sent = args(&[("action", json!(action)), ("name", json!(id)), ("interval_sec", json!(10))]);
            assert!(run(&layout, Policy::default(), "s_2", None, By::Model, &sent).is_err());
            run(&layout, Policy::default(), "s_1", None, By::Model, &sent).unwrap();
        }
        let by_name = run(&layout, Policy::default(), "s_1", None, By::Model, &args(&[("action", json!("poll")), ("name", json!("watched"))])).unwrap();
        assert_eq!(by_name.result["status"], KILLED);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn create_then_list_then_kill_is_the_whole_lifecycle() {
        let (root, layout) = rig();
        let log = root.join("build.log");
        std::fs::write(&log, "start\n").unwrap();

        let created = run(
            &layout,
            Policy::default(),
            "s_1",
            Some("builder"),
            By::Agent,
            &create_args("build_watch", log.to_str().unwrap()),
        )
        .expect("create");
        let id = created.result["canary_id"].as_str().unwrap().to_string();
        assert!(id.starts_with("c_"), "{id}");
        assert_eq!(created.result["status"], json!("active"));

        let listed = run(
            &layout,
            Policy::default(),
            "s_1",
            Some("builder"),
            By::Agent,
            &args(&[("action", json!("list"))]),
        )
        .expect("list");
        let rows = listed.result["canaries"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], json!("build_watch"));
        assert_eq!(rows[0]["status"], json!("active"));

        let killed = run(
            &layout,
            Policy::default(),
            "s_1",
            Some("builder"),
            By::Agent,
            &args(&[("action", json!("kill")), ("name", json!("build_watch"))]),
        )
        .expect("kill");
        assert_eq!(killed.result["killed"], json!(true));
        assert_eq!(killed.events.len(), 1);
        assert_eq!(killed.events[0].0, "canary_killed");
        assert_eq!(killed.events[0].1["killed_by"], json!("agent"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_poll_takes_a_real_check_and_produces_a_report_event() {
        let (root, layout) = rig();
        let log = root.join("out.log");
        std::fs::write(&log, "one\ntwo\n").unwrap();
        run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("watch", log.to_str().unwrap()),
        )
        .expect("create");

        let polled = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &args(&[("action", json!("poll")), ("name", json!("watch"))]),
        )
        .expect("poll");
        assert_eq!(polled.result["metrics_snapshot"]["size_bytes"], json!(8));
        assert_eq!(polled.events[0].0, "canary_report");

        let id = state::find_by_name(&layout, None, "watch").unwrap().id;
        let reports = std::fs::read_to_string(state::reports_path(&layout, &id)).unwrap();
        assert_eq!(reports.lines().count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_active_canaries_cannot_share_a_name() {
        let (root, layout) = rig();
        let log = root.join("a.log");
        std::fs::write(&log, "x\n").unwrap();
        run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("dup", log.to_str().unwrap()),
        )
        .expect("first");
        let second = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("dup", log.to_str().unwrap()),
        );
        assert!(second.unwrap_err().contains("already an active canary"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn one_agent_cannot_see_or_kill_another_agents_canary() {
        let (root, layout) = rig();
        let log = root.join("b.log");
        std::fs::write(&log, "x\n").unwrap();
        run(
            &layout,
            Policy::default(),
            "s_1",
            Some("owner"),
            By::Agent,
            &create_args("mine", log.to_str().unwrap()),
        )
        .expect("create");

        let listed = run(
            &layout,
            Policy::default(),
            "s_2",
            Some("ops"),
            By::Agent,
            &args(&[("action", json!("list"))]),
        )
        .expect("list");
        assert!(listed.result["canaries"].as_array().unwrap().is_empty());

        let killed = run(
            &layout,
            Policy::default(),
            "s_2",
            Some("ops"),
            By::Agent,
            &args(&[("action", json!("kill")), ("name", json!("mine"))]),
        );
        assert!(killed.unwrap_err().contains("no canary named"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_update_does_not_answer_updated_over_a_field_it_did_not_apply() {
        let (root, layout) = rig();
        let log = root.join("u.log");
        std::fs::write(&log, "x\n").unwrap();
        run(&layout, Policy::default(), "s_1", None, By::Operator, &create_args("u", log.to_str().unwrap())).expect("create");
        let update = |extra: &[(&str, Value)]| {
            let mut sent = args(&[("action", json!("update")), ("name", json!("u"))]);
            sent.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
            run(&layout, Policy::default(), "s_1", None, By::Operator, &sent)
        };
        let pattern = update(&[("extract_pattern", json!("ERROR")), ("interval_sec", json!(60))])
            .expect_err("an update that could not change the pattern answered updated");
        assert!(pattern.contains("`extract_pattern` cannot be changed") && pattern.contains("Nothing was updated"), "{pattern}");
        let kind = update(&[("target_type", json!("directory"))]).expect_err("an update that could not change the target type answered updated");
        assert!(kind.contains("`target_type` cannot be changed"), "{kind}");
        let held = state::find_by_name(&layout, None, "u").unwrap();
        assert_eq!(held.interval_sec, 5, "a refused update changed the interval anyway");

        update(&[("interval_sec", json!(60)), ("target_type", json!("file"))]).expect("the control failed: an update naming the same target type was refused");
        let held = state::find_by_name(&layout, None, "u").unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(held.interval_sec, 60, "an update answered updated and left the interval as it was");
    }

    #[test]
    fn a_canary_that_cannot_be_read_is_not_answered_as_one_never_created() {
        let (root, layout) = rig();
        let log = root.join("r.log");
        std::fs::write(&log, "x\n").unwrap();
        let control = run(&layout, Policy::default(), "s_1", None, By::Operator, &args(&[("action", json!("poll")), ("name", json!("watched"))]))
            .expect_err("the control failed: a canary nobody created was polled");
        assert!(control.contains("You have not created any"), "the control failed: {control}");
        run(&layout, Policy::default(), "s_1", None, By::Operator, &create_args("watched", log.to_str().unwrap())).expect("create");
        let held = state::find_by_name(&layout, None, "watched").unwrap();
        std::fs::write(state::state_path(&layout, &held.id), "{ torn").unwrap();

        let polled = run(&layout, Policy::default(), "s_1", None, By::Operator, &args(&[("action", json!("poll")), ("name", json!("watched"))]))
            .expect_err("an unreadable canary was polled");
        let listed = run(&layout, Policy::default(), "s_1", None, By::Operator, &args(&[("action", json!("list"))])).expect("list");
        let _ = std::fs::remove_dir_all(&root);
        assert!(!polled.contains("You have not created any"), "a canary that cannot be read was answered as one never created: {polled}");
        assert!(polled.contains("could not be read") && polled.contains("not JSON"), "{polled}");
        assert!(listed.result.get("unreadable").is_some_and(|u| u.to_string().contains("not JSON")), "the list left the unreadable canary out in silence: {:?}", listed.result);
    }

    #[test]
    fn a_kill_records_the_reason_given_and_never_the_target() {
        let (root, layout) = rig();
        let log = root.join("k.log");
        std::fs::write(&log, "x\n").unwrap();
        let kill = |name: &str, extra: &[(&str, Value)]| {
            run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &create_args(name, log.to_str().unwrap())).expect("create");
            let mut sent = args(&[("action", json!("kill")), ("name", json!(name))]);
            sent.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
            let ran = run(&layout, Policy::default(), "s_1", Some("builder"), By::Agent, &sent).expect("kill");
            ran.events[0].1["reason"].as_str().unwrap_or_default().to_string()
        };
        let given = kill("given", &[("reason", json!("the build finished early")), ("target", json!(log.to_str().unwrap()))]);
        let named_target = kill("targeted", &[("target", json!(log.to_str().unwrap()))]);
        let bare = kill("bare", &[]);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(given, "the build finished early", "the reason the agent gave was not the one recorded");
        assert!(!named_target.contains("k.log"), "the canary's target was recorded as the reason it was killed: {named_target}");
        assert_eq!(named_target, "killed by the agent, which gave no reason");
        assert_eq!(bare, "killed by the agent, which gave no reason");
    }

    #[test]
    fn the_target_cannot_be_changed_by_an_update() {
        let (root, layout) = rig();
        let log = root.join("c.log");
        std::fs::write(&log, "x\n").unwrap();
        run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("w", log.to_str().unwrap()),
        )
        .expect("create");

        let moved = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &args(&[
                ("action", json!("update")),
                ("name", json!("w")),
                ("target", json!("/etc/passwd")),
            ]),
        );
        assert!(moved.unwrap_err().contains("target cannot be changed"));

        let retuned = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &args(&[
                ("action", json!("update")),
                ("name", json!("w")),
                ("interval_sec", json!(30)),
            ]),
        )
        .expect("retune");
        assert_eq!(retuned.result["updated"], json!(true));
        assert_eq!(
            state::find_by_name(&layout, None, "w")
                .unwrap()
                .interval_sec,
            30
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_update_cannot_slip_under_the_interval_floor() {
        let (root, layout) = rig();
        let log = root.join("d.log");
        std::fs::write(&log, "x\n").unwrap();
        run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("w", log.to_str().unwrap()),
        )
        .expect("create");
        let sped_up = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &args(&[
                ("action", json!("update")),
                ("name", json!("w")),
                ("interval_sec", json!(1)),
            ]),
        );
        assert!(sped_up.unwrap_err().contains("sub-second polling"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clear_discards_the_reports_and_says_how_many() {
        let (root, layout) = rig();
        let log = root.join("e.log");
        std::fs::write(&log, "x\n").unwrap();
        run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("w", log.to_str().unwrap()),
        )
        .expect("create");
        for _ in 0..2 {
            run(
                &layout,
                Policy::default(),
                "s_1",
                None,
                By::Operator,
                &args(&[("action", json!("poll")), ("name", json!("w"))]),
            )
            .expect("poll");
        }
        let cleared = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &args(&[("action", json!("clear")), ("name", json!("w"))]),
        )
        .expect("clear");
        assert_eq!(cleared.result["cleared"], json!(true));
        assert_eq!(cleared.result["reports_cleared"], json!(2));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_agent_ceiling_is_enforced_at_create() {
        let (root, layout) = rig();
        let log = root.join("f.log");
        std::fs::write(&log, "x\n").unwrap();
        for n in 0..PER_AGENT_LIMIT {
            run(
                &layout,
                Policy::default(),
                "s_1",
                Some("a"),
                By::Agent,
                &create_args(&format!("w{n}"), log.to_str().unwrap()),
            )
            .expect("create");
        }
        let over = run(
            &layout,
            Policy::default(),
            "s_1",
            Some("a"),
            By::Agent,
            &create_args("one_too_many", log.to_str().unwrap()),
        );
        assert!(over.unwrap_err().contains("limit is 10"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_weak_completion_criterion_is_accepted_and_said_to_the_agents_face() {
        let (root, layout) = rig();
        let log = root.join("g.log");
        std::fs::write(&log, "x\n").unwrap();
        let created = run(
            &layout,
            Policy::default(),
            "s_1",
            None,
            By::Operator,
            &create_args("weak", log.to_str().unwrap()),
        )
        .expect("create");
        assert!(
            created.result["warning"]
                .as_str()
                .unwrap()
                .contains("Weak completion criteria"),
            "the agent that declared it has to read it"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_uncompilable_extract_pattern_is_refused_at_creation() {
        let (root, layout) = rig();
        let mut a = create_args("bad", "/tmp/x");
        a.insert("extract_pattern".into(), json!("(unclosed"));
        a.insert("metrics".into(), json!(["pattern_count"]));
        let refused = run(&layout, Policy::default(), "s_1", None, By::Operator, &a);
        assert!(refused.unwrap_err().contains("not a valid regex"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_metric_that_could_never_be_computed_is_refused_at_creation() {
        let (root, layout) = rig();
        let mut a = create_args("wrong", "/tmp/x");
        a.insert("metrics".into(), json!(["http_status"]));
        let refused = run(&layout, Policy::default(), "s_1", None, By::Operator, &a);
        let message = refused.unwrap_err();
        assert!(message.contains("http"), "{message}");
        assert!(
            message.contains("report nothing on every check"),
            "{message}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preflight_names_every_missing_argument_at_once() {
        let err = preflight(&json!({"action": "create"})).unwrap_err();
        for name in ["name", "target_type", "target", "interval_sec"] {
            assert!(err.contains(name), "{err}");
        }
        assert!(preflight(&json!({"action": "list"})).is_ok());
        assert!(preflight(&json!({"action": "poll", "name": "w"})).is_ok());
        assert!(preflight(&json!({"action": "poll"})).is_err());
    }
    #[test]
    fn the_background_canary_interval_floor_is_the_one_the_manual_teaches() {
        for interval in [1, 2, 3, 4] {
            let value = json!({"expected_sec": 60, "interval_sec": interval});
            let refusal = super::job_rules(Some(&value), super::JobFor::Starting).expect_err("an interval below the floor was accepted");
            assert!(refusal.contains("5s floor"), "{refusal}");
        }
        let value = json!({"expected_sec": 60, "interval_sec": 5});
        assert!(super::job_rules(Some(&value), super::JobFor::Starting).is_ok());
        let manual = include_str!("../../../docs/manual.md");
        let bash = manual.split("### Bash").nth(1).unwrap().split("### Process").next().unwrap();
        assert!(bash.contains("`interval_sec` is from 5 seconds to 604800 seconds"), "the background canary manual does not teach its polling floor");
    }

}
