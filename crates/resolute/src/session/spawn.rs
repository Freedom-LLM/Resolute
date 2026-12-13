use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::subagent::{FailureReason, Inheritance, Report, SpawnParams, SpawnSource};

#[cfg(test)]
std::thread_local! { static REFUSED_DETACHED_GATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

fn gate_starts(gates: &mut crate::modes::gates::GateState, gate: &str) -> bool {
    #[cfg(test)]
    if REFUSED_DETACHED_GATE.with(std::cell::Cell::get) { return false; }
    gates.start_at(gate)
}

pub struct ModelContext<'a> {
    pub adapter: &'a dyn crate::gateway::BackendAdapter,
    pub model_id: &'a str,
    pub runtime: &'a tokio::runtime::Runtime,
    pub config: Option<&'a crate::config::Config>,
    pub installed: &'a [crate::gateway::store::Entry],
    pub detached: Option<super::detached::Detached>,
}

pub(crate) fn a_childs_context_from_its_model(
    child: &mut crate::session::live::LiveSession,
    installed: &[crate::gateway::store::Entry],
    model_id: &str,
    config: Option<&crate::config::Config>,
) -> crate::context::manager::Manager {
    child.set_serving_model(
        Some(model_id),
        crate::cli::agent::class_serving(child.layout(), installed, Some(model_id), config),
    );
    let manifest = installed.iter().find(|e| e.manifest.id == model_id).map(|e| &e.manifest);
    let stub_bytes = crate::context::prune::tool_output_trim(config, manifest.map(|m| m.effective_ingestion_stub_bytes()));
    child.set_ingestion_stub_bytes(stub_bytes);
    if let Some(tokens) = manifest.map(|m| m.effective_oversized_threshold()) {
        child.set_oversized_threshold_tokens(tokens);
    }
    let window = crate::cli::agent::window_for(Some(model_id), config, installed) as u32;
    let model_context = crate::context::settings::ModelContext {
        window,
        ..manifest.map(crate::context::settings::ModelContext::from_manifest).unwrap_or_default()
    };
    crate::context::manager::Manager::new(window)
        .with_model_context(model_context)
        .with_policy(&config.map(crate::context::settings::Policy::from_config).unwrap_or_default())
}

pub fn live_children(parent: &crate::session::live::LiveSession) -> u32 {
    let events = parent.events();
    let spawned: Vec<String> = events
        .iter()
        .filter(|e| e.event_type == "subagent_spawn")
        .filter_map(|e| {
            e.payload
                .get("child_session")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let finished: Vec<String> = events
        .iter()
        .filter(|e| e.event_type == "tool_result" && e.payload.get("result").and_then(|r| r.get("status")).and_then(Value::as_str) != Some("running"))
        .filter_map(|e| {
            e.payload
                .get("result")
                .and_then(|r| r.get("child_session_id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    spawned.iter().filter(|id| {
        !finished.contains(id) && crate::session::Meta::read_logged(parent.layout(), id)
            .is_none_or(|meta| !meta.state.is_terminal())
    }).count() as u32
}

#[allow(clippy::too_many_arguments)]
pub fn run_detached<T: crate::cli::ui::screen::Io>(
    screen: &mut crate::cli::ui::screen::Screen<T>,
    parent: &mut crate::session::live::LiveSession,
    params: &SpawnParams,
    source: SpawnSource,
    model: &ModelContext<'_>,
    detached: &super::detached::Detached,
    call_id: &str,
    cwd: &std::path::Path,
    parent_grants: &super::turn::Grants,
) -> std::io::Result<String> {
    parent.hold_session_grants(&parent_grants.session);
    params
        .validate()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(why) = super::subagent::nesting_refusal(depth_of(parent)) {
        return Err(std::io::Error::other(format!("Sub-agent not started: {why}")));
    }
    if let Some(why) = the_mode_it_names_is_not_there(parent.layout(), params, &parent_grants.loaded_modes) {
        return Err(std::io::Error::other(format!("Sub-agent not started: {why}")));
    }
    if let Some(why) = the_gate_it_names_is_not_declared(params, &parent_grants.loaded_modes) {
        return Err(std::io::Error::other(format!("Sub-agent not started: {why}")));
    }

    if let Some(why) = parent_write_hold(parent_grants) {
        return Err(std::io::Error::other(format!("Sub-agent not started: {why}")));
    }
    if let Some(why) = plan_approval_applies(parent_grants, params) {
        return Err(std::io::Error::other(format!("Sub-agent not started: {why}")));
    }

    let agent_slot = reserve_child_slot(parent, parent_grants)
        .map_err(|why| std::io::Error::other(format!("Sub-agent not started: {why}")))?;
    let project_path = cwd.display().to_string();
    let threshold = model
        .config
        .map(crate::events::log::threshold_from_config)
        .unwrap_or(4096);
    let mut child = crate::session::live::LiveSession::start_child(
        parent.layout(),
        parent.policy(),
        threshold,
        &project_path,
        model.model_id,
        parent.id(),
        params,
        Map::new(),
        parent_grants.agent_tools.as_ref().map(|(agent, _)| agent.as_str()),
    )
    .map_err(|err| std::io::Error::other(format!("{err}")))?;
    let child_id = child.id().to_string();
    match crate::agents::origin::carry_the_shelf_marker(parent.layout(), parent.id(), &child_id) {
        Err(why) => {
            let unrecorded = end_failed(&mut child, &why);
            return Err(std::io::Error::other(with_unrecorded(why, &unrecorded)));
        }
        Ok(withheld) => record_the_proof_withheld(&mut child, withheld),
    }
    let registration = match crate::daemon::registry::ChildRegistration::current(parent.id(), &child) {
        Ok(registered) => registered,
        Err(why) => {
            let unrecorded = end_failed(&mut child, &why);
            return Err(std::io::Error::other(with_unrecorded(why, &unrecorded)));
        }
    };

    if agent_slot.is_some() && let Some(held) = &registration { held.counted_as_agent_worker(); }
    let inheritance = Inheritance::resolve(
        &granted_tools(parent_grants),
        &project_path,
        params,
        model.model_id,
        license_of(parent, model),
    );
    let event = super::subagent::spawn_event(
        parent.next_seq(),
        &crate::events::clock::now_iso8601(),
        parent.id(),
        &child_id,
        params,
        &inheritance,
        source,
    );
    let grants = {
        let installed_modes = parent_grants.loaded_modes.clone();
        let mut grants = super::turn::Grants {
            worker_revision: parent_grants.worker_revision.clone(),
            session: parent_grants.child_session_rights(),
            rebel: parent_grants.rebel.clone(),
            standing: parent_grants.standing.clone(),
            authority_seen: parent_grants.authority_seen.clone(),
            authority_suspended: crate::config::authority::Authority::suspended_for_child(parent_grants),
            authority_paths: parent_grants.authority_paths.clone(),
            bash_authority: Some(parent_grants.bash_allowlist.clone()),
            route: parent_grants.route.clone(),
            reporting_enabled: parent_grants.reporting_enabled,
            queue_limits: parent_grants.queue_limits,
            agent_tools: parent_grants.agent_tools.clone(),
            platform: parent_grants.platform,
            taint: parent_grants.taint.clone(),
            bash_allowlist: parent_grants.bash_allowlist.clone(),
            egress: parent_grants.egress.clone(),
            sandbox: parent_grants.sandbox,
            tool_shapes: parent_grants.tool_shapes.clone(),
            budgets_now: parent_grants.budgets_now.clone(),
            loaded_modes: parent_grants.loaded_modes.clone(),
            spending_shared: std::sync::Arc::clone(&parent_grants.spending_shared),
            spending_seen: parent_grants.spending_shared.lock().unwrap_or_else(|e| e.into_inner()).len(),
            turn_cap: parent_grants.turn_cap,
            ..super::turn::Grants::default()
        };
        grants.inherit_fences(parent_grants);
        grants.gates = crate::modes::gates::GateState::for_modes(
            &installed_modes,
            params.mode.as_slice(),
        );
        grants.recovery.set_engaged(crate::modes::recovery::engaged_by(
            &installed_modes,
            params.mode.as_slice(),
        ));
        hold_the_child_to_its_modes(
            &mut grants,
            &parent_grants.mode_policy,
            &parent_grants.mode_fallback,
            &installed_modes,
            params.mode.as_slice(),
        );
        if let Some(gate) = &params.gate
            && !gate_starts(&mut grants.gates, gate)
        {
            let said = format!(
                "Spawn asked to start at gate `{gate}`, which mode `{}` does not \
                 declare. Its gates are {}.",
                params.mode.as_deref().unwrap_or("none"),
                match grants.gates.declared_gates() {
                    gates if gates.is_empty() => "none".to_string(),
                    gates => gates.join(", "),
                }
            );
            let unrecorded = end_failed(&mut child, &said);
            return Err(std::io::Error::other(with_unrecorded(said, &unrecorded)));
        }
        grants
    };
    let recorded = parent.record("subagent_spawn", event.payload.clone());
    if let Err(why) = recorded {
        return Err(not_started_unrecorded(&mut child, &why.to_string()));
    }
    drop(child);

    if let Err(why) = super::detached::start(
        parent.layout().clone(),
        parent.policy(),
        parent.id().to_string(),
        call_id.to_string(),
        child_id.clone(),
        params.clone(),
        detached.clone(),
        grants,
        cwd.to_path_buf(),
        registration,
        agent_slot,
    ) {
        let said = format!("Sub-agent {child_id} was created but could not be started: {why}.");
        let unrecorded = match crate::session::live::LiveSession::resume(parent.layout(), parent.policy(), threshold, &child_id) {
            Ok(mut child) => end_failed(&mut child, &said),
            Err(err) => vec![format!("Its session could not be reopened to record that it never started ({err}), so it may still be listed as created.")],
        };
        return Err(std::io::Error::other(with_unrecorded(said, &unrecorded)));
    }

    screen.notice(&format!(
        "Sub-agent {child_id} started in the background: {}. Its REPORT arrives on a \
         later turn.",
        params.goal
    ))?;
    Ok(child_id)
}

#[allow(clippy::too_many_arguments)]
pub fn run_blocking<T: crate::cli::ui::screen::Io>(
    screen: &mut crate::cli::ui::screen::Screen<T>,
    parent: &mut crate::session::live::LiveSession,
    params: &SpawnParams,
    source: SpawnSource,
    model: &ModelContext<'_>,
    cwd: &std::path::Path,
    redactor: &crate::sandbox::redaction::Redactor,
    parent_grants: &mut super::turn::Grants,
    mcp: &mut crate::mcp::stdio::Registry,
    hooks: &mut crate::hooks::runner::Runner,
    skills: &[crate::skills::manifest::SkillManifest],
    announced_by_a_skill: Option<Map<String, Value>>,
) -> std::io::Result<Report> {
    parent.hold_session_grants(&parent_grants.session);
    params
        .validate()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(why) = super::subagent::nesting_refusal(depth_of(parent)) {
        screen.error(&format!("Sub-agent not started: {why}"))?;
        return Ok(Report::failed("", FailureReason::FatalError, Some(format!("Sub-agent not started: {why}"))));
    }
    if let Some(why) = the_mode_it_names_is_not_there(parent.layout(), params, &parent_grants.loaded_modes) {
        super::turn::call_notice(screen, parent, "refusal", 0, "spawn", &format!("Sub-agent not started: {why}"))?;
        return Ok(Report::failed("", FailureReason::FatalError, Some(format!("Sub-agent not started: {why}"))));
    }
    if let Some(why) = the_gate_it_names_is_not_declared(params, &parent_grants.loaded_modes) {
        screen.error(&format!("Sub-agent not started: {why}"))?;
        return Ok(Report::failed("", FailureReason::FatalError, Some(format!("Sub-agent not started: {why}"))));
    }

    if let Some(why) = parent_write_hold(parent_grants) {
        screen.error(&format!("Sub-agent not started: {why}"))?;
        return Ok(Report::failed("", FailureReason::FatalError, Some(format!("Sub-agent not started: {why}"))));
    }
    if let Some(why) = plan_approval_applies(parent_grants, params) {
        screen.error(&format!("Sub-agent not started: {why}"))?;
        return Ok(Report::failed("", FailureReason::FatalError, Some(format!("Sub-agent not started: {why}"))));
    }

    let agent_slot = match reserve_child_slot(parent, parent_grants) {
        Ok(held) => held,
        Err(why) => {
            screen.error(&format!("Sub-agent not started: {why}"))?;
            return Ok(Report::failed("", FailureReason::FatalError, Some(format!("Sub-agent not started: {why}"))));
        }
    };
    let project_path = cwd.display().to_string();
    let threshold = model
        .config
        .map(crate::events::log::threshold_from_config)
        .unwrap_or(4096);
    let registration;
    let child = crate::session::live::LiveSession::start_child(
        parent.layout(),
        parent.policy(),
        threshold,
        &project_path,
        model.model_id,
        parent.id(),
        params,
        Map::new(),
        parent_grants.agent_tools.as_ref().map(|(agent, _)| agent.as_str()),
    );
    let mut child = match child {
        Ok(child) => child,
        Err(err) => {
            screen.error(&format!("Sub-agent not started: {err}"))?;
            return Ok(Report::failed("", FailureReason::FatalError, None));
        }
    };
    let child_id = child.id().to_string();
    match crate::agents::origin::carry_the_shelf_marker(parent.layout(), parent.id(), &child_id) {
        Err(why) => {
            screen.error(&format!("Sub-agent not started: {why}"))?;
            let unrecorded = end_failed(&mut child, &why);
            return Ok(Report::failed(child_id, FailureReason::FatalError, Some(why)).noting(unrecorded));
        }
        Ok(withheld) => record_the_proof_withheld(&mut child, withheld),
    }
    registration = match crate::daemon::registry::ChildRegistration::current(parent.id(), &child) {
        Ok(held) => held,
        Err(why) => {
            screen.error(&format!("Sub-agent not started: {why}"))?;
            let unrecorded = end_failed(&mut child, &why);
            return Ok(Report::failed(child_id, FailureReason::FatalError, Some(why)).noting(unrecorded));
        }
    };
    let control = registration.as_ref().map(|held| held.session());
    let _process_owner = crate::sandbox::kill::session_processes_scoped(&child_id);
    if let Some(held) = &registration { held.observe(&mut child); }


    if agent_slot.is_some() && let Some(held) = &registration { held.counted_as_agent_worker(); }
    let inheritance = Inheritance::resolve(
        &granted_tools(parent_grants),
        &project_path,
        params,
        model.model_id,
        license_of(parent, model),
    );
    let event = super::subagent::spawn_event(
        parent.next_seq(),
        &crate::events::clock::now_iso8601(),
        parent.id(),
        &child_id,
        params,
        &inheritance,
        source,
    );
    let recorded = parent.record("subagent_spawn", event.payload.clone());
    if let Err(why) = recorded {
        return Err(not_started_unrecorded(&mut child, &why.to_string()));
    }
    if let Some(mut announced) = announced_by_a_skill {
        announced.insert("child_session".into(), Value::from(child_id.clone()));
        let _ = parent.record("skill_spawn", announced);
    }

    screen.notice(&format!(
        "Sub-agent {child_id} started{}: {}",
        if params.modeless() {
            " modeless".to_string()
        } else {
            format!(" in {} mode", params.mode.as_deref().unwrap_or_default())
        },
        params.goal
    ))?;

    let at_the_spawn = parent_grants.budgets_now.clone();
    let mut budgets = match &at_the_spawn {
        Some(held) => held.for_a_child(),
        None => model
            .config
            .map(crate::tools::budget::Budgets::from_config)
            .unwrap_or_default(),
    };
    let mut grants = super::turn::Grants {
        worker_revision: parent_grants.worker_revision.clone(),
        loaded_modes: parent_grants.loaded_modes.clone(),
        session: parent_grants.child_session_rights(),
        rebel: parent_grants.rebel.clone(),
        standing: parent_grants.standing.clone(),
        authority_seen: parent_grants.authority_seen.clone(),
        authority_suspended: crate::config::authority::Authority::suspended_for_child(parent_grants),
        authority_paths: parent_grants.authority_paths.clone(),
        bash_authority: Some(parent_grants.bash_allowlist.clone()),
        route: parent_grants.route.clone(),
        reporting_enabled: parent_grants.reporting_enabled,
        queue_limits: parent_grants.queue_limits,
        agent_tools: parent_grants.agent_tools.clone(),
        platform: parent_grants.platform,
        taint: parent_grants.taint.clone(),
        bash_allowlist: parent_grants.bash_allowlist.clone(),
        egress: parent_grants.egress.clone(),
        sandbox: parent_grants.sandbox,
        tool_shapes: parent_grants.tool_shapes.clone(),
        ..super::turn::Grants::default()
    };

    if let Some(held) = &registration {
        grants.route = held.permission_route();
        grants.offered_to = Some(std::sync::Arc::new(crate::daemon::registry::OfferedTools(held.session())));
    }

    grants.inherit_fences(parent_grants);
    let installed_modes = parent_grants.loaded_modes.clone();
    grants.gates =
        crate::modes::gates::GateState::for_modes(&installed_modes, params.mode.as_slice());
    grants.recovery.set_engaged(crate::modes::recovery::engaged_by(
        &installed_modes,
        params.mode.as_slice(),
    ));
    hold_the_child_to_its_modes(
        &mut grants,
        &parent_grants.mode_policy,
        &parent_grants.mode_fallback,
        &installed_modes,
        params.mode.as_slice(),
    );

    if let Some(gate) = &params.gate
        && !gate_starts(&mut grants.gates, gate)
    {
        let reason = format!(
            "Spawn asked to start at gate `{gate}`, which mode `{}` does not declare. \
             Its gates are {}.",
            params.mode.as_deref().unwrap_or("none"),
            match grants.gates.declared_gates() {
                gates if gates.is_empty() => "none".to_string(),
                gates => gates.join(", "),
            }
        );
        let unrecorded = end_failed(&mut child, &reason);
        screen.notice(&reason)?;
        return Ok(Report::failed(
            child_id,
            FailureReason::FatalError,
            Some(reason),
        ).noting(unrecorded));
    }
    let mut context =
        a_childs_context_from_its_model(&mut child, model.installed, model.model_id, model.config);
    let prefix = match crate::cli::agent::child_prefix(
        parent.layout(),
        cwd,
        model.model_id,
        model.installed,
        params.mode.as_slice(),
        &parent_grants.loaded_modes,
        parent_grants.agent_tools.as_ref().map(|(agent, _)| agent.as_str()),
        crate::agents::origin::withholds_the_shared_memory(parent.layout(), parent.id()),
    ) {
        Ok(prefix) => prefix,
        Err(why) => {
            let unrecorded = end_failed(&mut child, &why);
            screen.notice(&why)?;
            return Ok(Report::failed(child_id, FailureReason::FatalError, Some(why)).noting(unrecorded));
        }
    };

    let loaded_modes = parent_grants.loaded_modes.clone();
    let sampling = crate::cli::agent::mode_sampling(
        &loaded_modes,
        params.mode.as_slice(),
        crate::gateway::sampling::ModeOrigin::Chosen,
        &[],
        model.config,
        model.installed,
        model.model_id,
    );

    let mut unrecorded: Vec<String> = child
        .transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated)
        .err()
        .map(|why| refused_by_the_log(&child, "its start", &why))
        .into_iter()
        .collect();

    let own_deadline = params.timeout_sec.map(|secs| Instant::now() + Duration::from_secs(secs as u64));
    let parents_deadline = parent_grants
        .turn_deadline
        .filter(|parents| own_deadline.is_none_or(|own| *parents < own));
    let deadline = parents_deadline.or(own_deadline);
    let adapter = super::detached::ChildAdapter { inner: model.adapter, control: control.clone() };
    let connect = |id: &str| match params.model {
        Some(_) => crate::cli::agent::connect_to_installed(id, model.config, model.installed),
        None => crate::cli::agent::connect_to(id, model.config, model.installed),
    }
        .map(|inner| Box::new(super::detached::ChildAdapter { inner, control: control.clone() }) as Box<dyn crate::gateway::BackendAdapter>);
    let modes_fallback = grants.mode_fallback.clone();
    let modes_turns = crate::cli::agent::mode_turn_limit(&loaded_modes, params.mode.as_slice(), &[]);
    let fallback = super::turn::FallbackChain::new(
        &crate::cli::agent::fallback_for(model.model_id, model.installed, model.config),
        &modes_fallback,
        model.installed,
        &connect,
    );
    macro_rules! run_turn { ($screen:expr) => { super::turn::run(
        $screen,
        &first_prompt(params),
        &adapter,
        model.model_id,
        model.runtime,
        &mut child,
        &prefix,
        &mut budgets,
        cwd,
        redactor,
        &mut grants,
        mcp,
        hooks,
        skills,
        &mut context,
        &super::turn::TurnOptions {
            spawn: Some(model),
            max_cycles: [parent_grants.turn_cap, params.max_turns.map(|turns| turns as usize), modes_turns]
                .into_iter()
                .flatten()
                .min(),
            capped_by_parent: true,
            deadline,
            fallback: Some(&fallback),
            capabilities: model
                .installed
                .iter()
                .find(|e| e.manifest.id == model.model_id)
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
    ) }; }
    let previous_cancel = mcp.cancel.clone();
    if let Some(session) = &control { mcp.cancel = Some(session.cancellation()); }
    let parents_loaded_tools = mcp.set_aside_the_loaded_tools();
    let ran = if registration.is_some() {
        let mut child_screen = crate::cli::ui::screen::Screen::at(
            super::detached::ChildIo { control: control.clone() },
            crate::cli::ui::statusbar::Menu::new(Vec::new(), Vec::new(), Vec::new()),
            crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::palette::Paint::Off,
            parent.layout().root().to_path_buf(),
        );
        run_turn!(&mut child_screen)
    } else {
        let parents_rate = screen.readouts.token_rate;
        let ran = run_turn!(screen);
        screen.readouts.token_rate = parents_rate;
        screen.tell_the_readouts();
        ran
    };
    mcp.cancel = previous_cancel;
    mcp.bring_back_the_loaded_tools(parents_loaded_tools);
    if let Some(at_the_spawn) = &at_the_spawn {
        parent_grants.children_spent.extend(budgets.spent_since(at_the_spawn));
    }

    if control.as_ref().is_some_and(|session| session.detached_by_shutdown()) {
        if let Err(why) = child.detach(crate::session::state::Reason::GracePeriodExpired) {
            unrecorded.push(refused_by_the_log(&child, "its detaching", &why));
        }
        screen.notice(&super::subagent::detached_child_notice(&child_id))?;
        return Ok(Report::detached(&child_id).noting(unrecorded));
    }

    let outcome: Option<(FailureReason, String)> = if control.as_ref().is_some_and(|session| session.stopped()) {
        Some((FailureReason::Killed, "The child was stopped by its operator.".into()))
    } else if let Err(err) = ran {
        Some((FailureReason::FatalError, err.to_string()))
    } else {
        why_the_child_did_not_answer(&child, params, deadline, parents_deadline.is_some())
    };

    let report_text = last_model_text(&child);
    let final_state = if control.as_ref().is_some_and(|session| session.stopped()) {
        crate::session::state::State::Killed
    } else { match &outcome {
        None => crate::session::state::State::Completed,
        Some(_) => crate::session::state::State::Failed,
    } };
    if let Some(reason) = control.as_ref().filter(|session| session.stopped()).and_then(|session| session.the_kill_reason()) {
        child.killed_because(&reason);
    }
    let ended = match &outcome {
        None => child.end(final_state, crate::session::state::Reason::TaskComplete),
        Some((reason, _)) => child.end_saying(final_state, reason.recorded_as(), reason.as_str()),
    };
    if let Err(why) = ended {
        unrecorded.push(refused_by_the_log(&child, "its ending", &why));
    }
    for said in &unrecorded {
        screen.notice(said)?;
    }

    Ok(match outcome {
        None => Report::completed(&child_id, report_text.unwrap_or_default()),
        Some((reason, detail)) => {
            screen.notice(&format!("Sub-agent {child_id} failed: {detail}"))?;
            Report::failed(&child_id, reason, report_text)
        }
    }
    .noting(unrecorded))
}

pub(super) fn refused_by_the_log(
    child: &crate::session::live::LiveSession,
    what: &str,
    why: &dyn std::fmt::Display,
) -> String {
    let said = format!(
        "Child session {}: {what} could not be written to its log ({why}), so `resolute \
         sessions` and the page may list it as running when nothing is running it.",
        child.id()
    );
    crate::daemon::log::fault(child.layout(), &said);
    said
}

fn record_the_proof_withheld(child: &mut crate::session::live::LiveSession, withheld: Option<String>) {
    if let Some(why) = withheld {
        let mut said = Map::new();
        said.insert("source".into(), Value::from("daemon"));
        said.insert("message".into(), Value::from(why));
        said.insert("recoverable".into(), Value::from(true));
        let _ = child.record("error", said);
    }
}

pub(super) fn end_failed(child: &mut crate::session::live::LiveSession, why: &str) -> Vec<String> {
    let mut unrecorded = Vec::new();
    if let Err(err) = child.transition(crate::session::state::State::Running, crate::session::state::Reason::Error) {
        unrecorded.push(refused_by_the_log(child, "its start", &err));
    }
    if let Err(err) = child.end_saying(crate::session::state::State::Failed, crate::session::state::Reason::Error, why) {
        unrecorded.push(refused_by_the_log(child, "its ending", &err));
    }
    unrecorded
}

fn with_unrecorded(said: String, unrecorded: &[String]) -> String {
    std::iter::once(said).chain(unrecorded.iter().cloned()).collect::<Vec<_>>().join(" ")
}

pub(super) fn first_prompt(params: &SpawnParams) -> String {
    match &params.context {
        Some(context) if !context.trim().is_empty() => {
            format!("{}\n\nContext:\n{context}", params.goal)
        }
        _ => params.goal.clone(),
    }
}

pub fn the_last_turn_asked_for_nothing(child: &crate::session::live::LiveSession) -> bool {
    child
        .events()
        .iter()
        .rev()
        .find(|e| e.event_type == "model_turn")
        .is_some_and(|turn| {
            turn.payload
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_none_or(|calls| calls.is_empty())
        })
}

pub(super) fn why_the_child_did_not_answer(
    child: &crate::session::live::LiveSession,
    params: &super::subagent::SpawnParams,
    deadline: Option<Instant>,
    bound_by_the_parent: bool,
) -> Option<(FailureReason, String)> {
    use crate::session::live::TurnFailure;
    let out_of_time = || match (bound_by_the_parent, params.timeout_sec) {
        (true, Some(own)) => format!(
            "the parent's turn ran out of the time its --timeout or timeout_sec gave it \
             before the child answered, inside the child's own {own}s"
        ),
        (true, None) => "the parent's turn ran out of the time its --timeout or timeout_sec \
             gave it before the child answered"
            .to_string(),
        (false, Some(own)) => format!("the child exceeded {own}s"),
        (false, None) => "the child's turn ran out of time".to_string(),
    };
    if let Some(why) = child.the_turn_that_failed() {
        return Some(match why {
            TurnFailure::ModelChainExhausted => (
                FailureReason::ModelChainExhausted,
                format!("the child's model call failed: {}", why.what_happened()),
            ),
            TurnFailure::OutOfTime => (FailureReason::Timeout, out_of_time()),
            TurnFailure::GatewayError | TurnFailure::NoFallbackChain | TurnFailure::RepeatedRefusal => (
                FailureReason::FatalError,
                format!("the child's model call failed: {}", why.what_happened()),
            ),
            TurnFailure::Interrupted => (
                FailureReason::Killed,
                "the child's turn was stopped before it answered".to_string(),
            ),
            TurnFailure::OverBudget => (
                FailureReason::FatalError,
                "the child's agent reached its spending limit before the work was finished".to_string(),
            ),
            TurnFailure::StoppedByAHook | TurnFailure::HeldBack | TurnFailure::LogRefused | TurnFailure::DoesNotFit => (
                FailureReason::FatalError,
                format!("the child's turn stopped before it finished: {}", why.what_happened()),
            ),
        });
    }
    if the_last_turn_asked_for_nothing(child) {
        return None;
    }
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Some((FailureReason::Timeout, out_of_time()));
    }
    if let Some(turns) = params.max_turns
        && child.turns() >= u64::from(turns)
    {
        return Some((
            FailureReason::MaxTurnsExceeded,
            format!("the child used all {turns} of its turns"),
        ));
    }
    Some((
        FailureReason::FatalError,
        format!(
            "the child's turn ended before it answered, after {}{}",
            match params.max_turns {
                Some(turns) => format!("{} of its {turns} turns", child.turns()),
                None => format!("{} turns", child.turns()),
            },
            the_last_error(child)
                .map(|why| format!(": {why}"))
                .unwrap_or_default()
        ),
    ))
}

fn the_last_error(child: &crate::session::live::LiveSession) -> Option<String> {
    child
        .events()
        .iter()
        .rev()
        .find(|e| e.event_type == "error")
        .and_then(|e| e.payload.get("message").and_then(Value::as_str))
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
}

pub(super) fn last_model_text(child: &crate::session::live::LiveSession) -> Option<String> {
    let events = child.events();
    let last = events.iter().rev().find(|e| e.event_type == "model_turn")?;
    let text = last
        .payload
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())?;
    Some(match crate::session::live::what_cut_the_answer(&last.payload) {
        Some(cut) => format!("{cut}\n\n{text}"),
        None => text,
    })
}

fn not_started_unrecorded(
    child: &mut crate::session::live::LiveSession,
    why: &str,
) -> std::io::Error {
    let said = format!(
        "The sub-agent was not started: the session log refused the record of starting \
         it ({why}), and a sub-agent does not run unrecorded. Free space on the disk the \
         session log is on, then try again."
    );
    let unrecorded = end_failed(child, &said);
    std::io::Error::other(with_unrecorded(said, &unrecorded))
}

fn depth_of(parent: &crate::session::live::LiveSession) -> u32 {
    let mut depth = 1;
    let mut current = parent
        .events()
        .iter()
        .find(|e| e.event_type == "session_start")
        .and_then(|e| e.payload.get("parent_session").and_then(Value::as_str))
        .map(str::to_string);
    while let Some(id) = current.take() {
        depth += 1;
        if depth > super::subagent::NESTING_WARN_DEPTH + 5 {
            break;
        }
        current = parent_of(parent.layout(), &id);
    }
    depth
}

fn parent_of(layout: &crate::storage::Layout, session: &str) -> Option<String> {
    crate::session::Meta::read(layout, session)?.parent_session
}

fn granted_tools(grants: &super::turn::Grants) -> Vec<String> {
    let mut tools: Vec<String> = grants
        .session.session_rights_now()
        .iter()
        .chain(grants.standing.iter())
        .map(|g| g.tool.clone())
        .collect();
    tools.sort();
    tools.dedup();
    tools
}

fn license_of(
    parent: &crate::session::live::LiveSession,
    model: &ModelContext<'_>,
) -> crate::events::LicenseClass {
    let (overrides, _) = crate::gateway::registry::Overrides::load(parent.layout());
    crate::gateway::registry::license_class_of(
        model.installed,
        &overrides,
        model.model_id,
        model.config,
    )
}

fn the_gate_it_names_is_not_declared(
    params: &SpawnParams,
    installed: &[crate::modes::package::ModePackage],
) -> Option<String> {
    let gate = params.gate.as_deref()?;
    let mut gates = crate::modes::gates::GateState::for_modes(installed, params.mode.as_slice());
    if gates.start_at(gate) {
        return None;
    }
    Some(format!(
        "Spawn asked to start at gate `{gate}`, which mode `{}` does not declare. Its gates are {}.",
        params.mode.as_deref().unwrap_or("none"),
        match gates.declared_gates() {
            declared if declared.is_empty() => "none".to_string(),
            declared => declared.join(", "),
        }
    ))
}

fn the_mode_it_names_is_not_there(
    layout: &crate::storage::Layout,
    params: &SpawnParams,
    held: &[crate::modes::package::ModePackage],
) -> Option<String> {
    let name = params.mode.as_deref()?;
    if held.iter().any(|mode| mode.name == name) {
        return None;
    }
    let (loaded, faults) = crate::context::load::modes_and_faults(layout);
    if loaded.iter().any(|mode| mode.name == name) {
        return Some(format!(
            "mode `{name}` was installed after this session started, so this session does not \
             have it and a child of it does not either. A new session has it."
        ));
    }
    let named = format!("`{name}`");
    Some(match faults.iter().find(|fault| fault.contains(&named)) {
        Some(fault) => format!(
            "mode `{name}` is installed and did not load, so the \
             child would run without it. {fault}"
        ),
        None => format!(
            "no mode named `{name}` is installed, so the child would \
             run without it. The installed modes are {}.",
            match loaded.is_empty() {
                true => "none".to_string(),
                false => loaded.iter().map(|mode| format!("`{}`", mode.name)).collect::<Vec<_>>().join(", "),
            }
        ),
    })
}

fn hold_the_child_to_its_modes(
    grants: &mut super::turn::Grants,
    parent: &crate::sandbox::classifier::ModePolicy,
    parent_fallback: &crate::gateway::fallback::ModeOverride,
    installed: &[crate::modes::package::ModePackage],
    modes: &[String],
) {
    grants.mode_fallback = crate::gateway::fallback::compose([
        parent_fallback,
        &crate::cli::agent::mode_fallback_override(installed, modes),
    ]);
    let packages: Vec<&crate::modes::package::ModePackage> = modes
        .iter()
        .filter_map(|name| installed.iter().find(|p| &p.name == name))
        .collect();
    let any = |asked: fn(&crate::modes::package::ModePackage) -> bool| {
        packages.iter().any(|package| asked(package))
    };
    grants.mode_policy = crate::sandbox::classifier::ModePolicy {
        disable_model_layer: parent.disable_model_layer
            || any(|p| p.classifier.disable_model_layer),
        force_prompt_unmatched: parent.force_prompt_unmatched
            || any(|p| p.classifier.force_prompt_unmatched),
        trust_read_verdicts: parent.trust_read_verdicts
            && packages.iter().all(|p| p.classifier.trust_read_verdicts),
        disable_allowlist: parent.disable_allowlist || any(|p| p.classifier.disable_allowlist),
    };
    if grants.mode_policy.disable_allowlist {
        grants.bash_allowlist = crate::taxonomy::allowlist::Allowlist::switched_off();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_live_parent_keeps_its_grants_for_a_background_child_until_session_end() {
        let layout=layout("live-parent-grants");let mut live=parent(&layout);
        live.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let mut grants=super::super::turn::Grants::default();
        grants.session.add_session_right(crate::sandbox::grants::Grant::session("Spawn",crate::sandbox::grants::Scope::new("neutral","**"),1,"operator"));
        live.hold_session_grants(&grants.session);
        let child=super::super::turn::Grants {session:grants.child_session_rights(),..Default::default()};
        drop(grants);
        let held=|child: &super::super::turn::Grants| matches!(crate::sandbox::grants::check("Spawn","neutral","",&child.standing,&child.session_rights_for_call(),&[]),crate::sandbox::grants::Decision::AllowedBySession{..});
        assert!(held(&child),"a live parent lost its background child's grant at the end of a turn");
        live.end(crate::session::state::State::Completed,crate::session::state::Reason::TaskComplete).unwrap();
        let later=held(&child);eprintln!("live_parent_lifetime: turn_return_covered=true parent_completed_covered={later}");assert!(!later,"a completed parent's grant still covers its child");
    }

    use super::*;

    #[test]
    fn a_child_started_without_its_parents_paired_proof_says_why_in_its_own_log() {
        let l = layout("proof-withheld-recorded");
        let mut child = parent(&l);
        record_the_proof_withheld(&mut child, None);
        let quiet = std::fs::read_to_string(l.session(child.id()).join("events.jsonl")).unwrap();
        record_the_proof_withheld(&mut child, Some("the proof could not be read; pair the chat again from Settings".into()));
        let said = std::fs::read_to_string(l.session(child.id()).join("events.jsonl")).unwrap();
        let recorded: Vec<Value> = said.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).filter(|event| event["type"] == "error").collect();
        eprintln!("proof withheld: error events before {}, after {}: {recorded:?}", quiet.matches("\"type\":\"error\"").count(), recorded.len());
        assert!(!quiet.contains("\"type\":\"error\""), "the control failed: a carried proof recorded an error");
        assert!(recorded.iter().any(|event| event["payload"]["message"].as_str().is_some_and(|message| message.contains("pair the chat again")) && event["payload"]["recoverable"] == true), "the withheld proof was not recorded in the child's log: {said}");
    }

    #[test]
    fn guarded_window_a_child_keeps_the_configured_bound_without_a_manifest() {
        let l = layout("child-window-bound");
        std::fs::write(l.root().join("config.toml"), "[model]\nbackend = \"openai\"\nid = \"test/model\"\ncontext_length = 2048\n").unwrap();
        let config = crate::config::load(&crate::config::load::Paths {
            system_dir: l.root().join("no-system"), user_dir: l.root().to_path_buf(), project_dir: l.root().join("no-project"),
        }).unwrap();
        let mut child = parent(&l);
        let context = a_childs_context_from_its_model(&mut child, &[], "test/model", Some(&config));
        assert_eq!(context.window(), 2048, "the child's configured window was dropped");
    }

    #[test]
    fn a_child_stubs_and_sizes_its_context_as_its_model_declares() {
        use crate::gateway::manifest::{Fallback, InstructionTier, Manifest, Sampling};
        let l = layout("spawn-manifest-thresholds");
        let manifest = Manifest {
            id: "small/model".into(), name: "Small".into(), description: None,
            backend: "openai_compat".into(), license_class: "own".into(), added_at: None,
            added_by: None, config_key: "custom".into(),
            sampling: Sampling { temperature: None, max_tokens: None, top_p: None },
            window: 16_000, oversized_threshold: None, ingestion_stub_bytes: Some(200),
            pruning_threshold: None, compaction_threshold: None, tool_calls: None, vision: None,
            instruction_tier: InstructionTier::High, fallback: Fallback::default(), unknown_fields: Vec::new(),
        };
        let installed = vec![crate::gateway::store::Entry { manifest, dir: l.root().to_path_buf() }];
        let mut child = crate::session::live::LiveSession::start(
            &l, crate::storage::perms::Policy::default(), 4096, "/proj", "small/model",
            Map::new(), None, None, None, None,
        )
        .unwrap();
        let context = a_childs_context_from_its_model(&mut child, &installed, "small/model", None);
        assert_eq!(context.window(), 16_000, "the child's window is not its model's");
        assert_eq!(child.serving_model_id(), Some("small/model"), "a child's model events would not name the model serving it");
        let mut payload = Map::new();
        payload.insert("call_id".into(), Value::from("c1"));
        payload.insert("tool".into(), Value::from("Read"));
        payload.insert("success".into(), Value::from(true));
        payload.insert("result".into(), serde_json::json!({"content": "x".repeat(2000)}));
        payload.insert("duration_ms".into(), Value::from(0));
        payload.insert("storage".into(), Value::from("inline"));
        child.record("tool_result", payload).unwrap();
        let result = child.events().into_iter().find(|e| e.event_type == "tool_result").unwrap();
        assert_eq!(
            result.payload.get("stubbed_at_ingestion"),
            Some(&Value::Bool(true)),
            "a child ignored its model's ingestion threshold: {result:?}"
        );
    }

    #[test]
    fn a_sub_agent_whose_start_was_not_recorded_is_ended_before_it_runs() {
        let l = layout("spawn-unrecorded");
        let mut child = crate::session::live::LiveSession::start(
            &l,
            crate::storage::perms::Policy::default(),
            4096,
            "/proj",
            "test/model",
            Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let id = child.id().to_string();
        let said = not_started_unrecorded(&mut child, "disk full").to_string();
        assert!(said.contains("was not started") && said.contains("disk full"), "{said}");
        drop(child);
        let meta = crate::session::Meta::read(&l, &id).expect("the child's meta");
        assert_eq!(
            meta.state,
            crate::session::state::State::Failed,
            "a sub-agent whose start the parent's log refused was left able to run"
        );
    }

    #[test]
    fn a_child_is_said_to_have_used_its_turns_only_when_it_used_them() {
        let layout = layout("why-no-answer");
        let mut child = parent(&layout);
        let call = crate::gateway::ToolCall {
            tool: "Read".into(),
            args: Map::new(),
            call_id: "c1".into(),
        };
        child.model_turn(None, &[call], "tool_calls", None, None, false, 0).unwrap();
        let mut error = Map::new();
        error.insert("source".into(), Value::from("daemon"));
        error.insert("message".into(), Value::from("the result could not be kept"));
        error.insert("recoverable".into(), Value::from(false));
        child.record("error", error).unwrap();
        let later = Instant::now() + std::time::Duration::from_secs(600);

        let mut params = super::super::subagent::SpawnParams::new("look");
        params.max_turns = Some(5);
        let (reason, said) = why_the_child_did_not_answer(&child, &params, Some(later), false)
            .expect("a child that asked for a tool and stopped did not answer");
        assert_eq!(
            reason,
            FailureReason::FatalError,
            "a child that stopped after 1 of 5 turns was reported as having used them all: {said}"
        );
        assert!(
            said.contains("after 1 of its 5 turns") && said.contains("the result could not be kept"),
            "{said}"
        );

        params.max_turns = Some(1);
        let (reason, said) = why_the_child_did_not_answer(&child, &params, Some(later), false).unwrap();
        assert_eq!(reason, FailureReason::MaxTurnsExceeded, "{said}");

        child.note_the_turn_failed(crate::session::live::TurnFailure::OutOfTime);
        let (reason, _) = why_the_child_did_not_answer(&child, &params, Some(later), false).unwrap();
        assert_eq!(reason, FailureReason::Timeout, "a child that ran out of time was reported otherwise");
        let (reason, said) = why_the_child_did_not_answer(&child, &params, Some(later), true).unwrap();
        assert_eq!(reason, FailureReason::Timeout, "{said}");
        assert!(said.contains("the parent's turn ran out"), "a child cut short by its parent's time blamed its own: {said}");

        for failure in [
            crate::session::live::TurnFailure::ModelChainExhausted,
            crate::session::live::TurnFailure::GatewayError,
            crate::session::live::TurnFailure::StoppedByAHook,
            crate::session::live::TurnFailure::LogRefused,
        ] {
            child.note_the_turn_failed(failure);
            let (_, said) = why_the_child_did_not_answer(&child, &params, Some(later), false).unwrap();
            assert!(
                !said.contains(failure.as_str()) && said.contains(failure.what_happened()),
                "a failed sub-agent's reason names its code instead of saying what happened: {said}"
            );
        }
    }

    #[test]
    fn a_child_whose_ending_the_log_refused_is_named_to_its_parent_and_the_daemon_log() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("spawn-unended");
        let mut child = crate::session::live::LiveSession::start(
            &l,
            crate::storage::perms::Policy::default(),
            4096,
            "/proj",
            "test/model",
            Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let id = child.id().to_string();
        let events = l.session(&id).join("events.jsonl");
        assert!(events.is_file(), "the fixture's log is not where it looked: {}", events.display());
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o444)).unwrap();
        let said = not_started_unrecorded(&mut child, "disk full").to_string();
        let report = Report::failed(&id, FailureReason::FatalError, None).noting(end_failed(&mut child, "again"));
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o644)).unwrap();
        let still = crate::session::Meta::read(&l, &id).map(|meta| meta.state);
        if still == Some(crate::session::state::State::Failed) {
            crate::enforcement::stood_down(
                "a child session whose log refuses its ending",
                Some("this account wrote to a mode-0444 log, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            said.contains(&id) && said.contains("could not be written"),
            "a child whose ending the log refused was not named to its parent: {said}"
        );
        let payload = report.to_result_payload();
        assert!(
            payload.get("unrecorded").is_some_and(|lines| lines.to_string().contains(&id)),
            "the parent's tool_result does not name the child left unended: {payload:?}"
        );
        let logged = crate::daemon::log::file_this_process_writes(&l);
        let daemon_log = std::fs::read_to_string(&logged).unwrap_or_else(|e| panic!("{}: {e}", logged.display()));
        assert!(
            daemon_log.contains(&id),
            "the daemon log says nothing about the child left unended: {daemon_log}"
        );
    }

    fn layout(tag: &str) -> crate::storage::Layout {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-spawn-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::storage::Layout::at(dir)
    }

    fn parent(layout: &crate::storage::Layout) -> crate::session::live::LiveSession {
        let project = layout.root().join("project");
        std::fs::create_dir_all(&project).unwrap();
        crate::session::live::LiveSession::start(
            layout,
            crate::storage::perms::Policy::default(),
            4096,
            project.to_str().unwrap(),
            "test/model",
            Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_child_detached_by_shutdown_is_named_to_its_parent_and_its_report_reaches_the_parent_when_it_finishes() {
        use crate::session::state::State;
        let layout = layout("detached-child");
        let mut parent = parent(&layout);
        parent.transition(State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        parent.user_msg("spawn a reviewer").unwrap();
        let args = serde_json::json!({"goal": "review auth.py"}).as_object().cloned().unwrap();
        let call = crate::gateway::ToolCall { tool: "Spawn".into(), args: args.clone(), call_id: "sp1".into() };
        let usage = crate::gateway::Usage { tokens_in: Some(5), tokens_out: Some(2), cost: None, ..Default::default() };
        parent.model_turn(None, &[call], "tool_calls", Some(usage), None, false, 10).unwrap();
        let mut called = Map::new();
        called.insert("tool".into(), Value::from("Spawn"));
        called.insert("call_id".into(), Value::from("sp1"));
        called.insert("args".into(), Value::Object(args));
        called.insert("budget_remaining".into(), serde_json::json!({"session": 9, "turn": 9}));
        parent.record("tool_call", called).unwrap();
        let params = SpawnParams::new("review auth.py");
        let mut child = crate::session::live::LiveSession::start_child(&layout, crate::storage::perms::Policy::default(), 4096, "/tmp/project", "test/model", parent.id(), &params, Map::new(), None).unwrap();
        let mut spawned = Map::new();
        spawned.insert("child_session".into(), Value::from(child.id()));
        spawned.insert("parent_session".into(), Value::from(parent.id()));
        spawned.insert("goal".into(), Value::from("review auth.py"));
        spawned.insert("spawn_source".into(), Value::from("spawn_tool"));
        parent.record("subagent_spawn", spawned).unwrap();
        child.transition(State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        child.detach(crate::session::state::Reason::GracePeriodExpired).unwrap();

        let told = parent
            .history(crate::context::staleness::DEFAULT_PIN_BUDGET)
            .into_iter()
            .find(|m| m.call_id.as_deref() == Some("sp1"))
            .expect("the Spawn call was left unanswered")
            .content;
        assert_eq!(told, crate::session::subagent::detached_child_notice(child.id()));
        assert!(told.contains(&format!("resolute resume {}", child.id())), "{told}");

        child.transition(State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        child.model_turn(Some("auth.py is fine"), &[], "stop", Some(usage), None, false, 10).unwrap();
        child.end(State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        let drained = super::super::detached::drain(&layout, parent.id());
        assert_eq!(drained.delivered.len(), 1, "the finished child's report never reached its parent");
        assert_eq!(drained.delivered[0].call_id, "sp1");
        assert_eq!(drained.delivered[0].result["report"], "auth.py is fine");
    }

    #[test]
    fn a_child_that_was_never_detached_leaves_its_report_to_the_spawn_that_waited() {
        use crate::session::state::State;
        let layout = layout("attached-child");
        let mut parent = parent(&layout);
        parent.transition(State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let args = serde_json::json!({"goal": "review auth.py"}).as_object().cloned().unwrap();
        let call = crate::gateway::ToolCall { tool: "Spawn".into(), args: args.clone(), call_id: "sp1".into() };
        parent.model_turn(None, &[call], "tool_calls", None, None, false, 10).unwrap();
        let mut called = Map::new();
        called.insert("tool".into(), Value::from("Spawn"));
        called.insert("call_id".into(), Value::from("sp1"));
        called.insert("args".into(), Value::Object(args));
        called.insert("budget_remaining".into(), serde_json::json!({"session": 9, "turn": 9}));
        parent.record("tool_call", called).unwrap();
        let params = SpawnParams::new("review auth.py");
        let mut child = crate::session::live::LiveSession::start_child(&layout, crate::storage::perms::Policy::default(), 4096, "/tmp/project", "test/model", parent.id(), &params, Map::new(), None).unwrap();
        let mut spawned = Map::new();
        spawned.insert("child_session".into(), Value::from(child.id()));
        spawned.insert("parent_session".into(), Value::from(parent.id()));
        spawned.insert("goal".into(), Value::from("review auth.py"));
        spawned.insert("spawn_source".into(), Value::from("spawn_tool"));
        parent.record("subagent_spawn", spawned).unwrap();
        child.transition(State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        child.end(State::Completed, crate::session::state::Reason::TaskComplete).unwrap();
        assert!(super::super::detached::drain(&layout, parent.id()).delivered.is_empty(), "a child the waiting Spawn answers itself also left its report in the inbox");
    }

    #[test]
    fn a_child_is_a_sibling_on_disk_carrying_its_parent_in_the_log() {
        let layout = layout("sibling");
        let parent = parent(&layout);
        let params = SpawnParams::new("review auth.py");
        let child = crate::session::live::LiveSession::start_child(
            &layout,
            crate::storage::perms::Policy::default(),
            4096,
            "/tmp/project",
            "test/model",
            parent.id(),
            &params,
            Map::new(),
            None,
        )
        .unwrap();

        assert_eq!(
            layout.session(child.id()).parent(),
            layout.session(parent.id()).parent(),
            "the child directory must sit beside the parent, not inside it"
        );
        let start = &child.events()[0];
        assert_eq!(start.event_type, "session_start");
        assert_eq!(
            start.payload["parent_session"],
            Value::from(parent.id().to_string())
        );
        assert_eq!(parent_of(&layout, child.id()).as_deref(), Some(parent.id()));
    }

    #[test]
    fn the_child_count_comes_from_the_parents_log_and_falls_as_children_finish() {
        let layout = layout("count");
        let mut parent = parent(&layout);
        assert_eq!(live_children(&parent), 0);

        let mut spawn = Map::new();
        spawn.insert("child_session".into(), Value::from("s_child001"));
        spawn.insert("parent_session".into(), Value::from(parent.id()));
        spawn.insert("goal".into(), Value::from("do a thing"));
        spawn.insert("inherited_permissions".into(), Value::Array(vec![]));
        spawn.insert("max_turns".into(), Value::from(50));
        spawn.insert("timeout_sec".into(), Value::from(600));
        spawn.insert("spawn_source".into(), Value::from("spawn_tool"));
        parent.record("subagent_spawn", spawn).unwrap();
        assert_eq!(live_children(&parent), 1);

        let mut result = Map::new();
        result.insert("call_id".into(), Value::from("c1"));
        result.insert("tool".into(), Value::from("Spawn"));
        result.insert("success".into(), Value::from(true));
        result.insert(
            "result".into(),
            serde_json::json!({"child_session_id": "s_child001", "status": "completed"}),
        );
        result.insert("duration_ms".into(), Value::from(1));
        result.insert("storage".into(), Value::from("inline"));
        parent.record("tool_result", result).unwrap();
        assert_eq!(live_children(&parent), 0);
    }

    #[test]
    fn the_first_prompt_is_the_goal_and_the_context_and_nothing_else() {
        let mut params = SpawnParams::new("review auth.py");
        assert_eq!(first_prompt(&params), "review auth.py");
        params.context = Some("the file changed in commit abc123".into());
        let prompt = first_prompt(&params);
        assert!(prompt.starts_with("review auth.py"));
        assert!(prompt.contains("commit abc123"));
        params.context = Some("   ".into());
        assert_eq!(first_prompt(&params), "review auth.py");
    }

    #[test]
    fn depth_counts_one_for_a_top_level_parent() {
        let layout = layout("depth");
        let parent = parent(&layout);
        assert_eq!(depth_of(&parent), 1);
        assert!(super::super::subagent::nesting_refusal(1).is_none());
    }

    #[test]
    fn a_child_is_held_to_the_fallback_its_parents_modes_allow() {
        let parent = crate::gateway::fallback::ModeOverride::Restrict(vec!["local/model".into()]);
        let mut child = super::super::turn::Grants::default();
        super::hold_the_child_to_its_modes(&mut child, &crate::sandbox::classifier::ModePolicy::default(), &parent, &[], &[]);
        assert_eq!(
            child.mode_fallback, parent,
            "a child spawned with no mode fell back past the models its parent's modes allow"
        );
        let mut unrestricted = super::super::turn::Grants::default();
        super::hold_the_child_to_its_modes(
            &mut unrestricted,
            &crate::sandbox::classifier::ModePolicy::default(),
            &crate::gateway::fallback::ModeOverride::None,
            &[],
            &[],
        );
        assert_eq!(unrestricted.mode_fallback, crate::gateway::fallback::ModeOverride::None, "the control failed");
    }

    #[test]
    fn a_child_keeps_whatever_its_parent_classifies_more_strictly() {
        let parent = crate::sandbox::classifier::ModePolicy {
            disable_model_layer: true,
            force_prompt_unmatched: true,
            trust_read_verdicts: false,
            disable_allowlist: true,
        };
        let mut child = super::super::turn::Grants::default();
        super::hold_the_child_to_its_modes(&mut child, &parent, &crate::gateway::fallback::ModeOverride::None, &[], &[]);
        assert_eq!(child.mode_policy, parent);
        assert!(
            !child.bash_allowlist.covers("ls -la"),
            "a child whose parent disabled the allowlist still reads from it"
        );
    }

    #[test]
    fn granted_tools_are_deduplicated_across_both_grant_kinds() {
        let mut grants = super::super::turn::Grants::default();
        grants.session.add_session_right(crate::sandbox::grants::Grant::session(
            "Read",
            crate::sandbox::grants::Scope::new("evidence", "./**"),
            1,
            "operator",
        ));
        grants.session.add_session_right(crate::sandbox::grants::Grant::session(
            "Read",
            crate::sandbox::grants::Scope::new("evidence", "./**"),
            2,
            "operator",
        ));
        assert_eq!(granted_tools(&grants), vec!["Read".to_string()]);
    }
}

#[cfg(test)]
mod what_a_child_inherits {
    #[test]
    fn a_spawned_session_carries_the_parents_settings() {
        let source = include_str!("spawn.rs");
        let body = crate::reachability::strip_test_blocks(source);
        let built = body.matches("..super::turn::Grants::default()").count();
        assert!(
            built >= 2,
            "fewer than two spawn paths build their grants from the default, so \
             this test holds nothing: {built} found"
        );
        assert_eq!(
            body.matches("hold_the_child_to_its_modes(\n").count()
                - body.matches("fn hold_the_child_to_its_modes(\n").count(),
            built,
            "a child session is built without its mode's classifier policy"
        );
        for field in [
            "reporting_enabled:",
            "queue_limits:",
            "agent_tools: parent_grants",
            "platform: parent_grants",
            "taint: parent_grants",
            "bash_allowlist: parent_grants",
            "egress: parent_grants",
            "sandbox: parent_grants",
            "tool_shapes: parent_grants",
        ] {
            assert_eq!(
                body.matches(field).count(),
                built,
                "a child session is built without `{field}`, so a setting the operator \
                 chose reaches the parent and stops there"
            );
        }
        assert_eq!(
            body.matches("question_window").count(),
            0,
            "a child session is given a question window, so its permission question lapses \
             instead of waiting until it is answered or the child ends"
        );
    }
}

fn plan_approval_applies(parent: &super::turn::Grants, params: &SpawnParams) -> Option<String> {
    use crate::modes::sentinel::Source;
    if !crate::modes::gates::GateState::for_modes(&parent.loaded_modes, params.mode.as_slice()).active() {
        return None;
    }
    let toggled = (parent.plan_source == Source::SessionToggle).then_some(parent.plan_approval);
    let written = (parent.plan_source == Source::Config).then_some(parent.plan_approval);
    let from_mode = params
        .mode
        .as_deref()
        .and_then(|name| parent.loaded_modes.iter().find(|mode| mode.name == name))
        .and_then(|mode| mode.policy.plan_approval.then_some(true));
    let (on, source) = crate::modes::sentinel::resolve(toggled, written, from_mode);
    on.then(|| match source {
        Source::SessionToggle => "this session turned plan approval on, and a sub-agent has nobody to \
             review its plan. Run the work in this session, or ask the operator, who can turn plan approval off \
             with `/plan off`."
            .to_string(),
        Source::Config => "your configuration turns plan approval on with plan_approval, and a sub-agent \
             has nobody to review its plan. Run the work in this session; plan_approval in your configuration applies to \
             every sub-agent whose mode has gates."
            .to_string(),
        _ => "this mode asks for plan approval, and a sub-agent has nobody to review its plan. Run the \
             work in this session, or start the sub-agent in a mode without plan approval."
            .to_string(),
    })
}

fn parent_write_hold(grants: &super::turn::Grants) -> Option<String> {
    if matches!(grants.gates.check_write(crate::events::ActionClass::Write), crate::modes::gates::Decision::Block(_)) {
        return Some("the parent has an enforced write gate. Resolve that gate before delegating work.".to_string());
    }
    if grants.recovery.has_write_hold() {
        return Some("the parent has a recovery write hold. Resolve that hold before delegating work.".to_string());
    }
    None
}

fn reserve_child_slot(parent: &crate::session::live::LiveSession, grants: &super::turn::Grants) -> Result<Option<crate::agents::inflight::Running>, String> {
    if grants.agent_tools.is_none() { return Ok(None); }
    crate::daemon::registry::reserve_agent_child_slot(parent.layout(), parent.id()).map_err(|why| {
        match grants.agent_tools.as_ref() {
            Some((name, runtime)) => format!("Agent `{name}` permits at most {} concurrent sessions. {why}", runtime.max_concurrent_sessions),
            None => why,
        }
    })
}

#[cfg(test)]
mod agent_child_gates {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    struct NeverCalled(Arc<AtomicUsize>);
    impl crate::gateway::BackendAdapter for NeverCalled {
        fn endpoint(&self) -> crate::gateway::EndpointIdentity { crate::gateway::EndpointIdentity::of_adapter_and_base_url("NeverCalled", "test://nevercalled") }
        fn id(&self) -> &str { "admission-control" }
        fn complete(&self, _: crate::gateway::CompletionRequest) -> crate::gateway::BoxStream<'_, Result<crate::gateway::StreamChunk, crate::gateway::AdapterError>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(tokio_stream::iter(vec![Err(crate::gateway::AdapterError::InvalidRequest("fixture refuses without a model call".into()))]))
        }
        fn list_models(&self) -> crate::gateway::BoxFuture<'_, Result<Vec<crate::gateway::ModelInfo>, crate::gateway::AdapterError>> { Box::pin(async { Ok(vec![]) }) }
        fn health_check(&self) -> crate::gateway::BoxFuture<'_, Result<bool, crate::gateway::AdapterError>> { Box::pin(async { Ok(true) }) }
        fn capabilities(&self) -> crate::gateway::AdapterCapabilities { crate::gateway::AdapterCapabilities::for_adapter(crate::gateway::AdapterId::OpenAiCompat) }
    }
    fn detached_attempt(failure: &str) {
            let root = crate::storage::scratch::root().join(format!("detached-failure-{failure}-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            let layout = crate::storage::Layout::at(&root);
            let mut parent = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, root.to_str().unwrap(), "test/model", Map::new(), None, None, None, None).unwrap();
            parent.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
            let seen = Arc::new(AtomicUsize::new(0));
            let capture = Arc::clone(&seen);
            let detached = super::super::detached::Detached {
                connect: Arc::new(move || { capture.fetch_add(1, Ordering::SeqCst); Err("fixture stops before connecting to a model".into()) }),
                model_id: "test/model".into(), installed: vec![], config: None,
            };
            let adapter = NeverCalled(Arc::clone(&seen));
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let model = ModelContext { adapter: &adapter, model_id: "test/model", runtime: &runtime, config: None, installed: &[], detached: None };
            let mut grants = super::super::turn::Grants::default();
            let mut params = SpawnParams::new("bounded check");
            if failure == "gate" {
                let text = "[mode]\nname = \"gated\"\nversion = \"1.0.0\"\nsummary = \"bounded\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"Work in gates: SCOPE -> VERIFY.\"\n[policy]\nenforce_gates = [\"SCOPE\"]\n";
                grants.loaded_modes.push(crate::modes::package::load("gated", text).unwrap().0);
                params.mode = Some("gated".into());
                params.gate = Some("SCOPE".into());
            }
            let mut screen = crate::cli::ui::screen::Screen::at(super::super::detached::Headless, crate::cli::ui::statusbar::Menu::new(vec![], vec![], vec![]), crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::palette::Paint::Off, crate::storage::scratch::root());
            super::super::detached::REFUSED_START.with(|held| held.set(failure == "start"));
            REFUSED_DETACHED_GATE.with(|held| held.set(failure == "gate"));
            let launched = run_detached(&mut screen, &mut parent, &params, SpawnSource::SpawnTool, &model, &detached, "bounded", &root, &grants);
            super::super::detached::REFUSED_START.with(|held| held.set(false));
            REFUSED_DETACHED_GATE.with(|held| held.set(false));
            super::super::detached::let_background_children_finish();
            assert_eq!(launched.is_ok(), failure == "ordinary", "{failure}: {launched:?}");
            let children: Vec<_> = std::fs::read_dir(layout.sessions()).unwrap().flatten()
                .filter_map(|entry| crate::session::Meta::read(&layout, &entry.file_name().to_string_lossy()))
                .filter(|meta| meta.session_id != parent.id()).collect();
            assert_eq!(children.len(), 1, "{failure}: the gate did not create a child");
            assert_eq!(children[0].state, crate::session::state::State::Failed, "{failure}: a child that never started remains live");
            let child_events = crate::session::reading::of_session(&layout, &children[0].session_id).unwrap().events;
            assert_eq!(child_events.iter().filter(|event| event.event_type == "session_end").count(), 1);
            assert_eq!(live_children(&parent), 0);
            assert_eq!(seen.load(Ordering::SeqCst), usize::from(failure == "ordinary"));
            drop(parent);
            std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_synchronous_late_gate_refusal_ends_the_created_child() {
        let root = crate::storage::scratch::root().join(format!("sync-gate-refusal-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let mut parent = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, root.to_str().unwrap(), "test/model", Map::new(), None, None, None, None).unwrap();
        parent.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let adapter = NeverCalled(Arc::clone(&seen));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let model = ModelContext { adapter:&adapter, model_id:"test/model", runtime:&runtime, config:None, installed:&[], detached:None };
        let mut grants = super::super::turn::Grants::default();
        let text = "[mode]\nname = \"gated\"\nversion = \"1.0.0\"\nsummary = \"bounded\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"Work in gates: SCOPE -> VERIFY.\"\n[policy]\nenforce_gates = [\"SCOPE\"]\n";
        grants.loaded_modes.push(crate::modes::package::load("gated", text).unwrap().0);
        let mut params = SpawnParams::new("bounded");
        params.mode = Some("gated".into());
        params.gate = Some("SCOPE".into());
        let mut screen = crate::cli::ui::screen::Screen::at(super::super::detached::Headless, crate::cli::ui::statusbar::Menu::new(vec![],vec![],vec![]), crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::palette::Paint::Off, crate::storage::scratch::root());
        REFUSED_DETACHED_GATE.with(|held| held.set(true));
        let report = run_blocking(&mut screen, &mut parent, &params, SpawnSource::SpawnTool, &model, &root, &Default::default(), &mut grants, &mut Default::default(), &mut Default::default(), &[], None);
        REFUSED_DETACHED_GATE.with(|held| held.set(false));
        let report = report.unwrap();
        assert_eq!(report.outcome, super::super::subagent::Outcome::Failed(FailureReason::FatalError));
        assert_eq!(seen.load(Ordering::SeqCst), 0);
        let children: Vec<_> = std::fs::read_dir(layout.sessions()).unwrap().flatten().filter_map(|entry| crate::session::Meta::read(&layout, &entry.file_name().to_string_lossy())).filter(|meta| meta.session_id != parent.id()).collect();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].state, crate::session::state::State::Failed);
        assert_eq!(crate::session::reading::of_session(&layout, &report.child_session).unwrap().events.iter().filter(|event| event.event_type == "session_end").count(), 1);
        assert_eq!(live_children(&parent), 0);
        drop(parent);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_detached_start_refusal_ends_the_created_child() { detached_attempt("start"); }

    #[test]
    fn a_late_detached_gate_refusal_ends_the_created_child() { detached_attempt("gate"); }

    #[test]
    fn an_ordinary_detached_start_reaches_its_worker() { detached_attempt("ordinary"); }

    #[test]
    fn ordinary_operator_children_continue_with_unknown_origin_but_agent_admission_still_requires_records() {
        let root = crate::storage::scratch::root().join(format!("spawn-parent-log-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let dir = layout.agents().join("limited-agent");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), crate::agents::builtin::BUILTINS[0].manifest.replace("minuteman", "limited-agent")).unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let adapter = NeverCalled(Arc::clone(&seen));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let model = ModelContext { adapter: &adapter, model_id: "test/model", runtime: &runtime, config: None, installed: &[], detached: None };
        let capture = Arc::clone(&seen);
        let detached = super::super::detached::Detached { connect: Arc::new(move || { capture.fetch_add(1, Ordering::SeqCst); Err("admission measured without a model call".into()) }), model_id: "test/model".into(), installed: vec![], config: None };
        let mut screen = crate::cli::ui::screen::Screen::at(super::super::detached::Headless, crate::cli::ui::statusbar::Menu::new(vec![], vec![], vec![]), crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::palette::Paint::Off, crate::storage::scratch::root());
        for agent in [None, Some("limited-agent")] {
            for is_child in [false, true] {
            for corrupt in 0..5 {
                let ancestor = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, root.to_str().unwrap(), "test/model", Map::new(), agent, None, None, None).unwrap();
                let mut parent = if is_child {
                    crate::session::live::LiveSession::start_child(&layout, crate::storage::perms::Policy::default(), 4096, root.to_str().unwrap(), "test/model", ancestor.id(), &SpawnParams::new("admission probe"), Map::new(), None).unwrap()
                } else { ancestor };
                parent.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
                let path = layout.session_events(parent.id());
                let mut record: Value = serde_json::from_str(std::fs::read_to_string(&path).unwrap().lines().next().unwrap()).unwrap();
                match corrupt {
                    0 => std::fs::remove_file(path).unwrap(),
                    1 => std::fs::write(path, "{}\n").unwrap(),
                    2 => { record["session"] = Value::from("different"); std::fs::write(path, format!("{record}\n")).unwrap(); }
                    3 => { record["type"] = Value::from("message"); std::fs::write(path, format!("{record}\n")).unwrap(); }
                    _ => {}
                }
                let grants = super::super::turn::Grants { agent_tools: agent.map(|name| (name.into(), crate::agents::identity::Runtime::default())), ..Default::default() };
                let result = super::reserve_child_slot(&parent, &grants);
                if agent.is_none() { assert!(matches!(result, Ok(None)), "an operator session was refused"); }
                else if corrupt == 4 { assert!(matches!(result, Ok(Some(_))), "the valid agent control was refused"); }
                else { assert!(result.is_err(), "an agent session bypassed its unreadable admission record"); }
                drop(result);
                let before = seen.load(Ordering::SeqCst);
                let spawned = run_detached(&mut screen, &mut parent, &SpawnParams::new("admission probe"), SpawnSource::SpawnTool, &model, &detached, "log-probe", &root, &grants);
                super::super::detached::let_background_children_finish();
                if agent.is_none() || corrupt == 4 {
                    assert!(spawned.is_ok(), "ordinary child work was blocked: {spawned:?}");
                    assert_eq!(seen.load(Ordering::SeqCst), before + 1);
                } else {
                    assert!(spawned.is_err(), "a child started without its recorded admission or safety origin");
                    assert_eq!(seen.load(Ordering::SeqCst), before);
                }
                drop(parent);
            }
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_agent_at_its_limit_cannot_start_blocking_or_detached_children() {
        let root = crate::storage::scratch::root().join(format!("agent-child-limit-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let dir = layout.agents().join("limited-agent");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), crate::agents::builtin::BUILTINS[0].manifest.replace("minuteman", "limited-agent")).unwrap();
        let mut parent = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, root.to_str().unwrap(), "test/model", Map::new(), Some("limited-agent"), None, None, None).unwrap();
        parent.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let agent = crate::agents::builtin::agent(&layout, "limited-agent").unwrap();
        let mut slots: Vec<_> = (0..agent.runtime.max_concurrent_sessions).map(|_| crate::agents::inflight::session_opened_under(&root, "limited-agent")).collect();
        let seen = Arc::new(AtomicUsize::new(0));
        let adapter = NeverCalled(Arc::clone(&seen));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let model = ModelContext { adapter: &adapter, model_id: "test/model", runtime: &runtime, config: None, installed: &[], detached: None };
        let mut screen = crate::cli::ui::screen::Screen::at(super::super::detached::Headless, crate::cli::ui::statusbar::Menu::new(vec![], vec![], vec![]), crate::cli::ui::statusbar::Readouts::default(), crate::cli::ui::palette::Paint::Off, crate::storage::scratch::root());
        let mut params = SpawnParams::new("limit probe");
        params.timeout_sec = Some(1);
        params.max_turns = Some(1);
        let mut grants = super::super::turn::Grants { agent_tools: Some(("limited-agent".into(), agent.runtime.clone())), ..Default::default() };
        let report = run_blocking(&mut screen, &mut parent, &params, SpawnSource::SpawnTool, &model, &root, &crate::sandbox::redaction::Redactor::new(), &mut grants, &mut crate::mcp::stdio::Registry::default(), &mut crate::hooks::runner::Runner::default(), &[], None).unwrap();
        let blocking_refused = Value::Object(report.to_result_payload()).to_string().contains("max_concurrent_sessions");
        let detached_seen = Arc::clone(&seen);
        let detached = super::super::detached::Detached { connect: Arc::new(move || { detached_seen.fetch_add(1, Ordering::SeqCst); Err("no real model used".into()) }), model_id: "test/model".into(), installed: vec![], config: None };
        let result = run_detached(&mut screen, &mut parent, &params, SpawnSource::SpawnTool, &model, &detached, "probe", &root, &grants);
        super::super::detached::let_background_children_finish();
        let detached_refused = result.is_err_and(|why| why.to_string().contains("max_concurrent_sessions"));
        let calls = seen.load(Ordering::SeqCst);

        let mut intermediate = crate::session::live::LiveSession::start_child(&layout, crate::storage::perms::Policy::default(), 4096, root.to_str().unwrap(), "test/model", parent.id(), &params, Map::new(), None).unwrap();
        intermediate.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        let grandchild = run_detached(&mut screen, &mut intermediate, &params, SpawnSource::SpawnTool, &model, &detached, "grandchild", &root, &grants);
        super::super::detached::let_background_children_finish();
        let grandchild_refused = grandchild.is_err_and(|why| why.to_string().contains("max_concurrent_sessions"));
        drop(intermediate);
        eprintln!("agent-limit baseline: blocking_refused={blocking_refused} detached_refused={detached_refused} grandchild_refused={grandchild_refused} fixture_connections={calls}");

        drop(slots.pop());
        let measured = Arc::new(AtomicUsize::new(0));
        let capture = Arc::clone(&measured);
        let detached = super::super::detached::Detached { connect: Arc::new(move || { capture.store(crate::agents::inflight::sessions_open("limited-agent") as usize, Ordering::SeqCst); Err("control returns without a model call".into()) }), model_id: "test/model".into(), installed: vec![], config: None };
        let control = run_detached(&mut screen, &mut parent, &params, SpawnSource::SpawnTool, &model, &detached, "free-place", &root, &grants);
        super::super::detached::let_background_children_finish();
        let held_during_work = measured.load(Ordering::SeqCst);
        let after = crate::agents::inflight::sessions_open("limited-agent");
        assert!(control.is_ok(), "a free child place was refused: {control:?}");
        assert_eq!(held_during_work, agent.runtime.max_concurrent_sessions as usize, "the child did not hold its agent's place while working");
        assert_eq!(after, agent.runtime.max_concurrent_sessions - 1, "the child leaked its place on exit");
        drop(slots); drop(parent);
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("agent-limit runtime: blocking_refused={blocking_refused} detached_refused={detached_refused} grandchild_refused={grandchild_refused} fixture_connections={calls} held_during_work={held_during_work} released_to={after}");
        assert!(blocking_refused && detached_refused && grandchild_refused && calls == 0, "an agent at its limit ran a child");
    }
}

#[cfg(test)]
mod plan_approval_for_a_child {
    use crate::modes::sentinel::Source;

    fn a_mode(name: &str, plan_approval: bool, gated: bool) -> crate::modes::package::ModePackage {
        let layer = if gated { "Work in gates: SCOPE -> ATTACK -> VERIFY." } else { "Plan, then build." };
        let enforce = if gated { "\"SCOPE\"" } else { "" };
        let text = format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"s\"\nlicense = \"AGPL-3.0\"\n\
             [layers]\nfull = \"{layer}\"\n[policy]\nenforce_gates = [{enforce}]\nplan_approval = {plan_approval}\n"
        );
        crate::modes::package::load(name, &text).expect("the mode loads").0
    }

    fn parent(plan_approval: bool, source: Source) -> super::super::turn::Grants {
        super::super::turn::Grants {
            loaded_modes: vec![a_mode("planned", true, true), a_mode("unplanned", false, true), a_mode("ungated", true, false)],
            plan_approval,
            plan_source: source,
            ..super::super::turn::Grants::default()
        }
    }

    fn child(mode: Option<&str>) -> super::super::subagent::SpawnParams {
        let mut params = super::super::subagent::SpawnParams::new("write the ledger");
        params.mode = mode.map(str::to_string);
        params
    }

    #[test]
    fn the_control_a_planned_mode_with_gates_is_refused_and_an_unplanned_one_is_not() {
        let refused = super::plan_approval_applies(&parent(false, Source::Default), &child(Some("planned")));
        assert!(refused.as_deref().is_some_and(|why| why.contains("this mode asks for plan approval")), "{refused:?}");
        assert_eq!(super::plan_approval_applies(&parent(false, Source::Default), &child(Some("unplanned"))), None);
    }

    #[test]
    fn a_session_that_turned_plan_approval_on_refuses_a_gated_child_and_says_how_to_turn_it_off() {
        let refused = super::plan_approval_applies(&parent(true, Source::SessionToggle), &child(Some("unplanned")));
        let said = refused.unwrap_or_else(|| panic!("a session that turned plan approval on started a gated sub-agent it cannot review"));
        assert!(said.contains("this session turned plan approval on") && said.contains("/plan off"), "{said}");
        assert!(said.contains("the operator"), "the refusal tells the model to run `/plan off`, an operator's command it cannot type, without saying the operator turns it off: {said}");
        assert!(!said.contains("in a mode without plan approval"), "{said}");
    }

    #[test]
    fn a_session_that_turned_plan_approval_off_starts_a_child_in_a_planned_mode() {
        assert_eq!(
            super::plan_approval_applies(&parent(false, Source::SessionToggle), &child(Some("planned"))),
            None,
            "a session that turned plan approval off still refused a sub-agent for its mode's plan approval"
        );
    }

    #[test]
    fn an_operator_who_wrote_plan_approval_false_starts_a_child_in_a_planned_mode() {
        assert_eq!(
            super::plan_approval_applies(&parent(false, Source::Config), &child(Some("planned"))),
            None,
            "an operator's plan_approval = false did not win over a mode that asks for it"
        );
    }

    #[test]
    fn plan_approval_refuses_only_a_child_whose_mode_has_gates() {
        let parent = parent(true, Source::SessionToggle);
        assert_eq!(super::plan_approval_applies(&parent, &child(None)), None, "a sub-agent with no mode, which plan approval holds nothing for, was refused");
        assert_eq!(super::plan_approval_applies(&parent, &child(Some("ungated"))), None, "a sub-agent in a mode without gates was refused");
        assert!(super::plan_approval_applies(&parent, &child(Some("unplanned"))).is_some(), "the control failed: a gated child was started");
    }
}
