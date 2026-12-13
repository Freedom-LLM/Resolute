#[cfg(test)]
#[path = "../../tests/common/enforcement.rs"]
mod admission_enforcement;

use crate::storage::automations::{Automations, Delivery, RunState};
use crate::storage::perms::Policy;
use crate::storage::stores::{Roots, Store};

use super::log::DaemonLog;
use super::registry::Registry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Fired {
        automation: String,
        run_id: i64,
        session: String,
        delivery: String,
    },
    Refused {
        automation: String,
        run_id: i64,
        why: String,
    },
    Skipped {
        automation: String,
        why: String,
    },
    Delivered {
        automation: String,
        run_id: i64,
        delivery: String,
        destination: String,
        parts: usize,
    },
    Undelivered {
        automation: String,
        run_id: i64,
        why: String,
    },
    Kept {
        automation: String,
        run_id: i64,
        session: String,
    },
}

impl Outcome {
    pub fn line(&self) -> String {
        match self {
            Outcome::Fired {
                automation,
                session,
                delivery,
                ..
            } => format!("automation `{automation}` opened session {session} for {delivery}"),
            Outcome::Refused {
                automation, why, ..
            } | Outcome::Skipped { automation, why } => format!("automation `{automation}` did not start: {why}"),
            Outcome::Delivered {
                automation,
                delivery,
                destination,
                parts,
                ..
            } => format!(
                "automation `{automation}` delivered its result to {destination} \
                 over {delivery} in {parts} message(s)"
            ),
            Outcome::Undelivered {
                automation, why, ..
            } => format!("automation `{automation}` was not delivered: {why}"),
            Outcome::Kept {
                automation,
                session,
                ..
            } => format!(
                "automation `{automation}` finished in session {session} and its \
                 result is kept for the dashboard"
            ),
        }
    }
}

pub fn sweep(
    roots: &Roots,
    policy: Policy,
    registry: &Registry,
    project_path: &str,
    epoch: i64,
    log: Option<&DaemonLog>,
) -> Vec<Outcome> {
    let store = match Automations::at(roots.get(Store::Automations), policy)
        .map(|held| held.keeping_results_in(roots.results_root()))
    {
        Ok(store) => {
            if let Some(log) = log {
                super::log::once_a_change().comes_right(log, &super::cron::automations_about(roots), "automations: the automation store opens again, so automations run again.");
            }
            store
        }
        Err(err) => {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &super::cron::automations_about(roots), format!("automations: {err}"));
            }
            return Vec::new();
        }
    };

    sweep_held_automations(&store, registry, project_path, epoch, log)
}

fn about(store: &Automations, road: &str) -> String {
    format!("automation {road} {}", store.root().display())
}

pub(crate) fn sweep_held_automations(
    store: &Automations,
    registry: &Registry,
    project_path: &str,
    epoch: i64,
    log: Option<&DaemonLog>,
) -> Vec<Outcome> {
    let zone = crate::daemon::settings::operator_zone_of_home(registry.home()).zone;
    let missed = what_was_missed(store, epoch, &zone);
    match store.record_swept(epoch) {
        Ok(()) => {
            if let Some(log) = log {
                super::log::once_a_change().comes_right(log, &about(store, "sweep record"), "automations: the minute each sweep runs can be recorded again.");
            }
            for missed in missed {
                if let (Some(log), Some(said)) = (log, missed.summary.as_ref()) {
                    log.write(said);
                }
                if let Ok(run) = store.open_run(missed.automation_id, missed.at, false) {
                    close(
                        store,
                        log,
                        &missed.automation,
                        run,
                        RunState::Failed,
                        &missed.line,
                        "",
                    );
                }
            }
        }
        Err(err) => {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &about(store, "sweep record"), format!(
                    "automations: the minute this sweep ran could not be recorded, so \
                     what was missed while the schedule was not checked is left for the next \
                     sweep to say: {err}"
                ));
            }
        }
    }

    let due = match store.due_at(epoch, &zone) {
        Ok(due) => {
            if let Some(log) = log {
                super::log::once_a_change().comes_right(log, &about(store, "due list"), "automations: which automations are due can be read again.");
            }
            due
        }
        Err(err) => {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &about(store, "due list"), format!("automations: {err}"));
            }
            return Vec::new();
        }
    };

    let mut outcomes = Vec::new();
    for automation in due {
        if already_fired_this_minute(store, automation.id, epoch) {
            continue;
        }
        if let Some(going) = still_going(store, registry, automation.id) {
            let why = format!(
                "automation `{}` was due at {} and was not started, because its run {} from {} is \
                 still going in session {}; one automation's runs do not overlap",
                automation.name,
                crate::events::clock::iso8601(epoch),
                going.id,
                crate::events::clock::iso8601(going.started_at),
                going.detail.trim()
            );
            if let Some(log) = log {
                log.write(&why);
            }
            if let Ok(run) = store.open_run(automation.id, epoch, false) {
                close(store, log, &automation.name, run, RunState::Failed, &why, "");
            }
            continue;
        }
        match fire(
            store,
            registry,
            project_path,
            &automation,
            epoch,
            false,
            log,
        ) {
            Ok(outcome) => outcomes.push(outcome),
            Err(why) => {
                let why = format!(
                    "automation `{}` was due at {} and did not start: {why}",
                    automation.name,
                    crate::events::clock::iso8601(epoch)
                );
                if let Some(log) = log {
                    log.write(&why);
                }
                if let Ok(run) = store.open_run(automation.id, epoch, false) {
                    close(store, log, &automation.name, run, RunState::Failed, &why, "");
                }
            }
        }
    }

    if let Some(log) = log {
        for outcome in &outcomes {
            log.write(&outcome.line());
        }
    }
    outcomes
}

fn close(
    store: &Automations,
    log: Option<&DaemonLog>,
    automation: &str,
    run_id: i64,
    state: RunState,
    detail: &str,
    result_path: &str,
) -> bool {
    let Err(err) = store.close_run(run_id, state, detail, result_path) else {
        return true;
    };
    if let Some(log) = log {
        log.error(&format!(
            "automation `{automation}` run {run_id} finished and the row recording it \
             could not be closed, so it reads as still running wherever runs are \
             listed: {err}"
        ));
    }
    false
}

pub(crate) fn close_runs_a_stopped_daemon_left(
    store: &Automations,
    log: Option<&DaemonLog>,
) -> usize {
    let Ok(open) = store.runs_from_another_generation() else {
        return 0;
    };
    let mut closed = 0;
    for run in open {
        if !run.detail.trim().is_empty() {
            continue;
        }
        let name = store
            .get(run.automation_id)
            .map(|automation| automation.name)
            .unwrap_or_else(|_| format!("#{}", run.automation_id));
        let why = format!(
            "automation `{name}` run {} was starting when the daemon stopped, before it had \
             a session to run in, so it did not run and is not started again",
            run.id
        );
        if let Some(log) = log {
            log.write(&why);
        }
        close(store, log, &name, run.id, RunState::Failed, &why, &run.result_path);
        closed += 1;
    }
    closed
}

pub fn fire(
    store: &Automations,
    registry: &Registry,
    project_path: &str,
    automation: &crate::storage::automations::Automation,
    epoch: i64,
    on_request: bool,
    log: Option<&DaemonLog>,
) -> Result<Outcome, String> {
    let _entry = registry.admit_automation(store, project_path, automation.id, epoch, on_request)?;
    let admission = crate::storage::lock::exclusive(&store.root().join("run-admission"));
    if !admission.was_taken() {
        return Err(run_admission_refused(&admission, store.root(), "it did not start"));
    }
    let current = match store.get(automation.id) {
        Ok(current) if current.enabled || on_request => current,
        Ok(current) => return Ok(Outcome::Skipped {
            automation: current.name,
            why: "It was disabled while this ran, so no run was opened. The operator enables it again if another run is intended.".into(),
        }),
        Err(crate::storage::automations::Error::NotFound { .. }) => return Ok(Outcome::Skipped {
            automation: automation.name.clone(),
            why: "It was removed while this ran, so no run was opened. The operator creates it again if another run is intended.".into(),
        }),
        Err(why) => return Err(format!("The current automation could not be read, so no run was started: {why}. The operator repairs the automation store and retries.")),
    };
    let automation = &current;
    let going = still_going(store, registry, automation.id);
    let run_id = match store.open_run(automation.id, epoch, on_request) {
        Ok(run_id) => run_id,
        Err(err) => {
            let why = format!(
                "automation `{}` could not be given a run to record, so it did not start: {err}",
                automation.name
            );
            if let Some(log) = log {
                log.error(&why);
            }
            return Err(why);
        }
    };
    if let Some(going) = going {
        let why = format!("automation `{}` did not start because its run {} is still going in session {}; one automation's runs do not overlap", automation.name, going.id, going.detail.trim());
        close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
        return Ok(Outcome::Refused { automation: automation.name.clone(), run_id, why });
    }
    if Delivery::parse(&automation.delivery).is_none() {
        let why = undeliverable(&automation.delivery);
        close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
        return Ok(Outcome::Refused { automation: automation.name.clone(), run_id, why });
    }
    if let Some(why) = where_it_runs_is_gone(project_path) {
        close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
        return Ok(Outcome::Refused { automation: automation.name.clone(), run_id, why });
    }
    let folder = match automation_project(project_path, registry.home(), true) {
        Ok(folder) => folder,
        Err(why) => {
            close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
            return Ok(Outcome::Refused { automation: automation.name.clone(), run_id, why });
        }
    };
    let Some(project_path) = folder.to_str() else {
        let why = "Automation working folder is not valid UTF-8.".to_string();
        close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
        return Ok(Outcome::Refused { automation: automation.name.clone(), run_id, why });
    };
    let config = match crate::config::load_for_cwd(std::path::Path::new(project_path)) {
        Ok(config) => config,
        Err(_) => {
            let why = format!(
                "Automation did not start because the configuration of its project at \
                 {project_path} does not load, so what it holds back from the audit log is \
                 not known. `resolute config check` run in {project_path} names the line."
            );
            close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
            return Ok(Outcome::Refused { automation: automation.name.clone(), run_id, why });
        }
    };
    let redactor = crate::sandbox::redaction::from_config(Some(&config));
    let mut audit_automation = automation.clone();
    let (name, changed) = redactor.redact(&automation.name);
    if changed.count > 0 {
        audit_automation.name = format!("{name}-{}", automation.id);
    }

    Ok(
        match registry.start_in_mode(
            project_path,
            Some(automation.instructions.clone()),
            Some(automation.mode.trim().to_string()).filter(|mode| !mode.is_empty()),
        ) {
            Ok(session) => {
                let record = redactor.redact(&transcript(automation, epoch, &session, &crate::daemon::settings::operator_zone_of_home(registry.home()).name)).0;
                if let Err(err) = store.write_run_audit_copy(run_id, &audit_automation, epoch, &record)
                    && let Some(log) = log { log.error(&format!("Automation result could not be written and indexed: {err}. Its session log remains the record of the run.")); }
                if let Err(err) = store.note_session(run_id, &session) {
                    let why = format!(
                        "automation `{}` opened session {session} and the run it belongs to \
                         could not be marked with it, so its result will not be delivered; the \
                         session's own log is the record of what it did. Check free space and \
                         permissions on the automation store, then run the automation again: {err}",
                        automation.name
                    );
                    if let Some(log) = log {
                        log.error(&why);
                    }
                    close(store, log, &automation.name, run_id, RunState::Failed, &why, "");
                }
                let layout = crate::storage::Layout::at(registry.home());
                let named = super::marks::Marks::load(super::marks::marks_file(&layout))
                    .set_label(&session, &audit_automation.name, registry.session_file_policy());
                if let Err(err) = named
                    && let Some(log) = log {
                        log.error(&format!(
                            "automation `{}` opened session {session} and could not name it \
                             after itself, so the rail shows it by its directory: {err}",
                            automation.name
                        ));
                    }
                registry.sessions_changed();
                Outcome::Fired {
                    automation: automation.name.clone(),
                    run_id,
                    session,
                    delivery: automation.delivery.clone(),
                }
            }
            Err(why) => {
                let why = redactor.redact(&why).0;
                let record = redactor.redact(&refusal_record(automation, epoch, &why, &crate::daemon::settings::operator_zone_of_home(registry.home()).name)).0;
                let path = store
                    .write_run_audit_copy(run_id, &audit_automation, epoch, &record)
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|err| {
                        if let Some(log) = log { log.error(&format!("Automation result could not be written and indexed: {err}. Its session log remains the record of the run.")); }
                        String::new()
                    });
                close(
                    store,
                    log,
                    &automation.name,
                    run_id,
                    RunState::Failed,
                    &why,
                    &path,
                );
                Outcome::Refused {
                    automation: automation.name.clone(),
                    run_id,
                    why,
                }
            }
        },
    )
}

pub fn on_request(
    roots: &Roots,
    policy: Policy,
    registry: &Registry,
    project_path: &str,
    id: i64,
    epoch: i64,
    log: Option<&DaemonLog>,
) -> Result<Outcome, crate::refusal::Refusal> {
    let store = Automations::at(roots.get(Store::Automations), policy)
        .map(|held| held.keeping_results_in(roots.results_root()))
        .map_err(|err| match err {
            crate::storage::automations::Error::Invalid(why) => crate::refusal::Refusal::of_the_caller(why),
            other => super::operators_file::or_the_daemons(
                &[&roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)],
                crate::refusal::Refusal::of_the_daemon(other.to_string()),
            ),
        })?;
    let automation = store
        .get(id)
        .map_err(|err| crate::refusal::Refusal::of_the_caller(err.to_string()))?;
    let outcome = fire(
        &store,
        registry,
        project_path,
        &automation,
        epoch,
        true,
        log,
    )
    .map_err(crate::refusal::Refusal::of_the_daemon)?;
    if let Some(log) = log {
        log.write(&outcome.line());
    }
    Ok(outcome)
}

pub fn deliver(
    roots: &Roots,
    policy: Policy,
    registry: &Registry,
    layout: &crate::storage::Layout,
    config: Option<&crate::config::Config>,
    log: Option<&DaemonLog>,
) -> Vec<Outcome> {
    let store = match Automations::at(roots.get(Store::Automations), policy)
        .map(|held| held.keeping_results_in(roots.results_root()))
    {
        Ok(store) => store,
        Err(err) => {
            if let Some(log) = log {
                log.error(&format!("automations: finished runs could not be delivered: {err}"));
            }
            return Vec::new();
        }
    };
    deliver_held_automations(&store, registry, layout, config, log)
}

pub(crate) fn deliver_held_automations(
    store: &Automations,
    registry: &Registry,
    layout: &crate::storage::Layout,
    config: Option<&crate::config::Config>,
    log: Option<&DaemonLog>,
) -> Vec<Outcome> {
    let claim = crate::storage::lock::exclusive_within(&store.root().join("automation-delivery.claim"), std::time::Duration::ZERO);
    if !claim.was_taken() {
        if claim.refused_kind() != std::io::ErrorKind::TimedOut
            && let Some(log) = log
        {
            super::log::once_a_change().goes_wrong(log, &about(store, "delivery claim"), "Automation results remain held because their delivery claim could not be opened. Repair the automation store permissions before retrying.".to_string());
        }
        return Vec::new();
    }
    if let Some(log) = log {
        super::log::once_a_change().comes_right(log, &about(store, "delivery claim"), "automations: the delivery claim opens again, so held results are delivered again.");
    }
    let open = match store.runs_still_open() {
        Ok(open) => {
            if let Some(log) = log {
                super::log::once_a_change().comes_right(log, &about(store, "open runs"), "automations: which runs are still open can be read again.");
            }
            open
        }
        Err(err) => {
            if let Some(log) = log {
                super::log::once_a_change().goes_wrong(log, &about(store, "open runs"), format!(
                    "automations: which runs are still open could not be read, so none was \
                     delivered this time: {err}"
                ));
            }
            return Vec::new();
        }
    };

    let mut outcomes = Vec::new();
    for run in open {
        let session = run.detail.trim().to_string();
        if session.is_empty() || registry.status(&session).is_ok_and(|row| row["worker_running"] == true) {
            continue;
        }
        let Ok(automation) = store.get(run.automation_id) else {
            continue;
        };
        if let Some(kept) = session.strip_prefix(KEEPING) {
            let held = std::fs::read_to_string(&run.result_path).is_ok_and(|copy| copy.contains("\n## Result\n"));
            let outcome = match held {
                true => {
                    close(store, log, &automation.name, run.id, RunState::Delivered, kept, &run.result_path);
                    Outcome::Kept { automation: automation.name.clone(), run_id: run.id, session: kept.to_string() }
                }
                false => {
                    let why = format!(
                        "the run finished, but its result is not in its copy at {}; check that this account may write to {}",
                        run.result_path, run.result_path
                    );
                    close(store, log, &automation.name, run.id, RunState::Failed, &why, &run.result_path);
                    Outcome::Undelivered { automation: automation.name.clone(), run_id: run.id, why }
                }
            };
            outcomes.push(outcome);
            continue;
        }
        if let Some((parts, sent)) = session.strip_prefix(SENT).and_then(|rest| rest.split_once(':')) {
            close(store, log, &automation.name, run.id, RunState::Delivered, sent, &run.result_path);
            outcomes.push(Outcome::Delivered {
                automation: automation.name.clone(),
                run_id: run.id,
                delivery: automation.delivery.clone(),
                destination: automation.destination.clone(),
                parts: parts.parse().unwrap_or_default(),
            });
            continue;
        }
        if let Some(sending) = session.strip_prefix(SENDING) {
            let why = format!(
                "the daemon stopped while this run's result from session {sending} was being \
                 sent over {} to {}, so whether it arrived is not known; it is not sent again",
                automation.delivery, automation.destination
            );
            close(store, log, &automation.name, run.id, RunState::Failed, &why, &run.result_path);
            outcomes.push(Outcome::Undelivered { automation: automation.name.clone(), run_id: run.id, why });
            continue;
        }
        let Some(delivery) = Delivery::parse(&automation.delivery) else {
            let why = undeliverable(&automation.delivery);
            close(
                store,
                log,
                &automation.name,
                run.id,
                RunState::Failed,
                &why,
                &run.result_path,
            );
            outcomes.push(Outcome::Undelivered {
                automation: automation.name.clone(),
                run_id: run.id,
                why,
            });
            continue;
        };
        if let Some(why) = parked_on_a_question(layout, &session) {
            close(
                store,
                log,
                &automation.name,
                run.id,
                RunState::Parked,
                &why,
                &run.result_path,
            );
            outcomes.push(Outcome::Undelivered {
                automation: automation.name.clone(),
                run_id: run.id,
                why,
            });
            continue;
        }
        if let Some(why) = did_not_finish(layout, &session) {
            close(store, log, &automation.name, run.id, RunState::Failed, &why, &run.result_path);
            outcomes.push(Outcome::Undelivered { automation: automation.name.clone(), run_id: run.id, why });
            continue;
        }
        let outcome = match said_by(layout, &session) {
            Err(why) => {
                close(
                    store,
                    log,
                    &automation.name,
                    run.id,
                    RunState::Failed,
                    &why,
                    &run.result_path,
                );
                Outcome::Undelivered {
                    automation: automation.name.clone(),
                    run_id: run.id,
                    why,
                }
            }
            Ok(None) => {
                let why = format!(
                    "session {session} finished without a model turn to send, so \
                     there is nothing this run could deliver"
                );
                close(
                    store,
                    log,
                    &automation.name,
                    run.id,
                    RunState::Failed,
                    &why,
                    &run.result_path,
                );
                Outcome::Undelivered {
                    automation: automation.name.clone(),
                    run_id: run.id,
                    why,
                }
            }
            Ok(Some(_)) if delivery.platform().is_none() && store.note_session(run.id, &format!("{KEEPING}{session}")).is_err() => {
                Outcome::Undelivered {
                    automation: automation.name.clone(),
                    run_id: run.id,
                    why: "this run could not be recorded as being kept, so its result was not kept; it is kept \
                          once the record can be written, and never more than once"
                        .to_string(),
                }
            }
            Ok(Some(said)) if delivery.platform().is_none() => match keep_the_result(store, &run.result_path, &said, config, log) {
                Ok(()) => {
                    close(
                        store,
                        log,
                        &automation.name,
                        run.id,
                        RunState::Delivered,
                        &session,
                        &run.result_path,
                    );
                    Outcome::Kept {
                        automation: automation.name.clone(),
                        run_id: run.id,
                        session: session.clone(),
                    }
                }
                Err(err) => {
                    let why = format!("the run finished, but its result could not be kept at {}: {err}; check that this account may write to {}", run.result_path, run.result_path);
                    close(
                        store,
                        log,
                        &automation.name,
                        run.id,
                        RunState::Failed,
                        &why,
                        &run.result_path,
                    );
                    Outcome::Undelivered {
                        automation: automation.name.clone(),
                        run_id: run.id,
                        why,
                    }
                }
            },
            Ok(Some(_)) if store.note_session(run.id, &format!("{SENDING}{session}")).is_err() => {
                Outcome::Undelivered {
                    automation: automation.name.clone(),
                    run_id: run.id,
                    why: "this run could not be recorded as sent, so it was not sent; it is sent \
                          once the record can be written, and never more than once"
                        .to_string(),
                }
            }
            Ok(Some(body)) => match send(delivery, &automation.destination, &body, config) {
                Ok(parts) => {
                    let _ = keep_the_result(store, &run.result_path, &body, config, log);
                    if let Err(err) = store.note_session(run.id, &format!("{SENT}{parts}:{session}"))
                        && let Some(log) = log
                    {
                        log.error(&format!(
                            "automation `{}` run {} was sent and could not be recorded as sent, so if its row \
                             cannot be closed either it reads as not known to have arrived: {err}",
                            automation.name, run.id
                        ));
                    }
                    close(store, log, &automation.name, run.id, RunState::Delivered, &session, &run.result_path);
                    Outcome::Delivered {
                        automation: automation.name.clone(),
                        run_id: run.id,
                        delivery: automation.delivery.clone(),
                        destination: automation.destination.clone(),
                        parts,
                    }
                }
                Err(why) => {
                    close(
                        store,
                        log,
                        &automation.name,
                        run.id,
                        RunState::Failed,
                        &why,
                        &run.result_path,
                    );
                    Outcome::Undelivered {
                        automation: automation.name.clone(),
                        run_id: run.id,
                        why,
                    }
                }
            },
        };
        outcomes.push(outcome);
    }

    if let Some(log) = log {
        for outcome in &outcomes {
            log.write(&outcome.line());
        }
    }
    outcomes
}

pub const SENDING: &str = "sending:";
pub const KEEPING: &str = "keeping:";
pub const SENT: &str = "sent:";

pub(crate) fn mode_for_next_run(data_root: &std::path::Path) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|why| format!("Automation working folder could not be read: {why}"))?;
    let project = automation_project(&cwd.to_string_lossy(), data_root, false)?;
    let config = crate::config::load_for_cwd(&project).map_err(|why| format!("Automation configuration could not be read: {why}"))?;
    let mode = config.get("default_mode").and_then(|entry| entry.node.as_str()).unwrap_or("none");
    if mode.is_empty() || mode.eq_ignore_ascii_case("none") { return Ok("none".to_string()); }
    let layout = crate::storage::Layout::at(data_root).as_configured(Some(&config));
    match crate::context::load::modes(&layout).iter().any(|installed| installed.name == mode) {
        true => Ok(mode.to_string()),
        false => Ok(format!("none (default_mode `{mode}` is not installed)")),
    }
}

fn automation_project(project: &str, data_root: &std::path::Path, create: bool) -> Result<std::path::PathBuf, String> {
    let project = std::path::Path::new(project).canonicalize().map_err(|why| format!("Automation working folder could not be read: {why}"))?;
    let data_root = data_root.canonicalize().map_err(|why| format!("Automation data root could not be read: {why}"))?;
    let home = std::env::var_os("HOME").and_then(|home| std::path::PathBuf::from(home).canonicalize().ok());
    let safe = |folder: &std::path::Path| {
        home.as_deref() != Some(folder)
            && !folder.starts_with(&data_root)
            && !data_root.starts_with(folder)
            && !crate::sandbox::spawn::would_show_resolute_home(folder)
    };
    if safe(&project) {
        return Ok(project);
    }
    let folder = data_root.parent().ok_or_else(|| "Automation needs a working folder outside Resolute's home.".to_string())?.join("resolute-automation-work");
    if create {
        std::fs::create_dir_all(&folder).map_err(|why| format!("Automation working folder could not be created: {why}"))?;
    }
    let folder = match folder.canonicalize() {
        Ok(folder) => folder,
        Err(why) if !create && why.kind() == std::io::ErrorKind::NotFound => folder,
        Err(why) => return Err(format!("Automation working folder could not be read: {why}")),
    };
    if !safe(&folder) {
        return Err("Automation working folder exposes Resolute's home. Select a narrower directory and restart the daemon there.".to_string());
    }
    Ok(folder)
}

fn where_it_runs_is_gone(project_path: &str) -> Option<String> {
    let said = match project_path.trim() {
        "" => "the daemon could not read the directory it was started in".to_string(),
        held if !std::path::Path::new(held).exists() => format!("{held}, the directory the daemon was started in, is gone"),
        _ => return None,
    };
    Some(format!(
        "Automation did not start: an automation runs in the directory the daemon was started \
         in, and {said}. Start the daemon again from a directory that exists, or through its \
         service. A home directory is replaced by a narrower automation working folder."
    ))
}

fn the_state_its_log_records(layout: &crate::storage::Layout, session: &str) -> Option<crate::session::state::State> {
    let log = crate::events::log::EventLog::open(
        layout,
        session,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .ok()?;
    crate::session::replay_state(&log.read_all().ok()?)
}

fn did_not_finish(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    why_it_did_not_finish(layout, session).map(|why| saying_whether_the_log_was_partial(layout, session, why))
}

fn why_it_did_not_finish(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    let Some(mut meta) = crate::session::Meta::read(layout, session) else {
        return Some(format!(
            "session {session}'s state could not be read, so whether it finished its work \
             is not known and nothing it said was sent as a result"
        ));
    };
    if let Some(logged) = the_state_its_log_records(layout, session) {
        meta.state = logged;
    }
    let reason = last_reason(layout, session);
    if meta.state == crate::session::state::State::Completed {
        return (reason.as_deref() == Some(crate::session::state::Reason::OperatorEnd.as_str())).then(|| {
            format!(
                "session {session} was ended by the operator before it finished its work, so \
                 nothing it said was sent as a result"
            )
        });
    }
    let why = reason
        .as_deref()
        .and_then(crate::session::state::Reason::parse)
        .and_then(crate::session::state::Reason::as_a_cause)
        .map(|cause| format!(" {cause}"))
        .unwrap_or_default();
    Some(match meta.state {
        crate::session::state::State::Detached => format!(
            "session {session} was left detached when the daemon stopped and never finished \
             its work, so nothing it said was sent as a result"
        ),
        state => format!(
            "session {session} ended {}{why} without finishing its work, so nothing it said \
             was sent as a result",
            state.as_str()
        ),
    })
}

fn last_reason(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    let log = crate::events::log::EventLog::open(
        layout,
        session,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .ok()?;
    let events = log.read_all().ok()?;
    events
        .iter()
        .rev()
        .find(|event| event.event_type == "session_state_change")
        .and_then(|event| event.payload.get("reason").and_then(|v| v.as_str()))
        .map(str::to_string)
}

fn keep_the_result(store: &Automations, path: &str, said: &str, config: Option<&crate::config::Config>, log: Option<&DaemonLog>) -> Result<(), String> {
    if path.trim().is_empty() {
        return Ok(());
    }
    let path = std::path::Path::new(path);
    let append = (|| -> Result<(), String> {
        let guard = crate::storage::lock::exclusive(&store.root().join("result-writes"));
        if !guard.was_taken() {
            return Err("cannot lock automation results for appending; retry when the store is writable".into());
        }
        let held = crate::storage::atomic::read_regular_text(path).map_err(|err| err.to_string())?;
        #[cfg(test)]
        tests::pause_after_result_read();
        let said = crate::sandbox::redaction::from_config(config).redact(said).0;
        let body = format!("{}\n## Result\n\n{}\n", held.trim_end(), said.trim_end());
        crate::storage::atomic::write_replace(
            path,
            body.as_bytes(),
            crate::storage::perms::Policy::configured_for_operator(),
            crate::storage::perms::Class::Data,
        ).map_err(|err| err.to_string())
    })();
    if let Err(err) = &append
        && let Some(log) = log {
            log.error(&format!(
                "the result of a finished automation run could not be added to its copy at {}: {err}",
                path.display()
            ));
        }
    append
}

pub(crate) fn undeliverable(delivery: &str) -> String {
    format!(
        "`{delivery}` is not a delivery channel this build can send over, so this \
         automation's work reaches nobody. Set its delivery to one of {} in the \
         Automations panel.",
        Delivery::accepted()
    )
}

pub(crate) fn parked_on_a_question(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    what_it_is_parked_on(layout, session).map(|why| saying_whether_the_log_was_partial(layout, session, why))
}

fn what_it_is_parked_on(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    if ended_for(layout, session, "permission_unanswered") {
        return Some(format!("session {session}'s permission question reached the operator's question_timeout_minutes window unanswered. The call did not run. The operator can inspect `resolute log {session}` and restart the automation to answer its next question."));
    }
    if ended_for(layout, session, crate::sandbox::grants::UNATTENDED_PERMISSION_UNANSWERED) {
        return Some(format!(
            "session {session} asked for permission to use a tool and no one was \
             attached to answer, so the call did not run and there is nothing to \
             deliver. Give this automation a standing grant for the tools it needs, \
             or run the same work interactively once and answer the question there."
        ));
    }
    let state = the_state_its_log_records(layout, session).or_else(|| crate::session::Meta::read(layout, session).map(|meta| meta.state))?;
    match state {
        crate::session::state::State::WaitingUserInput
        | crate::session::state::State::WaitingPermission => Some(format!(
            "session {session} stopped on a question nobody was there to answer, so \
             it did not finish the work and there is nothing to deliver"
        )),
        _ => None,
    }
}

fn ended_for(layout: &crate::storage::Layout, session: &str, reason: &str) -> bool {
    let Ok(log) = crate::events::log::EventLog::open(
        layout,
        session,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    ) else {
        return false;
    };
    let Ok(events) = log.read_all() else {
        return false;
    };
    events.iter().rev().any(|event| {
        (event.event_type == "tool_result" && event.payload.get("error").and_then(|v| v.as_str()) == Some(reason))
            || (event.event_type == "session_state_change"
            && event.payload.get("reason").and_then(|v| v.as_str()) == Some(reason))
            || (event.event_type == "error"
                && event
                    .payload
                    .get("context")
                    .and_then(|context| context.get("cause"))
                    .and_then(|v| v.as_str())
                    == Some(reason))
    })
}

pub fn said_by(layout: &crate::storage::Layout, session: &str) -> Result<Option<String>, String> {
    let unreadable = |err: &dyn std::fmt::Display| {
        format!("session {session}'s log could not be read, so what it said is not known and nothing was sent: {err}")
    };
    let log = crate::events::log::EventLog::open(
        layout,
        session,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .map_err(|err| unreadable(&err))?;
    let events = log.read_all().map_err(|err| unreadable(&err))?;
    let cut = events
        .iter()
        .rev()
        .find(|event| event.event_type == "model_turn")
        .and_then(|last| crate::session::live::what_cut_the_answer(&last.payload));
    let partial = log.reading_notice(session);
    for event in events.iter().rev().filter(|event| event.event_type == "model_turn") {
        let said = log.content(event).map_err(|err| unreadable(&err))?;
        if let Some(text) = said.filter(|text| !text.trim().is_empty()) {
            let text = match cut {
                Some(cut) => format!("{cut}\n\n{text}"),
                None => text,
            };
            return Ok(Some(match partial {
                Some(partial) => format!("{partial}\n\n{text}"),
                None => text,
            }));
        }
    }
    Ok(None)
}

fn partial(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    let log = crate::events::log::EventLog::open(
        layout,
        session,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .ok()?;
    log.read_all().ok()?;
    log.reading_notice(session)
}

fn saying_whether_the_log_was_partial(layout: &crate::storage::Layout, session: &str, why: String) -> String {
    match partial(layout, session) {
        Some(partial) => format!("{}. {partial}", why.trim_end_matches('.')),
        None => why,
    }
}

fn send(
    delivery: Delivery,
    destination: &str,
    body: &str,
    config: Option<&crate::config::Config>,
) -> Result<usize, String> {
    let platform = delivery
        .platform()
        .ok_or_else(|| format!("`{delivery}` is not sent anywhere and cannot be delivered."))?;
    crate::daemon::platforms::deliver_to(platform, config, destination, body).map_err(|undelivered| undelivered.to_string())
}

struct Missed {
    automation_id: i64,
    automation: String,
    at: i64,
    line: String,
    summary: Option<String>,
}

const MISSED_ROWS_AT_MOST: usize = 100;

const AS_FAR_BACK_AS_A_MISS_IS_WORTH_SAYING: i64 = 7 * 24 * 60 * 60;

fn what_was_missed(store: &Automations, epoch: i64, zone: &jiff::tz::TimeZone) -> Vec<Missed> {
    let Ok(Some(last)) = store.swept_at() else {
        return Vec::new();
    };
    let from = last.max(epoch - AS_FAR_BACK_AS_A_MISS_IS_WORTH_SAYING);
    if from >= epoch {
        return Vec::new();
    }
    let Ok(automations) = store.list() else {
        return Vec::new();
    };
    let mut missed = Vec::new();
    for automation in automations.into_iter().filter(|a| a.enabled) {
        let mut times: Vec<i64> = Vec::new();
        let mut at = from - from.rem_euclid(60);
        let ran: std::collections::HashSet<i64> = store
            .runs(Some(automation.id), 500)
            .unwrap_or_default()
            .iter()
            .take_while(|run| run.started_at >= at)
            .filter(|run| !run.was_test)
            .map(|run| run.started_at.div_euclid(60))
            .collect();
        while at < epoch - epoch.rem_euclid(60) {
            if crate::storage::cronreading::fires_at_in(&automation.cron, at, zone) && !ran.contains(&at.div_euclid(60)) {
                times.push(at);
            }
            at += 60;
        }
        let Some(first) = times.first().copied() else {
            continue;
        };
        let last_missed = times.last().copied().unwrap_or(first);
        let older = times.len().saturating_sub(MISSED_ROWS_AT_MOST);
        let cut_at_a_week = last + 60 < epoch - AS_FAR_BACK_AS_A_MISS_IS_WORTH_SAYING;
        let summary = format!(
            "automation `{}` was due {} time(s) between {} and {}, and the schedule was not \
             checked in that time or the daemon stopped before starting them (the cause of the gap was not recorded), so none of them started.{}",
            automation.name,
            times.len(),
            crate::events::clock::iso8601(first),
            crate::events::clock::iso8601(last_missed),
            if cut_at_a_week {
                format!(
                    " The schedule was last checked at {}; times more than seven days ago are not counted.",
                    crate::events::clock::iso8601(last)
                )
            } else {
                String::new()
            },
        );
        for (n, at) in times.iter().copied().enumerate().skip(older) {
            let mut line = format!(
                "automation `{}` was due at {} and did not start: the schedule was not checked \
                 then, or the daemon stopped before starting it; whether the scheduler was delayed, the daemon stopped, or the clock advanced was not recorded.",
                automation.name,
                crate::events::clock::iso8601(at)
            );
            if n == older && older > 0 {
                line.push_str(&format!(
                    " It was also due {older} earlier time(s) from {}; those are counted in the daemon log and not listed here.",
                    crate::events::clock::iso8601(first)
                ));
            }
            if n == older && cut_at_a_week {
                line.push_str(&format!(
                    " The schedule was last checked at {}; times more than seven days ago are not counted.",
                    crate::events::clock::iso8601(last)
                ));
            }
            missed.push(Missed {
                automation_id: automation.id,
                automation: automation.name.clone(),
                at,
                line,
                summary: (at == last_missed).then(|| summary.clone()),
            });
        }
    }
    missed
}

fn run_admission_refused(admission: &crate::storage::lock::Guard, root: &std::path::Path, so: &str) -> String {
    match admission.refused_kind() {
        std::io::ErrorKind::TimedOut => format!(
            "Another automation run was being started or removed for the whole {}s this waited, so {so}. Retry in a moment.",
            crate::storage::lock::LOCK_WAIT.as_secs()
        ),
        kind => format!(
            "Automation run admission could not be locked ({kind}), so {so}. The account the daemon runs as must be able to write {}; fix that, then retry.",
            root.display()
        ),
    }
}

pub(crate) struct EndedForTheDelete {
    _no_run_starts: crate::storage::lock::Guard,
    pub(crate) sessions: Vec<String>,
}

const A_TOLD_SESSION_ENDS_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

pub(crate) fn a_delete_ends_the_run_it_removes(
    roots: &Roots,
    policy: Policy,
    registry: &Registry,
    store: Store,
    action: &str,
    args: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<EndedForTheDelete>, String> {
    let Some(id) = args.get("id").and_then(serde_json::Value::as_i64).filter(|_| store == Store::Automations && action == "delete") else {
        return Ok(None);
    };
    let automations = Automations::at(roots.get(Store::Automations), policy)
        .map(|held| held.keeping_results_in(roots.results_root()))
        .map_err(|err| err.to_string())?;
    let admission = crate::storage::lock::exclusive(&automations.root().join("run-admission"));
    if !admission.was_taken() {
        return Err(run_admission_refused(&admission, automations.root(), "nothing was removed"));
    }
    let name = automations.get(id).map(|automation| automation.name).unwrap_or_else(|_| id.to_string());
    let mut sessions = Vec::new();
    while let Some(going) = still_going(&automations, registry, id) {
        let session = going.detail.trim().to_string();
        let because = format!("its automation `{name}` was removed");
        let ended = match sessions.contains(&session) {
            true => Err(format!("Session {session} still reads as running after it was told to stop.")),
            false => registry.kill_saying(&session, false, Some(&because)).map(|_| ()),
        };
        if let Err(why) = ended {
            return Err(format!(
                "Automation `{name}` is running in session {session}, and that session could not be ended: {why} {} End it with `resolute kill {session}`, then remove the automation.",
                what_the_delete_ended(&name, &sessions.iter().filter(|ended| **ended != session).cloned().collect::<Vec<_>>())
            ));
        }
        let told_at = std::time::Instant::now();
        let still_running = || registry.status(&session).is_ok_and(|row| row["worker_running"] == true);
        while told_at.elapsed() < A_TOLD_SESSION_ENDS_WITHIN && still_running() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if still_running() {
            return Err(format!(
                "Automation `{name}` was running in session {session}, which was told to stop and has not ended within {} seconds. {} End it with `resolute kill {session}`, then remove the automation again.",
                A_TOLD_SESSION_ENDS_WITHIN.as_secs(),
                what_the_delete_ended(&name, &sessions)
            ));
        }
        crate::daemon::log::note(
            &crate::storage::Layout::at(registry.home()),
            &format!("session={session} ended because its automation `{name}` (id {id}) was removed while the run was going"),
        );
        sessions.push(session);
    }
    Ok(Some(EndedForTheDelete { _no_run_starts: admission, sessions }))
}

fn what_the_delete_ended(name: &str, ended: &[String]) -> String {
    match ended {
        [] => "The automation was not removed.".to_string(),
        [one] => format!("Its run in session {one} was ended; the automation `{name}` itself was not removed."),
        many => format!("Its runs in sessions {} were ended; the automation `{name}` itself was not removed.", many.join(", ")),
    }
}

fn still_going(
    store: &Automations,
    registry: &Registry,
    automation_id: i64,
) -> Option<crate::storage::automations::Run> {
    store.runs_still_open().ok()?.into_iter().find(|run| {
        let session = run.detail.trim();
        run.automation_id == automation_id
            && !session.is_empty()
            && !session.starts_with(SENDING)
            && !session.starts_with(KEEPING)
            && !session.starts_with(SENT)
            && registry.status(session).is_ok_and(|row| row["worker_running"] == true)
    })
}

fn already_fired_this_minute(store: &Automations, automation_id: i64, epoch: i64) -> bool {
    let minute = epoch.div_euclid(60);
    store
        .runs(Some(automation_id), 500)
        .unwrap_or_default()
        .iter()
        .take_while(|run| run.started_at.div_euclid(60) >= minute)
        .any(|run| !run.was_test && run.started_at.div_euclid(60) == minute)
}

fn transcript(
    automation: &crate::storage::automations::Automation,
    epoch: i64,
    session: &str,
    zone: &str,
) -> String {
    format!(
        "# {}\n\n\
         - Fired: {}\n\
         - Schedule: {} (`{}`)\n\
         - Delivery: {}\n\
         - Session: {session}\n\n\
         ## Instructions\n\n{}\n",
        automation.name,
        crate::events::clock::iso8601(epoch),
        crate::storage::cronreading::sentence_in(&automation.cron, zone),
        automation.cron,
        automation.delivery,
        automation.instructions,
    )
}

fn refusal_record(
    automation: &crate::storage::automations::Automation,
    epoch: i64,
    why: &str,
    zone: &str,
) -> String {
    format!(
        "# {}\n\n\
         - Fired: {}\n\
         - Schedule: {} (`{}`)\n\
         - Delivery: {}\n\
         - Outcome: no session started\n\n\
         {why}\n",
        automation.name,
        crate::events::clock::iso8601(epoch),
        crate::storage::cronreading::sentence_in(&automation.cron, zone),
        automation.cron,
        automation.delivery,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::automations::Draft;

    #[test]
    fn a_delete_that_stops_part_way_names_the_runs_it_already_ended() {
        assert_eq!(what_the_delete_ended("nightly", &[]), "The automation was not removed.");
        let one = what_the_delete_ended("nightly", &["s_a".to_string()]);
        assert!(one.contains("session s_a was ended") && one.contains("`nightly` itself was not removed") && !one.contains("Nothing was removed"), "{one}");
        let two = what_the_delete_ended("nightly", &["s_a".to_string(), "s_b".to_string()]);
        assert!(two.contains("sessions s_a, s_b were ended"), "{two}");
    }

    fn room_for_automation_rows() -> bool {
        let free = crate::sandbox::disk::free_bytes(std::path::Path::new("/tmp")).ok();
        if free.is_some_and(|bytes| bytes >= 21u64 * 1024 * 1024 * 1024 / 2) { return true; }
        let why = "10.5 GiB of shared scratch could not be established; the operator frees scratch space or repairs filesystem access and retries";
        super::admission_enforcement::stood_down("the automation admission rows", Some(why), "cargo test --lib an_automation_selected_ -- --nocapture on a host with 10.5 GiB free scratch");
        false
    }

    struct StaleSelectionRoot(std::path::PathBuf);
    impl Drop for StaleSelectionRoot {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn a_stale_automation_selection(action: &str) {
        if !room_for_automation_rows() { return; }
        let (dir, roots, registry) = rig(&format!("stale-{action}"));
        let _root = StaleSelectionRoot(dir.clone());
        let store = store(&roots);
        let control = store.create(&draft("Scheduled control", "* * * * *", "dashboard")).unwrap();
        a_channel_this_build_cannot_parse(&roots, control);
        let selected = store.get(control).unwrap();
        let fired = fire(&store, &registry, &dir.join("proj").display().to_string(), &selected, 1_000, false, None).unwrap();
        assert!(matches!(fired, Outcome::Refused { .. }), "the control did not reach ordinary run admission");
        assert_eq!(store.runs(Some(control), 10).unwrap().len(), 1);

        let id = store.create(&draft("Scheduled selection", "* * * * *", "dashboard")).unwrap();
        a_channel_this_build_cannot_parse(&roots, id);
        let selected = store.get(id).unwrap();
        if action == "disabled" { store.set_enabled(id, false).unwrap(); }
        else { store.delete_automation(id).unwrap(); }
        let fired = fire(&store, &registry, &dir.join("proj").display().to_string(), &selected, 1_000, false, None);
        let said = match fired { Ok(outcome) => outcome.line(), Err(why) => why };
        let runs = store.runs(Some(id), 10).unwrap();
        assert!(said.contains(action) && said.contains("while") && said.contains("operator"), "the stale selection had no actionable refusal: {said}");
        assert!(runs.is_empty(), "a stale selection still opened a run: {runs:?}");
        if action == "disabled" {
            let explicit = fire(&store, &registry, &dir.join("proj").display().to_string(), &selected, 1_001, true, None).unwrap();
            assert!(matches!(explicit, Outcome::Refused { .. }), "an explicit test run was treated as an automatic schedule");
            assert_eq!(store.runs(Some(id), 10).unwrap().len(), 1);
        }
    }

    #[test]
    fn restart_admission_keeps_a_cron_firing_unopened_until_release() {
        if !room_for_automation_rows() { return; }
        let (dir, roots, registry) = rig("restart-held-automation");
        let store = store(&roots);
        let id = store.create(&draft("Held firing", "* * * * *", "dashboard")).unwrap();
        a_channel_this_build_cannot_parse(&roots, id);
        let automation = store.get(id).unwrap();
        assert!(registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let worker_registry = registry.clone();
        let worker_roots = roots.clone();
        let project = dir.join("proj").display().to_string();
        let worker = std::thread::spawn(move || {
            let store = super::tests::store(&worker_roots);
            fire(&store, &worker_registry, &project, &automation, 1_000, false, None)
        });
        let folder = registry.home().join("restart-held");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !std::fs::read_dir(&folder).is_ok_and(|entries| entries.count() == 1) && !worker.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let held = std::fs::read_dir(&folder).is_ok_and(|entries| entries.count() == 1);
        let unopened = store.runs(Some(id), 10).unwrap().is_empty();
        let waiting = !worker.is_finished();
        registry.release_restart_hold();
        let outcome = worker.join().unwrap().unwrap();
        assert!(held && unopened && waiting, "a cron firing crossed the restart hold: durable={held}, unopened={unopened}, waiting={waiting}");
        assert!(matches!(outcome, Outcome::Refused { .. }), "the control did not reach ordinary run admission after release");
        assert_eq!(store.runs(Some(id), 10).unwrap().len(), 1);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_automation_selected_before_disable_opens_no_run() { a_stale_automation_selection("disabled"); }

    #[test]
    fn an_automation_selected_before_removal_opens_no_run() { a_stale_automation_selection("removed"); }

    fn a_writer_during_automation_admission(action: &str) {
        if !room_for_automation_rows() { return; }
        let (dir, roots, _registry) = rig(&format!("admission-{action}"));
        let _root = StaleSelectionRoot(dir.clone());
        let store = store(&roots);
        let id = store.create(&draft("Scheduled writer", "* * * * *", "dashboard")).unwrap();
        let admission_path = store.root().join("run-admission");
        let admission = crate::storage::lock::exclusive(&admission_path);
        assert!(admission.was_taken());
        let before = crate::storage::lock::waiters_seen_on(&admission_path);
        let writer_roots = roots.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let (early, waited, kept_enabled, result) = std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let args = serde_json::json!({"id": id, "name": "Scheduled writer", "cron": "* * * * *", "instructions": "Return a summary.", "delivery": "dashboard", "enabled": false});
                entered_tx.send(()).unwrap();
                let result = crate::daemon::stores::dispatch(&writer_roots, Policy::default(), &crate::daemon::stores::Call { store: Store::Automations, action, args: args.as_object().unwrap() });
                finished_tx.send(()).unwrap();
                result
            });
            entered_rx.recv().unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let (early, waited) = loop {
                let early = finished_rx.try_recv().is_ok();
                let waited = crate::storage::lock::waiters_seen_on(&admission_path) > before;
                if early || waited || std::time::Instant::now() >= deadline { break (early, waited); }
                std::thread::yield_now();
            };
            let kept_enabled = store.get(id).unwrap().enabled;
            drop(admission);
            (early, waited, kept_enabled, worker.join().unwrap())
        });
        assert_eq!(result.unwrap()["enabled"].as_bool(), Some(false));
        let args = serde_json::json!({"id": id, "enabled": true});
        crate::daemon::stores::dispatch(&roots, Policy::default(), &crate::daemon::stores::Call { store: Store::Automations, action: "enable", args: args.as_object().unwrap() }).unwrap();
        assert!(store.get(id).unwrap().enabled, "an unheld writer control did not write");
        assert!(!early && waited && kept_enabled, "the {action} writer did not serialize with run admission: early={early}, waited={waited}, kept_enabled={kept_enabled}");
    }

    #[test]
    fn an_automation_selected_under_admission_blocks_the_enable_writer() { a_writer_during_automation_admission("enable"); }

    #[test]
    fn an_automation_selected_under_admission_blocks_the_update_writer() { a_writer_during_automation_admission("update"); }

    #[test]
    fn an_automation_selected_before_an_update_uses_the_saved_row() {
        if !room_for_automation_rows() { return; }
        let (dir, roots, registry) = rig("fresh-delivery");
        let _root = StaleSelectionRoot(dir.clone());
        let store = store(&roots);
        let id = store.create(&draft("Scheduled revision", "* * * * *", "dashboard")).unwrap();
        let selected = store.get(id).unwrap();
        let missing = dir.join("missing-work-folder").display().to_string();
        let control = fire(&store, &registry, &missing, &selected, 1_000, false, None).unwrap();
        assert!(matches!(control, Outcome::Refused { ref why, .. } if why.contains(&missing)), "the control did not reach its missing-folder refusal");
        a_channel_this_build_cannot_parse(&roots, id);
        let current = fire(&store, &registry, &missing, &selected, 1_001, false, None).unwrap();
        assert!(matches!(current, Outcome::Refused { ref why, .. } if why.contains("webhook")), "admission used the selected row instead of the saved delivery: {current:?}");
    }

    fn rig(tag: &str) -> (std::path::PathBuf, Roots, Registry) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-automate-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let registry = Registry::new(dir.join("home"), crate::daemon::perm::Broker::new());
        (dir, roots, registry)
    }

    fn stopped(registry: &Registry, session: &str) {
        let _ = registry.kill(session, true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while registry.is_running_here(session) {
            assert!(
                std::time::Instant::now() < deadline,
                "session {session} was still running 10 s after it was killed, so its folder would be removed while it writes there"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn every_session_stopped(registry: &Registry) {
        for row in registry.list() {
            if let Some(session) = row["session_id"].as_str() {
                stopped(registry, session);
            }
        }
    }

    fn draft(name: &str, cron: &str, delivery: &str) -> Draft {
        let destination = match Delivery::parse(delivery) {
            Some(d) if d.needs_a_destination() => "C123".to_string(),
            _ => String::new(),
        };
        Draft {
            name: name.to_string(),
            cron: cron.to_string(),
            instructions: "Summarize yesterday's commits.".to_string(),
            delivery: delivery.to_string(),
            destination,
            enabled: true,
            ..Draft::default()
        }
    }

    fn a_channel_this_build_cannot_parse(roots: &Roots, id: i64) {
        let path = roots
            .get(Store::Automations)
            .join(crate::storage::stores::AUTOMATIONS_FILE);
        rusqlite::Connection::open(path)
            .expect("the store on disk")
            .execute(
                "UPDATE automations SET delivery = 'webhook' WHERE id = ?1",
                rusqlite::params![id],
            )
            .expect("a store can hold a channel this build cannot parse");
    }

    fn store(roots: &Roots) -> Automations {
        Automations::at(roots.get(Store::Automations), Policy::default()).unwrap()
    }

    fn lines_naming(dir: &std::path::Path, text: &str) -> usize {
        std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default().lines().filter(|line| line.contains(text)).count()
    }

    #[test]
    fn a_delivery_road_that_keeps_failing_is_said_once_per_failure() {
        let (dir, roots, registry) = rig("delivery-roads-once");
        let layout = crate::storage::Layout::at(dir.join("home"));
        let log = DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let held = store(&roots);
        let claim = crate::storage::lock::lock_file_of(&held.root().join("automation-delivery.claim")).unwrap();
        let _ = std::fs::remove_file(&claim);
        std::fs::create_dir_all(&claim).unwrap();
        for _ in 0..3 {
            deliver_held_automations(&held, &registry, &layout, None, Some(&log));
        }
        std::fs::remove_dir(&claim).unwrap();
        rusqlite::Connection::open(roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap().execute_batch("ALTER TABLE runs RENAME TO runs_kept;").unwrap();
        for _ in 0..3 {
            deliver_held_automations(&held, &registry, &layout, None, Some(&log));
        }
        let claimed = lines_naming(&dir, "delivery claim could not be opened");
        let unread = lines_naming(&dir, "which runs are still open could not be read");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(claimed, 1, "a delivery claim that cannot be opened was said again on every tick");
        assert_eq!(unread, 1, "runs that cannot be read were said again on every tick");
    }

    #[test]
    fn a_sweep_that_keeps_failing_is_said_once_per_failure() {
        let (dir, roots, registry) = rig("sweep-roads-once");
        let log = DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let held = store(&roots);
        held.create(&draft("standup", "0 9 * * *", "dashboard")).unwrap();
        rusqlite::Connection::open(roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap().execute_batch("ALTER TABLE swept RENAME TO swept_kept; ALTER TABLE automations RENAME TO automations_kept;").unwrap();
        for minute in 0..3 {
            sweep_held_automations(&held, &registry, "/proj", 1_800_000_000 + minute * 60, Some(&log));
        }
        let unrecorded = lines_naming(&dir, "the minute this sweep ran could not be recorded");
        let undue = lines_naming(&dir, "no such table: automations");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unrecorded, 1, "a sweep whose minute cannot be recorded was said again on every tick");
        assert_eq!(undue, 1, "a due list that cannot be read was said again on every tick");
    }

    fn layout_of(dir: &std::path::Path) -> crate::storage::Layout {
        crate::storage::Layout::at(dir.join("home"))
    }

    fn log_a_session(dir: &std::path::Path, session: &str, said: &[&str]) {
        let layout = layout_of(dir);
        let path = layout.session_events(session);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut body = String::new();
        for (at, text) in said.iter().enumerate() {
            body.push_str(&format!(
                "{}\n",
                serde_json::json!({
                    "seq": at + 1,
                    "ts": crate::events::clock::iso8601(1_599_436_800),
                    "session": session,
                    "type": "model_turn",
                    "payload": {"content": text},
                })
            ));
        }
        std::fs::write(&path, body).unwrap();
        ended_as(dir, session, crate::session::state::State::Completed);
    }

    fn ended_as(dir: &std::path::Path, session: &str, state: crate::session::state::State) {
        crate::session::Meta {
            session_id: session.into(),
            state,
            project_path: dir.join("proj").display().to_string(),
            model_id: "probe".into(),
            parent_session: None,
            last_seq: 1,
            log_version: 1,
            min_reader: 1,
        }
        .write(&layout_of(dir), Policy::default())
        .unwrap();
    }

    std::thread_local! {
        static RESULT_READ: std::cell::RefCell<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn pause_after_result_read() {
        RESULT_READ.with(|held| {
            if let Some((loaded, release)) = held.borrow_mut().take() {
                loaded.send(()).unwrap();
                release.recv().unwrap();
            }
        });
    }

    #[test]
    fn a_delivery_cannot_recreate_a_deleted_automations_result() {
        let mut recreated = Vec::new();
        let mut deleted_early = 0;
        for iteration in 0..32 {
            let (dir, roots, registry) = rig(&format!("delete-result-overlap-{iteration}"));
            let store = store(&roots);
            let id = store.create(&draft("Nightly", "0 6 * * *", "dashboard")).unwrap();
            let run = store.open_run(id, 1_800_000_000, false).unwrap();
            store.note_session(run, "s-kept").unwrap();
            log_a_session(&dir, "s-kept", &["the answer"]);
            let path = store.write_run_audit_copy(run, &store.get(id).unwrap(), 1_800_000_000, "initial copy").unwrap();
            let (loaded_tx, loaded_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let delivery = std::thread::spawn({
                let roots = roots.clone();
                let layout = layout_of(&dir);
                move || {
                    RESULT_READ.with(|held| *held.borrow_mut() = Some((loaded_tx, release_rx)));
                    deliver(&roots, Policy::default(), &registry, &layout, None, None);
                }
            });
            loaded_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let deletion = std::thread::spawn({
                let roots = roots.clone();
                move || {
                    let store = Automations::at(roots.get(Store::Automations), Policy::default()).unwrap();
                    started_tx.send(()).unwrap();
                    assert_eq!(store.delete_automation(id).unwrap(), 1);
                    done_tx.send(()).unwrap();
                }
            });
            started_rx.recv().unwrap();
            if done_rx.recv_timeout(std::time::Duration::from_millis(40)).is_ok() { deleted_early += 1; }
            release_tx.send(()).unwrap();
            delivery.join().unwrap();
            deletion.join().unwrap();
            assert!(store.get(id).is_err(), "the deletion control did not delete the definition");
            assert!(store.runs(Some(id), 1).unwrap().is_empty(), "the deletion control left a run");
            if path.exists() { recreated.push(iteration); }
            std::fs::remove_dir_all(dir).unwrap();
        }
        eprintln!("32 real delivery/delete overlaps; deletions before delivery released: {deleted_early}; recreated result files: {}", recreated.len());
        assert!(recreated.is_empty(), "delivery recreated deleted result files in {recreated:?}");
    }

    #[test]
    fn the_text_delivered_is_the_last_thing_the_session_said() {
        let (dir, _roots, _registry) = rig("said");
        log_a_session(&dir, "s-1", &["first", "  ", "the answer"]);
        assert_eq!(
            said_by(&layout_of(&dir), "s-1").unwrap().as_deref(),
            Some("the answer"),
            "the delivery would carry something other than what the session \
             finished by saying"
        );
        assert_eq!(
            said_by(&layout_of(&dir), "s-missing").unwrap(),
            None,
            "a session with no log answered with text"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Slack {
        port: u16,
        seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        thread: Option<std::thread::JoinHandle<()>>,
        finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl Slack {
        fn answering(body: &'static str, calls: usize) -> Slack {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port to answer on");
            let port = listener.local_addr().expect("the bound port").port();
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = std::sync::Arc::clone(&seen);
            let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let told = std::sync::Arc::clone(&finished);
            listener
                .set_nonblocking(true)
                .expect("the listener takes a deadline");
            let thread = std::thread::spawn(move || {
                use std::io::{Read, Write};
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                for _ in 0..calls {
                    let mut accepted = None;
                    while std::time::Instant::now() < deadline {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                accepted = Some(stream);
                                break;
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                                if told.load(std::sync::atomic::Ordering::SeqCst) { return; }
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                            Err(_) => return,
                        }
                    }
                    let Some(mut stream) = accepted else {
                        return;
                    };
                    stream
                        .set_nonblocking(false)
                        .expect("the accepted socket blocks");
                    let mut raw = vec![0u8; 8192];
                    let read = stream.read(&mut raw).unwrap_or(0);
                    sink.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(String::from_utf8_lossy(&raw[..read]).into_owned());
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                    let _ = stream.flush();
                }
            });
            Slack {
                port,
                seen,
                thread: Some(thread),
                finished,
            }
        }

        fn base(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn requests(&self) -> Vec<String> {
            self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
    }

    impl Drop for Slack {
        fn drop(&mut self) {
            self.finished.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn config_for(slack: &Slack) -> crate::config::Config {
        crate::config::from_str_for_test(&format!(
            "[platforms.slack]\ntoken = \"tstb-test\"\napi_base_url = \"{}\"\n",
            slack.base()
        ))
    }

    #[test]
    fn a_finished_session_is_sent_to_the_destination_and_only_then_closed_as_delivered() {
        let (dir, roots, registry) = rig("sent");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "slack"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-done").unwrap();
        log_a_session(&dir, "s-done", &["the answer"]);

        let slack = Slack::answering("{\"ok\":true}", 1);
        let cfg = config_for(&slack);
        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            Some(&cfg),
            None,
        );

        let [Outcome::Delivered { destination, .. }] = outcomes.as_slice() else {
            panic!("the run was not delivered: {outcomes:?}");
        };
        assert_eq!(destination, "C123");
        assert_eq!(
            store.runs(Some(id), 10).unwrap()[0].state,
            RunState::Delivered.as_str()
        );
        let requests = slack.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(
            requests[0].contains("chat.postMessage")
                && requests[0].contains("C123")
                && requests[0].contains("the answer"),
            "the request does not carry the destination and what the session \
             said: {}",
            requests[0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_last_turn_that_cannot_be_read_is_not_replaced_by_an_earlier_one() {
        let (dir, _roots, _registry) = rig("unreadturn");
        let layout = layout_of(&dir);
        let path = layout.session_events("s-lost");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let turn = |seq: u64, payload: serde_json::Value| {
            format!(
                "{}\n",
                serde_json::json!({"seq": seq, "ts": crate::events::clock::iso8601(1_599_436_800), "session": "s-lost", "type": "model_turn", "payload": payload})
            )
        };
        std::fs::write(
            &path,
            turn(1, serde_json::json!({"content": "an earlier draft"}))
                + &turn(2, serde_json::json!({"content": "", "storage": "spilled", "blob_hash": "0".repeat(64)})),
        )
        .unwrap();
        let said = said_by(&layout, "s-lost");
        let _ = std::fs::remove_dir_all(&dir);
        let why = said.expect_err("the delivery would have carried an earlier turn in place of the last one, whose text could not be read");
        assert!(why.contains("could not be read") && why.contains("nothing was sent"), "{why}");
    }

    #[test]
    fn a_run_whose_record_cannot_be_written_is_not_sent_again_on_every_tick() {
        let (dir, roots, registry) = rig("sentonce");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-once").unwrap();
        log_a_session(&dir, "s-once", &["the answer"]);
        let slack = Slack::answering("{\"ok\":true}", 3);
        let cfg = config_for(&slack);
        let tick = || deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let holder = rusqlite::Connection::open(roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let locked = [tick(), tick()];
        holder.execute_batch("ROLLBACK").unwrap();
        let free = [tick(), tick()];
        let requests = slack.requests().len();
        let state = store.runs(Some(id), 10).unwrap()[0].state.clone();
        drop(slack);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            locked.iter().all(|outcomes| outcomes.iter().all(|outcome| !matches!(outcome, Outcome::Delivered { .. }))),
            "a run whose record could not be written was reported as delivered: {locked:?}"
        );
        assert_eq!(
            requests, 1,
            "the same result went to the channel {requests} times across four ticks, two of them with its record unwritable: {locked:?} {free:?}"
        );
        assert_eq!(state, RunState::Delivered.as_str(), "the run that was sent is not recorded as delivered");
    }

    #[test]
    fn a_send_the_platform_refuses_leaves_the_run_failed_with_what_it_said() {
        let (dir, roots, registry) = rig("refused");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "slack"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-refused").unwrap();
        log_a_session(&dir, "s-refused", &["the answer"]);

        let slack = Slack::answering("{\"ok\":false,\"error\":\"channel_not_found\"}", 1);
        let cfg = config_for(&slack);
        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            Some(&cfg),
            None,
        );

        let [Outcome::Undelivered { why, .. }] = outcomes.as_slice() else {
            panic!("a refused send was reported as delivered: {outcomes:?}");
        };
        assert!(why.contains("channel_not_found"), "{why}");
        assert_eq!(
            store.runs(Some(id), 10).unwrap()[0].state,
            RunState::Failed.as_str(),
            "a send the platform refused was recorded as a delivery"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_result_too_long_to_sit_in_the_log_is_still_what_gets_delivered() {
        let (dir, _roots, _registry) = rig("spilled");
        let layout = layout_of(&dir);
        let long = "the answer ".repeat(600);
        assert!(
            long.len() > crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
            "the fixture is not long enough to spill, so it proves nothing"
        );

        let hash = crate::events::log::sha256_hex(long.as_bytes());
        let cache = layout.session_cache("s-long");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join(&hash), long.as_bytes()).unwrap();

        let path = layout.session_events("s-long");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({
                    "seq": 1,
                    "ts": crate::events::clock::iso8601(1_599_436_800),
                    "session": "s-long",
                    "type": "model_turn",
                    "payload": {"content": "", "storage": "spilled", "blob_hash": hash},
                })
            ),
        )
        .unwrap();

        assert_eq!(
            said_by(&layout, "s-long").unwrap().as_deref(),
            Some(long.as_str()),
            "a result the log wrote to a blob is not what the delivery carries"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_whose_session_is_still_going_is_left_open() {
        let (dir, roots, registry) = rig("running");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "slack"))
            .unwrap();
        let session = registry
            .start(&dir.join("proj").display().to_string(), None, None)
            .expect("a session to hold the run open");
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, &session).unwrap();

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );
        assert!(
            outcomes.is_empty(),
            "a run was delivered while its session was still running: {outcomes:?}"
        );
        assert_eq!(
            store.runs(Some(id), 10).unwrap()[0].state,
            RunState::Started.as_str()
        );
        let _ = registry.kill(&session, true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_finished_session_with_no_configured_platform_fails_the_run_and_says_why() {
        let (dir, roots, registry) = rig("nocreds");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "slack"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-gone").unwrap();
        log_a_session(&dir, "s-gone", &["the answer"]);

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );
        let [Outcome::Undelivered { why, .. }] = outcomes.as_slice() else {
            panic!("a run with no credential was not reported undelivered: {outcomes:?}");
        };
        assert!(
            why.contains("platforms.slack") && why.contains("dashboard's settings"),
            "the refusal does not say where an operator sets the token. A bot token is \
             a credential, so it does not go in config.toml and the message has to \
             name the surface that does write it: {why}"
        );
        assert_eq!(
            store.runs(Some(id), 10).unwrap()[0].state,
            RunState::Failed.as_str(),
            "a run that was never delivered is still open"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_ownership_survives_a_wall_clock_step_in_either_direction() {
        let (dir, roots, _registry) = rig("run-owner-clock");
        let store = store(&roots);
        let automation = store.create(&draft("Scheduled", "0 6 * * *", "dashboard")).unwrap();
        let connection = rusqlite::Connection::open(roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap();
        connection.execute("INSERT INTO runs (automation_id, started_at, state, was_test) VALUES (?1, 20, 'started', 0)", [automation]).unwrap();
        let orphan = connection.last_insert_rowid();
        let current = store.open_run(automation, 0, false).unwrap();
        close_runs_a_stopped_daemon_left(&store, None);
        let runs = store.runs(Some(automation), 10).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(runs.iter().find(|run| run.id == orphan).unwrap().state, RunState::Failed.as_str(), "a prior daemon's future-dated starting run was left open");
        assert_eq!(runs.iter().find(|run| run.id == current).unwrap().state, RunState::Started.as_str(), "this daemon's earlier-dated live run was closed as an orphan");
    }

    #[test]
    fn a_run_a_stopped_daemon_left_starting_is_closed_and_one_this_daemon_opened_is_not() {
        let (dir, roots, _registry) = rig("left-starting");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "dashboard")).unwrap();
        let left = store.open_run(id, 1_800_000_000, false).unwrap();
        let handed_on = store.open_run(id, 1_800_000_060, false).unwrap();
        store.note_session(handed_on, "s-handed-on").unwrap();
        let this_daemons = store.open_run(id, 1_800_000_200, true).unwrap();
        let connection = rusqlite::Connection::open(roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap();
        connection.execute("UPDATE runs SET generation = '' WHERE id IN (?1, ?2)", rusqlite::params![left, handed_on]).unwrap();

        let closed = close_runs_a_stopped_daemon_left(&store, None);

        assert_eq!(closed, 1);
        let runs = store.runs(Some(id), 10).unwrap();
        let state_of = |run_id: i64| runs.iter().find(|run| run.id == run_id).unwrap();
        assert_eq!(state_of(left).state, RunState::Failed.as_str());
        assert!(
            state_of(left).detail.contains("was starting when the daemon stopped"),
            "{}",
            state_of(left).detail
        );
        assert_eq!(
            state_of(handed_on).state,
            RunState::Started.as_str(),
            "a run that has a session is delivered when its session ends, not closed here"
        );
        assert_eq!(
            state_of(this_daemons).state,
            RunState::Started.as_str(),
            "a run this daemon is still starting was closed under it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_finished_session_that_said_nothing_is_not_reported_as_delivered() {
        let (dir, roots, registry) = rig("silent");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "telegram"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-silent").unwrap();
        log_a_session(&dir, "s-silent", &[]);

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );
        let [Outcome::Undelivered { why, .. }] = outcomes.as_slice() else {
            panic!("a session that said nothing was not reported: {outcomes:?}");
        };
        assert!(why.contains("nothing this run could deliver"), "{why}");
        assert_eq!(
            store.runs(Some(id), 10).unwrap()[0].state,
            RunState::Failed.as_str(),
            "a run with nothing to send stays open, so every tick from now on \
             reports it again"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn closing_refused(roots: &Roots, refused: bool) {
        let conn = rusqlite::Connection::open(roots.get(Store::Automations).join(crate::storage::stores::AUTOMATIONS_FILE)).unwrap();
        match refused {
            true => conn.execute_batch("CREATE TRIGGER closing_refused BEFORE UPDATE OF state ON runs BEGIN SELECT RAISE(ABORT, 'closing refused'); END;").unwrap(),
            false => conn.execute_batch("DROP TRIGGER closing_refused;").unwrap(),
        }
    }

    #[test]
    fn a_kept_run_whose_close_fails_twice_keeps_its_result_once() {
        let (dir, roots, registry) = rig("keep-once");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "dashboard")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-keep-once").unwrap();
        let copy = dir.join("kept-copy.md");
        std::fs::write(&copy, "# Nightly\n").unwrap();
        store.note_result_path(run, &copy.to_string_lossy()).unwrap();
        log_a_session(&dir, "s-keep-once", &["the answer"]);
        closing_refused(&roots, true);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None);
        let still_open = store.runs(Some(id), 1).unwrap().remove(0).state;
        closing_refused(&roots, false);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None);
        let closed = store.runs(Some(id), 1).unwrap().remove(0);
        let kept = std::fs::read_to_string(&copy).expect("the run's copy");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(still_open, "started", "the control failed: the run's close was not refused");
        assert_eq!(kept.matches("## Result").count(), 1, "the result was appended again each time the close failed:\n{kept}");
        assert_eq!(closed.state, "delivered", "a run whose result was kept once was not closed delivered once the store wrote: {}", closed.detail);
    }

    #[test]
    fn a_sent_run_whose_close_fails_twice_is_closed_delivered_and_sent_once() {
        let (dir, roots, registry) = rig("sent-once");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-sent-once").unwrap();
        log_a_session(&dir, "s-sent-once", &["the answer"]);
        let slack = Slack::answering("{\"ok\":true}", 1);
        let cfg = config_for(&slack);
        closing_refused(&roots, true);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let still_open = store.runs(Some(id), 1).unwrap().remove(0).state;
        closing_refused(&roots, false);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let closed = store.runs(Some(id), 1).unwrap().remove(0);
        let sent = slack.requests().len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(still_open, "started", "the control failed: the run's close was not refused");
        assert_eq!(sent, 1, "the result was sent {sent} times");
        assert_eq!(closed.state, "delivered", "a run whose send went through was closed as not known to have arrived: {}", closed.detail);
        assert_eq!(closed.detail, "s-sent-once");
    }

    #[test]
    fn a_kept_run_whose_result_could_not_be_kept_is_closed_failed_and_says_why() {
        let (dir, roots, registry) = rig("not-kept");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-lost").unwrap();
        let gone = dir.join("no-such-directory").join("result.md");
        store.note_result_path(run, &gone.to_string_lossy()).unwrap();
        log_a_session(&dir, "s-lost", &["the answer"]);

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );
        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(outcomes.as_slice(), [Outcome::Undelivered { .. }]),
            "a run whose result was not kept was reported kept: {outcomes:?}"
        );
        assert_eq!(closed.state, RunState::Failed.as_str(), "a run whose result was not kept was closed {}", closed.state);
        assert!(closed.detail.contains("could not be kept"), "the failed run does not say why: {}", closed.detail);
        assert!(closed.detail.contains(&format!("check that this account may write to {}", gone.display())), "the failed run names no remedy: {}", closed.detail);
    }

    #[test]
    fn a_finished_dashboard_run_is_kept_for_the_dashboard_and_not_failed() {
        let (dir, roots, registry) = rig("kept");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-kept").unwrap();
        log_a_session(&dir, "s-kept", &["the answer"]);

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );
        let [Outcome::Kept { session, .. }] = outcomes.as_slice() else {
            panic!("a dashboard run that finished was not kept for the dashboard: {outcomes:?}");
        };
        assert_eq!(session, "s-kept");
        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            closed.state,
            RunState::Delivered.as_str(),
            "a dashboard run that finished with an answer is recorded as failed, so \
             every restart rewrites work that was done as work that was not: {}",
            closed.detail
        );
        assert_eq!(closed.detail, "s-kept");
        assert!(
            deliver(
                &roots,
                Policy::default(),
                &registry,
                &layout_of(&dir),
                None,
                None
            )
            .is_empty(),
            "a second pass acted on a run the first one closed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dashboard_run_is_closed_where_it_fires_and_never_reaches_the_delivery_pass() {
        let (dir, roots, registry) = rig("dash");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store
            .close_run(run, RunState::Delivered, "s-dash", "")
            .unwrap();
        log_a_session(&dir, "s-dash", &["the answer"]);

        assert!(
            deliver(
                &roots,
                Policy::default(),
                &registry,
                &layout_of(&dir),
                None,
                None
            )
            .is_empty(),
            "the delivery pass acted on a run that was already closed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sweep_with_nothing_due_fires_nothing() {
        let (dir, roots, registry) = rig("empty");
        store(&roots)
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_noon = 1_598_702_400;
        assert!(
            sweep(
                &roots,
                Policy::default(),
                &registry,
                &dir.join("proj").display().to_string(),
                at_noon,
                None
            )
            .is_empty()
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scheduling_guards_a_missed_minute_does_not_claim_the_daemon_was_down() {
        let (dir,roots,_registry)=rig("missed-minute-reason");let store=store(&roots);
        store.create(&draft("Minute","* * * * *","dashboard")).unwrap();
        let before=1_599_127_200;
        store.record_swept(before).unwrap();let missed=what_was_missed(&store, before+180, &jiff::tz::TimeZone::UTC);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!missed.is_empty());
        for row in missed { assert!(!row.line.contains("the daemon was not running"),"the daemon may have been running a slow delivery: {}",row.line); }
    }

    #[test]
    fn a_fire_that_fell_while_the_daemon_was_down_is_written_down() {
        let (dir, roots, registry) = rig("missed");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let yesterday = 1_598_616_000;
        let noon = 1_598_702_400;
        store.record_swept(yesterday).unwrap();

        let fired = sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            noon,
            None,
        );
        assert!(
            fired.is_empty(),
            "a fire that was missed was run late instead of written down"
        );

        let run = store
            .runs(Some(id), 1).map(|runs| runs.into_iter().next())
            .unwrap()
            .expect("a run that says the fire was missed");
        assert_eq!(run.state.as_str(), RunState::Failed.as_str());
        assert!(
            run.detail.contains("the schedule was not checked") && run.detail.contains(&crate::events::clock::iso8601(1_598_680_800)),
            "the record does not say why nothing started, or when it was due: {}",
            run.detail
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_fire_due_in_the_minute_a_late_sweep_runs_in_is_run_and_not_written_down_as_missed() {
        let (dir, roots, registry) = rig("latesweep");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_six = 1_598_680_800;
        store.record_swept(at_six - 150).unwrap();

        let fired = sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            at_six + 20,
            None,
        );
        assert_eq!(fired.len(), 1, "the fire due in this very minute was not run");
        let runs = store.runs(Some(id), 10).unwrap();
        assert!(
            runs.iter().all(|run| !run.detail.contains("no daemon checked the schedule")),
            "the minute the sweep ran in was written down as missed: {:?}",
            runs.iter().map(|run| run.detail.clone()).collect::<Vec<_>>()
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_test_run_in_the_minute_an_automation_is_due_does_not_stand_in_for_its_scheduled_run() {
        let (dir, roots, registry) = rig("testfirst");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_six = 1_598_680_800;
        store.open_run(id, at_six + 5, true).unwrap();

        let fired = sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            at_six + 10,
            None,
        );
        assert_eq!(fired.len(), 1, "an operator's test run kept the scheduled run from starting");
        assert_eq!(
            store.runs(Some(id), 10).unwrap().iter().filter(|run| !run.was_test).count(),
            1
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sweep_that_missed_nothing_writes_nothing_down() {
        let (dir, roots, registry) = rig("nomiss");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let ten = 1_598_695_200;
        let noon = 1_598_702_400;
        store.record_swept(ten).unwrap();

        sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            noon,
            None,
        );
        assert!(
            store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().is_none(),
            "a stretch the daemon was down in which nothing was due was written \
             down as a missed fire"
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_due_automation_opens_a_session_and_records_a_run() {
        let (dir, roots, registry) = rig("fires");
        let id = store(&roots)
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_six = 1_598_680_800;
        let outcomes = sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            at_six,
            None,
        );
        assert_eq!(outcomes.len(), 1);
        let run = store(&roots).runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            run.state,
            RunState::Started.as_str(),
            "a run is open until the session it opened has done something"
        );
        assert!(!run.result_path.is_empty());
        assert!(std::path::Path::new(&run.result_path).exists());
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_left_open_for_a_channel_this_build_cannot_send_over_is_closed() {
        let (dir, roots, registry) = rig("inheritedopen");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-inherited").unwrap();
        log_a_session(&dir, "s-inherited", &["the answer"]);
        a_channel_this_build_cannot_parse(&roots, id);

        deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );

        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            closed.state, "failed",
            "a run left open for a channel this build cannot send over \
             reads as one still going for ever, and the operator is never told why"
        );
        assert!(
            closed.detail.contains("webhook"),
            "the closed run does not name the channel: {}",
            closed.detail
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_automation_whose_channel_this_build_cannot_send_over_does_no_work() {
        let (dir, roots, registry) = rig("inherited");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        a_channel_this_build_cannot_parse(&roots, id);

        let automation = store.get(id).unwrap();
        let fired = fire(
            &store,
            &registry,
            &dir.join("proj").display().to_string(),
            &automation,
            1_800_000_000,
            false,
            None,
        );

        let [Outcome::Refused { why, .. }] = [fired.expect("a run was opened")] else {
            panic!("an automation with a channel this build cannot send over did the work");
        };
        assert!(
            why.contains("webhook") && why.contains("dashboard"),
            "the refusal must name the channel it cannot send over and the ones it can: {why}"
        );
        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            closed.state, "failed",
            "a run that cannot be delivered reads as one still going, and another is \
             opened every time the schedule comes round"
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_whose_session_failed_was_killed_or_was_left_detached_sends_nothing_and_is_failed() {
        for (tag, state) in [
            ("failedrun", crate::session::state::State::Failed),
            ("killedrun", crate::session::state::State::Killed),
            ("detachedrun", crate::session::state::State::Detached),
        ] {
            let (dir, roots, registry) = rig(tag);
            let store = store(&roots);
            let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
            let run = store.open_run(id, 1_800_000_000, false).unwrap();
            store.note_session(run, "s-cut").unwrap();
            log_a_session(&dir, "s-cut", &["Starting by reading the config"]);
            ended_as(&dir, "s-cut", state);
            let slack = Slack::answering("{\"ok\":true}", 1);
            let cfg = config_for(&slack);
            let outcomes = deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
            let closed = store.runs(Some(id), 1).unwrap().remove(0);
            let sent = slack.requests();
            assert!(matches!(outcomes.as_slice(), [Outcome::Undelivered { .. }]), "{tag}: {outcomes:?}");
            assert_eq!(closed.state, "failed", "{tag}: a session that ended {} reads as a run that did its work", state.as_str());
            assert!(closed.detail.contains(state.as_str()) || closed.detail.contains("detached"), "{tag}: {}", closed.detail);
            assert!(sent.is_empty(), "{tag}: what an unfinished session last said was sent as its result: {sent:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_run_whose_log_says_it_failed_is_failed_though_its_meta_was_not_rewritten() {
        let (dir, roots, registry) = rig("staleMeta");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-stale").unwrap();
        log_a_session(&dir, "s-stale", &["Starting by reading the config"]);
        let path = layout_of(&dir).session_events("s-stale");
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&format!(
            "{}\n",
            serde_json::json!({
                "seq": 2,
                "ts": crate::events::clock::iso8601(1_599_436_801),
                "session": "s-stale",
                "type": "session_state_change",
                "payload": {"from_state": "running", "to_state": "failed", "reason": "error"},
            })
        ));
        std::fs::write(&path, body).unwrap();
        let slack = Slack::answering("{\"ok\":true}", 1);
        let cfg = config_for(&slack);
        let outcomes = deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let closed = store.runs(Some(id), 1).unwrap().remove(0);
        assert!(matches!(outcomes.as_slice(), [Outcome::Undelivered { .. }]), "{outcomes:?}");
        assert_eq!(closed.state, "failed", "a run whose log says it failed was delivered because its meta still read completed");
        assert!(
            closed.detail.contains("after an error") && !closed.detail.contains("(error)"),
            "the run says the session's reason code instead of what happened: {}",
            closed.detail
        );
        assert!(slack.requests().is_empty(), "what a failed session said was sent as its result");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_the_operator_ended_mid_work_sends_nothing_and_is_failed() {
        let (dir, roots, registry) = rig("endedrun");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-ended").unwrap();
        log_a_session(&dir, "s-ended", &["Starting by reading the config"]);
        let path = layout_of(&dir).session_events("s-ended");
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&format!(
            "{}\n",
            serde_json::json!({
                "seq": 2,
                "ts": crate::events::clock::iso8601(1_599_436_801),
                "session": "s-ended",
                "type": "session_state_change",
                "payload": {"from_state": "running", "to_state": "completed", "reason": "operator_end"},
            })
        ));
        std::fs::write(&path, body).unwrap();
        let slack = Slack::answering("{\"ok\":true}", 1);
        let cfg = config_for(&slack);
        let outcomes = deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let closed = store.runs(Some(id), 1).unwrap().remove(0);
        assert!(matches!(outcomes.as_slice(), [Outcome::Undelivered { .. }]), "{outcomes:?}");
        assert_eq!(closed.state, "failed", "a run the operator ended mid-work reads as a run that did its work");
        assert!(closed.detail.contains("ended by the operator"), "{}", closed.detail);
        assert!(slack.requests().is_empty(), "what a session said before the operator ended it was sent as its result");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_result_cut_at_the_output_limit_is_sent_saying_so() {
        let (dir, _roots, _registry) = rig("cutresult");
        let path = layout_of(&dir).session_events("s-cut-short");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({
                    "seq": 1,
                    "ts": crate::events::clock::iso8601(1_599_436_800),
                    "session": "s-cut-short",
                    "type": "model_turn",
                    "payload": {"content": "The nightly figures are up by", "finish_reason": "length"},
                })
            ),
        )
        .unwrap();
        let said = said_by(&layout_of(&dir), "s-cut-short").unwrap().expect("the run said something");
        assert!(
            said.starts_with(crate::session::turn::CUT_AT_THE_OUTPUT_LIMIT) && said.ends_with("up by"),
            "a result cut at the output limit is sent as if it were whole: {said:?}"
        );
        log_a_session(&dir, "s-whole", &["The nightly figures are up by four."]);
        assert_eq!(said_by(&layout_of(&dir), "s-whole").unwrap().as_deref(), Some("The nightly figures are up by four."), "control");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_reads_delivered_only_after_its_send_went_through() {
        let (dir, roots, registry) = rig("sendorder");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-done").unwrap();
        log_a_session(&dir, "s-done", &["the answer"]);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let at_send = roots.get(Store::Automations).to_path_buf();
        let seen = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = vec![0u8; 8192];
            let _ = stream.read(&mut raw);
            let state = Automations::at(&at_send, Policy::default()).unwrap().runs(Some(id), 1).unwrap().remove(0).state;
            let body = "{\"ok\":true}";
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            state
        });
        let cfg = crate::config::from_str_for_test(&format!("[platforms.slack]\ntoken = \"tstb-test\"\napi_base_url = \"http://127.0.0.1:{port}\"\n"));
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let while_sending = seen.join().unwrap();
        let after = store.runs(Some(id), 1).unwrap().remove(0);
        assert_eq!(while_sending, "started", "the run read as delivered before the send had gone through");
        assert_eq!(after.state, "delivered");
        assert_eq!(after.detail, "s-done", "the delivered run does not name its session");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_a_stopped_daemon_left_mid_send_is_failed_as_unknown_and_not_sent_again() {
        let (dir, roots, registry) = rig("midsend");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "slack")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, &format!("{SENDING}s-done")).unwrap();
        log_a_session(&dir, "s-done", &["the answer"]);
        let slack = Slack::answering("{\"ok\":true}", 1);
        let cfg = config_for(&slack);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), Some(&cfg), None);
        let closed = store.runs(Some(id), 1).unwrap().remove(0);
        let sent = slack.requests();
        assert_eq!(closed.state, "failed");
        assert!(closed.detail.contains("is not known") && closed.detail.contains("not sent again"), "{}", closed.detail);
        assert!(sent.is_empty(), "a result that may already have arrived was sent a second time: {sent:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_automation_reader_cannot_deliver_the_claimed_batch() {
        let (dir, roots, registry) = rig("delivery-claim-42");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "dashboard")).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-done").unwrap();
        log_a_session(&dir, "s-done", &["one answer"]);
        let claim = crate::storage::lock::exclusive(&store.root().join("automation-delivery.claim"));
        assert!(claim.was_taken());
        assert!(deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None).is_empty(), "a second reader delivered the first reader's batch");
        assert_eq!(store.runs_still_open().unwrap().len(), 1);
        drop(claim);
        assert_eq!(deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None).len(), 1);
        assert!(deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("automation batch held, competing reader refused, released batch delivered once");
    }

    #[test]

    fn the_copy_of_a_finished_run_holds_what_the_session_answered() {
        let (dir, roots, registry) = rig("resultcopy");
        let store = store(&roots);
        let id = store.create(&draft("Nightly", "0 6 * * *", "dashboard")).unwrap();
        let automation = store.get(id).unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        let path = store.write_run_audit_copy(run, &automation, 1_800_000_000, &transcript(&automation, 1_800_000_000, "s-done", "UTC")).unwrap();
        store.note_session(run, "s-done").unwrap();
        log_a_session(&dir, "s-done", &["the forty-two answers"]);
        deliver(&roots, Policy::default(), &registry, &layout_of(&dir), None, None);
        let copy = std::fs::read_to_string(&path).unwrap();
        assert!(copy.contains("## Instructions") && copy.contains("## Result") && copy.contains("the forty-two answers"), "the run's copy holds no result: {copy}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_firing_that_comes_while_the_last_run_is_still_going_is_not_started_and_says_why() {
        let (dir, roots, registry) = rig("overlap");
        let id = store(&roots).create(&draft("Every minute", "* * * * *", "dashboard")).unwrap();
        let first = 1_598_680_800;
        let project = dir.join("proj").display().to_string();
        sweep(&roots, Policy::default(), &registry, &project, first, None);
        let opened = store(&roots).runs(Some(id), 1).unwrap().remove(0);
        let session = opened.detail.trim().to_string();
        assert!(registry.status(&session).is_ok_and(|row| row["worker_running"] == true), "the first run's session is not live, so nothing here measures an overlap: {opened:?}");
        sweep(&roots, Policy::default(), &registry, &project, first + 60, None);
        let runs = store(&roots).runs(Some(id), 10).unwrap();
        let sessions: Vec<&str> = runs.iter().map(|run| run.detail.trim()).filter(|detail| detail.starts_with("s_")).collect();
        let _ = registry.kill(&session, true);
        assert_eq!(sessions.len(), 1, "a second session was started while the first still ran: {runs:?}");
        let skipped = runs.iter().find(|run| run.started_at == first + 60).expect("the second firing left no record");
        assert_eq!(skipped.state, "failed");
        assert!(skipped.detail.contains("still going") && skipped.detail.contains(&session), "{}", skipped.detail);
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_whose_admission_is_held_is_recorded_as_not_started() {
        let (dir, roots, registry) = rig("admission-held-sweep");
        let id = store(&roots).create(&draft("Every minute", "* * * * *", "dashboard")).unwrap();
        let due = 1_598_680_800;
        let project = dir.join("proj").display().to_string();
        let held = crate::storage::lock::exclusive(&store(&roots).root().join("run-admission"));
        assert!(held.was_taken(), "the control failed: the test could not hold the run admission");
        sweep(&roots, Policy::default(), &registry, &project, due, None);
        drop(held);
        let runs = store(&roots).runs(Some(id), 10).unwrap();
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
        let recorded = runs.iter().find(|run| run.started_at == due);
        assert!(
            recorded.is_some_and(|run| run.state == "failed" && run.detail.contains("did not start")),
            "an automation due while its run admission was held left no run saying it did not start: {runs:?}"
        );
    }

    #[test]
    fn a_minute_swept_but_never_started_is_said_as_missed() {
        let (dir, roots, registry) = rig("swept-not-started");
        let id = store(&roots).create(&draft("Every minute", "* * * * *", "dashboard")).unwrap();
        let cut = 1_598_680_800;
        let project = dir.join("proj").display().to_string();
        store(&roots).record_swept(cut).unwrap();
        sweep(&roots, Policy::default(), &registry, &project, cut + 120, None);
        let runs = store(&roots).runs(Some(id), 10).unwrap();
        for run in &runs {
            if run.detail.trim().starts_with("s_") {
                let _ = registry.kill(run.detail.trim(), true);
            }
        }
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(runs.iter().any(|run| run.started_at == cut + 60 && run.state == "failed"), "the control failed: the minute nothing swept was not said as missed: {runs:?}");
        assert!(
            runs.iter().any(|run| run.started_at == cut && run.state == "failed"),
            "a minute the sweep recorded and then never started a run for was not said as missed: {runs:?}"
        );
    }

    #[test]
    fn a_busy_run_admission_says_retry_rather_than_blaming_permissions() {
        let (dir, roots, _registry) = rig("admission-busy");
        let root = store(&roots).root().to_path_buf();
        let held = crate::storage::lock::exclusive(&root.join("run-admission"));
        assert!(held.was_taken(), "the control failed: the first taker did not get the lock");
        let busy = crate::storage::lock::exclusive_within(&root.join("run-admission"), std::time::Duration::from_millis(30));
        assert!(!busy.was_taken(), "the control failed: a second taker got a held lock");
        let said = run_admission_refused(&busy, &root, "nothing was removed");
        drop(held);
        assert!(said.contains("Retry in a moment") && said.contains("nothing was removed"), "a busy lock was not told as one: {said}");
        assert!(!said.contains("permission") && !said.contains("must be able to write"), "a busy lock was blamed on permissions: {said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_running_automation_ends_its_session_and_says_so() {
        let (dir, roots, registry) = rig("delete-running");
        let id = store(&roots).create(&draft("Every minute", "* * * * *", "dashboard")).unwrap();
        let project = dir.join("proj").display().to_string();
        let first = on_request(&roots, Policy::default(), &registry, &project, id, 1_800_000_000, None).unwrap();
        let Outcome::Fired { session, .. } = first else { panic!("control did not start: {first:?}") };
        assert_eq!(registry.status(&session).unwrap()["worker_running"], true, "the control failed: the run's session is not live");
        let mut args = serde_json::Map::new();
        args.insert("id".into(), serde_json::json!(id));
        let ended = a_delete_ends_the_run_it_removes(&roots, Policy::default(), &registry, Store::Automations, "delete", &args);
        let removed = crate::daemon::stores::dispatch(&roots, Policy::default(), &crate::daemon::stores::Call { store: Store::Automations, action: "delete", args: &args });
        let still_running = registry.status(&session).is_ok_and(|row| row["worker_running"] == true);
        if still_running { let _ = registry.kill(&session, true); }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let reason = loop {
            let given = crate::events::log::EventLog::open(&layout_of(&dir), &session, Policy::default(), crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES)
                .ok().and_then(|log| log.read_all().ok()).into_iter().flatten()
                .find(|event| event.event_type == "session_end")
                .map(|event| event.payload.get("reason_given").and_then(serde_json::Value::as_str).map(str::to_string));
            if given.is_some() || std::time::Instant::now() >= until { break given; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let logged = std::fs::read_to_string(crate::daemon::log::file_this_process_writes(&crate::storage::Layout::at(registry.home()))).unwrap_or_default();
        let ended = ended.expect("the removal refused rather than ending the run");
        assert!(removed.is_ok(), "the control failed: the removal did not go through: {removed:?}");
        assert!(store(&roots).get(id).is_err(), "the control failed: the removal left the definition");
        assert!(!still_running, "a removed automation's session was left running with no record that owns it");
        assert_eq!(ended.map(|ended| ended.sessions.clone()), Some(vec![session.clone()]), "the removal did not say which session it ended");
        assert_eq!(reason, Some(Some("its automation `Every minute` was removed".to_string())), "the ended session's own log does not say why it ended");
        assert!(logged.contains(&format!("session={session} ended because its automation `Every minute` (id {id}) was removed")), "the daemon log does not record the session the removal ended: {logged}");
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_requested_run_counts_the_automation_already_running() {
        let (dir, roots, registry) = rig("request-limit");
        let id = store(&roots).create(&draft("Every minute", "* * * * *", "dashboard")).unwrap();
        let project = dir.join("proj").display().to_string();
        let first = on_request(&roots, Policy::default(), &registry, &project, id, 1_800_000_000, None).unwrap();
        let Outcome::Fired { session, .. } = first else { panic!("control did not start: {first:?}") };
        assert_eq!(registry.status(&session).unwrap()["worker_running"], true);
        let second = on_request(&roots, Policy::default(), &registry, &project, id, 1_800_000_060, None).unwrap();
        let _ = registry.kill(&session, true);
        if let Outcome::Fired { session, .. } = &second { let _ = registry.kill(session, true); }
        assert!(matches!(&second, Outcome::Refused { why, .. } if why.contains("still going") && why.contains(&session)), "requested run escaped the overlap limit: {second:?}");
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_automation_whose_directory_is_gone_says_that_and_not_to_give_a_path() {
        let (dir, roots, registry) = rig("nodir");
        let id = store(&roots).create(&draft("Nightly", "0 6 * * *", "dashboard")).unwrap();
        let automation = store(&roots).get(id).unwrap();
        for (at, gone) in [(1_800_000_000, String::new()), (1_800_000_060, dir.join("removed").display().to_string())] {
            let outcome = fire(&store(&roots), &registry, &gone, &automation, at, false, None).unwrap();
            let Outcome::Refused { why, .. } = outcome else { panic!("an automation started with no directory to run in: {outcome:?}") };
            assert!(why.contains("the directory the daemon was started in") && !why.contains("Give the path"), "{why}");
        }
        let started = fire(&store(&roots), &registry, &dir.join("proj").display().to_string(), &automation, 1_800_000_120, false, None).unwrap();
        assert!(matches!(started, Outcome::Fired { .. }), "the control: a directory that exists starts the run: {started:?}");
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_missed_firing_is_its_own_failed_run_and_a_gap_past_a_week_says_so() {
        let (dir, roots, registry) = rig("missedeach");
        let store = store(&roots);
        let hourly = store.create(&draft("Hourly", "0 * * * *", "dashboard")).unwrap();
        let down = 1_598_689_800;
        let back = 1_598_700_600;
        store.record_swept(down).unwrap();
        sweep(&roots, Policy::default(), &registry, &dir.join("proj").display().to_string(), back, None);
        let runs = store.runs(Some(hourly), 10).unwrap();
        let times: Vec<String> = runs.iter().map(|run| crate::events::clock::iso8601(run.started_at)).collect();
        assert_eq!(runs.len(), 3, "three missed firings were not three records: {times:?}");
        assert!(runs.iter().all(|run| run.state == "failed" && run.detail.contains(&crate::events::clock::iso8601(run.started_at))), "{runs:?}");

        let (dir2, roots2, registry2) = rig("missedweek");
        let store2 = super::tests::store(&roots2);
        let daily = store2.create(&draft("Daily", "0 6 * * *", "dashboard")).unwrap();
        let long_ago = 1_597_924_800;
        let now = 1_598_702_400;
        store2.record_swept(long_ago).unwrap();
        sweep(&roots2, Policy::default(), &registry2, &dir2.join("proj").display().to_string(), now, None);
        let runs2 = store2.runs(Some(daily), 20).unwrap();
        assert!(runs2.len() <= 7 && !runs2.is_empty(), "{}", runs2.len());
        let earliest = runs2.iter().min_by_key(|run| run.started_at).unwrap();
        assert!(earliest.detail.contains("more than seven days ago are not counted"), "a gap past a week reads as complete: {}", earliest.detail);
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
        every_session_stopped(&registry2);
        std::fs::remove_dir_all(&dir2).unwrap();
    }

    #[test]
    fn an_automation_starts_in_its_mode_or_does_not_start_and_never_waits_on_the_scheduler() {
        let (dir, roots, registry) = rig("modestart");
        let mut wanted = draft("Moded", "0 6 * * *", "dashboard");
        wanted.mode = "no-such-mode".to_string();
        let id = store(&roots).create(&wanted).unwrap();
        let automation = store(&roots).get(id).unwrap();
        let began = std::time::Instant::now();
        let outcome = fire(&store(&roots), &registry, &dir.join("proj").display().to_string(), &automation, 1_800_000_000, false, None).unwrap();
        let took = began.elapsed();
        let run = store(&roots).runs(Some(id), 1).unwrap().remove(0);
        assert!(matches!(outcome, Outcome::Refused { .. }), "a run started without the mode it names: {outcome:?}");
        assert_eq!(run.state, "failed");
        assert!(run.detail.contains("no-such-mode"), "{}", run.detail);
        assert!(took < std::time::Duration::from_secs(5), "starting an automation held the scheduler for {took:?}");
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_whose_session_stopped_on_a_question_is_not_delivered() {
        let (dir, roots, registry) = rig("parked");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-parked").unwrap();
        log_a_session(&dir, "s-parked", &["the answer"]);
        crate::session::Meta {
            session_id: "s-parked".into(),
            state: crate::session::state::State::WaitingUserInput,
            project_path: dir.join("proj").display().to_string(),
            model_id: "probe".into(),
            parent_session: None,
            last_seq: 1,
            log_version: 1,
            min_reader: 1,
        }
        .write(&layout_of(&dir), Policy::default())
        .unwrap();

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );

        let [Outcome::Undelivered { why, .. }] = outcomes.as_slice() else {
            panic!("a parked run was reported as something else: {outcomes:?}");
        };
        assert!(why.contains("nobody was there to answer"), "{why}");
        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            closed.state, "parked",
            "a run whose session stopped on a question nobody answered reads as \
             one that did the work"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_whose_session_stopped_on_a_permission_is_parked_too() {
        let (dir, roots, registry) = rig("parkedperm");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-perm").unwrap();
        log_a_session(&dir, "s-perm", &["the answer"]);
        crate::session::Meta {
            session_id: "s-perm".into(),
            state: crate::session::state::State::WaitingPermission,
            project_path: dir.join("proj").display().to_string(),
            model_id: "probe".into(),
            parent_session: None,
            last_seq: 1,
            log_version: 1,
            min_reader: 1,
        }
        .write(&layout_of(&dir), Policy::default())
        .unwrap();

        deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );

        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            closed.state, "parked",
            "a session stopped on a permission question reads as one that \
             produced nothing to send"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn log_a_session_that_ended_for(dir: &std::path::Path, session: &str, reason: &str) {
        let layout = layout_of(dir);
        let path = layout.session_events(session);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let body = format!(
            "{}\n{}\n",
            serde_json::json!({
                "seq": 1,
                "ts": crate::events::clock::iso8601(1_599_436_800),
                "session": session,
                "type": "model_turn",
                "payload": {"content": "the answer"},
            }),
            serde_json::json!({
                "seq": 2,
                "ts": crate::events::clock::iso8601(1_599_436_801),
                "session": session,
                "type": "session_state_change",
                "payload": {"from_state": "waiting_permission", "to_state": "failed", "reason": reason},
            })
        );
        std::fs::write(&path, body).unwrap();
    }

    #[test]
    fn a_run_status_read_from_a_partial_log_says_the_log_was_partial() {
        let (dir, _roots, _registry) = rig("partialstatus");
        log_a_session_that_ended_for(&dir, "s-partial", "unattended_permission_unanswered");
        crate::session::Meta {
            session_id: "s-partial".into(),
            state: crate::session::state::State::Failed,
            project_path: dir.join("proj").display().to_string(),
            model_id: "probe".into(),
            parent_session: None,
            last_seq: 2,
            log_version: 1,
            min_reader: 1,
        }
        .write(&layout_of(&dir), Policy::default())
        .unwrap();
        let whole = (parked_on_a_question(&layout_of(&dir), "s-partial"), did_not_finish(&layout_of(&dir), "s-partial"));
        let path = layout_of(&dir).session_events("s-partial");
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.insert_str(0, "not json\n");
        std::fs::write(&path, body).unwrap();
        let parked = parked_on_a_question(&layout_of(&dir), "s-partial").unwrap_or_default();
        let unfinished = did_not_finish(&layout_of(&dir), "s-partial").unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(whole.0.as_deref().is_some_and(|said| !said.contains("could not be read")), "the control failed: {whole:?}");
        assert!(whole.1.as_deref().is_some_and(|said| !said.contains("could not be read")), "the control failed: {whole:?}");
        assert!(parked.contains("1 line(s) could not be read"), "a parked run's status read from a partial log did not say so: {parked}");
        assert!(unfinished.contains("1 line(s) could not be read"), "an unfinished run's status read from a partial log did not say so: {unfinished}");
    }

    #[test]
    fn the_reason_written_into_a_session_log_is_the_one_the_sweep_looks_for() {
        assert_eq!(
            crate::sandbox::grants::UNATTENDED_PERMISSION_UNANSWERED,
            "unattended_permission_unanswered",
            "this reason is written into session logs and stays on disk, so changing \
             it stops every log already written from being understood"
        );
    }

    #[test]
    fn a_run_whose_session_was_never_answered_is_parked_on_that_question() {
        let (dir, roots, registry) = rig("parkedreason");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-reason").unwrap();
        log_a_session_that_ended_for(&dir, "s-reason", "unattended_permission_unanswered");
        crate::session::Meta {
            session_id: "s-reason".into(),
            state: crate::session::state::State::Failed,
            project_path: dir.join("proj").display().to_string(),
            model_id: "probe".into(),
            parent_session: None,
            last_seq: 2,
            log_version: 1,
            min_reader: 1,
        }
        .write(&layout_of(&dir), Policy::default())
        .unwrap();

        let outcomes = deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );

        let [Outcome::Undelivered { why, .. }] = outcomes.as_slice() else {
            panic!("a run whose session could not be asked was reported as something else: {outcomes:?}");
        };
        assert!(
            why.contains("no one was attached to answer") && why.contains("standing grant"),
            "the run does not name the unanswered permission question or the grant that \
             would fix it: {why}"
        );
        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(
            closed.state, "parked",
            "a session whose tool was never authorized reads as one that ran and \
             produced nothing, so the operator has no route from what they are told \
             to the grant that is missing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn control_a_run_whose_session_finished_is_still_delivered() {
        let (dir, roots, registry) = rig("notparked");
        let store = store(&roots);
        let id = store
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let run = store.open_run(id, 1_800_000_000, false).unwrap();
        store.note_session(run, "s-finished").unwrap();
        log_a_session(&dir, "s-finished", &["the answer"]);
        crate::session::Meta {
            session_id: "s-finished".into(),
            state: crate::session::state::State::Completed,
            project_path: dir.join("proj").display().to_string(),
            model_id: "probe".into(),
            parent_session: None,
            last_seq: 1,
            log_version: 1,
            min_reader: 1,
        }
        .write(&layout_of(&dir), Policy::default())
        .unwrap();

        deliver(
            &roots,
            Policy::default(),
            &registry,
            &layout_of(&dir),
            None,
            None,
        );

        let closed = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_ne!(
            closed.state, "parked",
            "a session that finished is read as parked, so \
             `a_run_whose_session_stopped_on_a_question_is_not_delivered` would \
             fire for any run at all"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_audit_copy_names_the_automation_the_schedule_and_the_session() {
        let (dir, roots, registry) = rig("audit");
        let id = store(&roots)
            .create(&draft("Nightly digest", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_six = 1_598_680_800;
        sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            at_six,
            None,
        );
        let run = store(&roots).runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        let body = std::fs::read_to_string(&run.result_path).unwrap();
        assert!(body.contains("Nightly digest"), "{body}");
        assert!(body.contains("Every day at 06:00 UTC"), "{body}");
        assert!(body.contains("Summarize yesterday's commits."), "{body}");
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_channel_writes_an_audit_copy_even_when_the_session_is_the_delivery() {
        let mut checked = Vec::new();
        for channel in crate::storage::automations::DELIVERIES {
            let (dir, roots, registry) = rig(channel.as_str());
            let at_six = 1_598_680_800;
            let id = store(&roots)
                .create(&draft(channel.as_str(), "0 6 * * *", channel.as_str()))
                .unwrap();
            sweep(
                &roots,
                Policy::default(),
                &registry,
                &dir.join("proj").display().to_string(),
                at_six,
                None,
            );
            let runs = store(&roots).runs(Some(id), 2).unwrap();
            assert_eq!(runs.len(), 1, "{channel} did not open exactly one scheduled run");
            let run = &runs[0];
            assert_eq!(run.started_at, at_six, "{channel} did not run at its due minute");
            assert!(!run.result_path.is_empty(), "{channel} recorded no audit-copy path");
            let body = std::fs::read_to_string(&run.result_path)
                .unwrap_or_else(|why| panic!("{channel} has no readable audit copy: {why}"));
            assert!(body.contains(&format!("# {channel}\n")), "{body}");
            assert!(body.contains(&format!("- Delivery: {channel}\n")), "{body}");
            assert!(body.contains("Every day at 06:00 UTC"), "{body}");
            checked.push(*channel);
            every_session_stopped(&registry);
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert!(!checked.is_empty(), "the delivery inventory measured no channels");
        assert!(checked.contains(&Delivery::Dashboard), "the session-delivery control was not measured");
        assert_eq!(checked, crate::storage::automations::DELIVERIES);
    }

    #[test]
    fn a_second_sweep_in_the_same_minute_does_not_fire_twice() {
        let (dir, roots, registry) = rig("once");
        let id = store(&roots)
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_six = 1_598_680_800;
        let project = dir.join("proj").display().to_string();
        sweep(&roots, Policy::default(), &registry, &project, at_six, None);
        let again = sweep(
            &roots,
            Policy::default(),
            &registry,
            &project,
            at_six + 30,
            None,
        );
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(store(&roots).runs(Some(id), 10).unwrap().len(), 1);
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_refused_session_is_recorded_as_a_failed_run_with_the_reason() {
        let (dir, roots, registry) = rig("refused");
        let id = store(&roots)
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        let at_six = 1_598_680_800;
        let lifecycle = crate::daemon::state::Lifecycle::running();
        let _ = lifecycle.advance(crate::daemon::state::LifecycleState::Draining);
        let registry = registry.following_lifecycle(lifecycle);
        let outcomes = sweep(
            &roots,
            Policy::default(),
            &registry,
            &dir.join("proj").display().to_string(),
            at_six,
            None,
        );
        assert_eq!(outcomes.len(), 1);
        assert!(matches!(outcomes[0], Outcome::Refused { .. }));
        assert!(!outcomes[0].line().is_empty());
        let run = store(&roots).runs(Some(id), 1).map(|runs| runs.into_iter().next()).unwrap().expect("a run");
        assert_eq!(run.state, RunState::Failed.as_str());
        assert!(!run.detail.trim().is_empty() && !run.detail.contains("the directory the daemon was started in"), "{}", run.detail);
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_disabled_automation_is_never_swept() {
        let (dir, roots, registry) = rig("disabled");
        let id = store(&roots)
            .create(&draft("Nightly", "0 6 * * *", "dashboard"))
            .unwrap();
        store(&roots).set_enabled(id, false).unwrap();
        let at_six = 1_598_680_800;
        assert!(
            sweep(
                &roots,
                Policy::default(),
                &registry,
                &dir.join("proj").display().to_string(),
                at_six,
                None
            )
            .is_empty()
        );
        every_session_stopped(&registry);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn appending_results_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"# Result copy\n", |path| {
            let store = Automations::at(path.parent().unwrap().join("automations"), crate::storage::perms::Policy::default()).unwrap();
            keep_the_result(&store, path.to_str().unwrap(), "finished", None, None)
        });
    }
}
