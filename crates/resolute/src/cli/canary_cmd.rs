use crate::storage::Layout;
use crate::storage::perms::Policy;
use crate::tools::canary::{sample, state};

pub struct Output {
    pub lines: Vec<String>,
    pub ok: bool,
}

impl Output {
    fn ok(lines: Vec<String>) -> Output {
        Output { lines, ok: true }
    }

    fn failed(message: impl Into<String>) -> Output {
        Output {
            lines: vec![message.into()],
            ok: false,
        }
    }
}

pub const USAGE: &str = "usage: resolute canary list [--all]\n       \
                         resolute canary clean --orphaned [--yes | -y]\n       \
                         resolute canary seen <canary id> --through <time of the newest alert you read>";

pub fn list(layout: &Layout, all: bool) -> Output {
    let (mut output, failed) = crate::cli::display_redaction::with_display(|| list_canary_display(layout, all));
    if failed {
        output.lines.push(crate::cli::display_redaction::DISPLAY_REDACTION_WARNING.to_string());
        output.ok = false;
    }
    output
}

fn list_canary_display(layout: &Layout, all: bool) -> Output {
    let now = sample::now_unix();
    let canaries: Vec<state::Canary> = state::all(layout)
        .into_iter()
        .filter(|c| all || c.active())
        .collect();

    let not_read: Vec<String> = state::unreadable(layout)
        .iter()
        .map(|why| format!("NOT READ: {why}"))
        .collect();
    if canaries.is_empty() {
        if !not_read.is_empty() {
            return Output {
                lines: not_read,
                ok: false,
            };
        }
        return Output::ok(vec![
            if all {
                "No canaries."
            } else {
                "No active canaries. `resolute canary list --all` includes finished ones."
            }
            .to_string(),
        ]);
    }

    let mut lines = vec![format!(
        "{:<20} {:<9} {:<10} {:<9} {}", "NAME", "STATUS", "AGE", "CHECKS", "TARGET")];
    for c in &canaries {
        lines.push(format!(
            "{:<20} {:<9} {:<10} {:<9} {}",
            crate::cli::table::cell(truncate(&c.name, 20) ),
            crate::cli::table::cell(&(c.status)),
            crate::cli::table::cell(humanize(c.age_secs(now)) ),
            crate::cli::table::cell(c.checks ),
            crate::cli::table::cell(truncate(&c.target, 48) )
        ));
    }
    let ok = not_read.is_empty();
    lines.extend(not_read);
    Output { lines, ok }
}

pub fn listing_asked_for<'a>(args: &[&'a str]) -> Result<bool, Option<&'a str>> {
    match args {
        ["list"] => Ok(false),
        ["list", "--all"] => Ok(true),
        [verb, ..] => Err(Some(verb)),
        [] => Err(None),
    }
}

pub fn canaries_document(layout: &Layout, all: bool) -> (Result<serde_json::Value, String>, bool) {
    crate::cli::display_redaction::with_display(|| {
        let now = sample::now_unix();
        let canaries: Vec<state::Canary> = state::all(layout)
            .into_iter()
            .filter(|c| all || c.active())
            .collect();
        if canaries.is_empty()
            && let Some(said) = state::could_not_be_listed(layout)
        {
            return Err(said);
        }
        let shown = crate::cli::display_redaction::redact_display_text;
        let rows: Vec<serde_json::Value> = canaries
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.id,
                    "name": shown(&c.name),
                    "status": c.status,
                    "session": c.session,
                    "agent": c.agent,
                    "target_type": c.target_type,
                    "target": shown(&c.target),
                    "interval_sec": c.interval_sec,
                    "checks": c.checks,
                    "reports": c.reports,
                    "age_secs": c.age_secs(now),
                    "created_at": c.created_at,
                    "last_check": c.last_check,
                })
            })
            .collect();
        Ok(serde_json::json!({ "canaries": rows }))
    })
}

pub fn clean_orphaned(layout: &Layout, confirmed: bool) -> Output {
    let orphans: Vec<(state::Canary, String)> = state::all(layout)
        .into_iter()
        .filter_map(|c| state::orphaned_because(layout, &c).map(|why| (c, why)))
        .collect();

    if orphans.is_empty() {
        return Output::ok(vec![
            "No orphaned canaries. A canary is an orphan when the agent that created it was \
             terminated or deleted; one whose session ended while its agent lives is left \
             alone, and an active canary with no agent is never an orphan."
                .to_string(),
        ]);
    }

    let mut lines: Vec<String> = orphans
        .iter()
        .map(|(c, why)| format!("  {} ({}) - {why}", c.name, c.status))
        .collect();
    lines.insert(0, format!("{} orphaned canary(s):", orphans.len()));

    if !confirmed {
        lines.push(String::new());
        lines.push(
            "Nothing was deleted. Re-run with `--yes` to remove them and their reports."
                .to_string(),
        );
        return Output::ok(lines);
    }

    let mut removed = 0;
    let mut kept = 0;
    for (canary, why) in &orphans {
        let reason = format!("removed by `resolute canary clean --orphaned`: {why}");
        if let Err(err) = stop_the_orphan(layout, canary, &reason).and_then(|()| record_the_kill(layout, canary, &reason)) {
            kept += 1;
            lines.push(format!(
                "  {} was NOT removed: its end could not be recorded, and a canary is not \
                 deleted without a record of it: {err}",
                canary.name
            ));
            continue;
        }
        match state::remove(layout, &canary.id) {
            Ok(()) => removed += 1,
            Err(err) => {
                kept += 1;
                lines.push(format!(
                    "  cannot remove {}: {err}. Its end is already recorded.",
                    canary.name
                ))
            }
        }
    }
    lines.push(String::new());
    lines.push(format!("Removed {removed}."));
    Output { lines, ok: kept == 0 }
}

fn stop_the_orphan(layout: &Layout, canary: &state::Canary, reason: &str) -> Result<(), String> {
    let _held = state::lock_canary_state(layout, &canary.id)?;
    let fresh = state::load(layout, &canary.id)?;
    let canary = &fresh;
    if !canary.active() {
        return Ok(());
    }
    let mut stopped = canary.clone();
    stopped.status = state::KILLED.to_string();
    stopped.killed_by = Some("operator".to_string());
    stopped.reason = Some(reason.to_string());
    state::save(layout, Policy::configured_for_operator(), &stopped)
        .map_err(|err| format!("it is still active and could not be stopped: {err}"))
}

fn record_the_kill(layout: &Layout, canary: &state::Canary, reason: &str) -> Result<(), String> {
    let payload = sample::killed_payload(canary, "operator", reason);
    let events = layout.session_events(&canary.session);
    if !events.exists() {
        crate::daemon::log::note(
            layout,
            &format!(
                "canary_killed {} ({}): killed_by operator, {reason}. Session {} has no event \
                 log left to hold it, so the daemon log does.",
                canary.name, canary.id, canary.session
            ),
        );
        return Ok(());
    }
    let mut log = crate::events::log::EventLog::open(
        layout,
        &canary.session,
        Policy::configured_for_operator(),
        crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .map_err(|err| format!("the log of session {} cannot be opened: {err}", canary.session))?;
    log.set_redactor(crate::chronicle::export::operator_redactor());
    log.append(crate::events::Event::new(
        0,
        crate::events::clock::now_iso8601(),
        &canary.session,
        "canary_killed",
        payload,
    ))
    .map_err(|err| format!("the log of session {} was not written: {err}", canary.session))?;
    if let Some(fault) = log.take_write_fault() {
        crate::daemon::log::note(layout, &format!("session {}: {fault}", canary.session));
    }
    Ok(())
}

pub fn run(layout: &Layout, policy: Policy, args: &[&str]) -> Output {
    match args {
        ["seen", id, "--through", at] => match crate::daemon::canaries::act_for_the_owner(layout, policy, id, "seen", Some(at)) {
            Ok(done) => Output::ok(vec![done]),
            Err(why) => Output::failed(why),
        },
        ["list"] => list(layout, false),
        ["list", "--all"] => list(layout, true),
        ["clean", "--orphaned"] => clean_orphaned(layout, false),
        ["clean", "--orphaned", "--yes"] | ["clean", "--orphaned", "-y"] => {
            clean_orphaned(layout, true)
        }
        ["clean"] => Output::failed(format!(
            "`resolute canary clean` needs a scope. The only one is `--orphaned`.\n{USAGE}"
        )),
        _ => Output::failed(USAGE),
    }
}

fn truncate(text: &str, width: usize) -> String {
    let clean = crate::cli::display_redaction::redact_display_text(text);
    crate::cli::table::fit_table_cell(&clean, width)
}

fn humanize(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rig(name: &str) -> (std::path::PathBuf, Layout) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-canary-cmd-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        (root.clone(), Layout::at(root))
    }

    fn create(layout: &Layout, session: &str, name: &str) {
        create_by(layout, session, name, None)
    }

    fn create_by(layout: &Layout, session: &str, name: &str, agent: Option<&str>) {
        crate::session::Meta {
            session_id: session.to_string(),
            state: crate::session::state::State::Running,
            project_path: "/tmp".to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(layout, Policy::default())
        .expect("the creating session's meta");
        let args: serde_json::Map<String, serde_json::Value> = [
            ("action".to_string(), json!("create")),
            ("name".to_string(), json!(name)),
            ("target_type".to_string(), json!("file")),
            ("target".to_string(), json!("/tmp/whatever.log")),
            ("interval_sec".to_string(), json!(5)),
            ("metrics".to_string(), json!(["size_bytes"])),
            (
                "completion_criteria".to_string(),
                json!(["file_stalled=99"]),
            ),
        ]
        .into_iter()
        .collect();
        crate::tools::canary::actions::run(
            layout,
            Policy::default(),
            session,
            agent,
            crate::tools::canary::actions::By::Operator,
            &args,
        )
            .expect("create");
    }

    #[test]
    fn list_shows_active_canaries_and_all_shows_the_finished_ones() {
        let (root, layout) = rig("list");
        create(&layout, "s_1", "nightly");
        let mut done = state::find_by_name(&layout, None, "nightly").unwrap();
        done.id = "c_done".into();
        done.name = "yesterday".into();
        done.status = state::COMPLETE.into();
        state::save(&layout, Policy::default(), &done).unwrap();

        let active = list(&layout, false);
        assert!(active.lines.iter().any(|l| l.contains("nightly")));
        assert!(!active.lines.iter().any(|l| l.contains("yesterday")));

        let everything = list(&layout, true);
        assert!(everything.lines.iter().any(|l| l.contains("yesterday")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_that_cannot_be_read_is_named_and_not_left_out_of_the_list() {
        let (root, layout) = rig("unreadable");
        create(&layout, "s_1", "nightly");
        let torn = layout.canaries().join("c_torn");
        std::fs::create_dir_all(&torn).unwrap();
        std::fs::write(torn.join("state.json"), b"{ not json").unwrap();
        let said = list(&layout, true);
        assert!(said.lines.iter().any(|l| l.contains("nightly")), "{:?}", said.lines);
        assert!(said.lines.iter().any(|l| l.starts_with("NOT READ:") && l.contains("c_torn")), "{:?}", said.lines);
        assert!(!said.ok, "a list that left a canary unread reported success");
        std::fs::remove_dir_all(layout.canaries().join(state::find_by_name(&layout, None, "nightly").unwrap().id)).unwrap();
        let only_torn = list(&layout, false);
        assert!(
            only_torn.lines.iter().any(|l| l.starts_with("NOT READ:") && l.contains("c_torn")) && !only_torn.ok,
            "a listing that holds only a canary it could not read did not name it: {:?}",
            only_torn.lines
        );
        assert!(only_torn.lines.iter().all(|l| !l.contains("No active canaries")), "{:?}", only_torn.lines);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clean_orphaned_lists_before_it_deletes() {
        let (root, layout) = rig("clean");
        create(&layout, "s_gone", "abandoned");
        let _ = std::fs::remove_dir_all(layout.session("s_gone"));
        let mut c = state::find_by_name(&layout, None, "abandoned").unwrap();
        c.status = state::COMPLETE.into();
        state::save(&layout, Policy::default(), &c).unwrap();

        let asked = clean_orphaned(&layout, false);
        assert!(asked.lines.iter().any(|l| l.contains("abandoned")));
        assert!(
            asked
                .lines
                .iter()
                .any(|l| l.contains("Nothing was deleted"))
        );
        assert!(
            state::load(&layout, &c.id).is_ok(),
            "still there until confirmed"
        );

        let done = clean_orphaned(&layout, true);
        assert!(done.lines.iter().any(|l| l.contains("Removed 1")));
        assert!(state::load(&layout, &c.id).is_err(), "and now it is gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_active_canary_is_never_cleaned_however_dead_its_session() {
        let (root, layout) = rig("live");
        create(&layout, "s_gone", "still_watching");
        let _ = std::fs::remove_dir_all(layout.session("s_gone"));

        let out = clean_orphaned(&layout, true);
        assert!(out.lines.iter().any(|l| l.contains("No orphaned")));
        assert!(state::find_by_name(&layout, None, "still_watching").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn terminate(layout: &Layout, agent: &str) {
        crate::agents::index::activate(layout, agent, Policy::default()).expect("activate");
        crate::agents::index::apply(
            layout,
            agent,
            crate::agents::lifecycle::Trigger::Terminate,
            Policy::default(),
        )
        .expect("terminate");
        assert_eq!(
            crate::agents::index::state_of(layout, agent),
            Ok(crate::agents::lifecycle::State::Terminated)
        );
    }

    fn killed_in(layout: &Layout, session: &str) -> Vec<crate::events::Event> {
        crate::events::log::EventLog::open(layout, session, Policy::default(), 4096)
            .expect("the session log")
            .read_all()
            .expect("the session log reads")
            .into_iter()
            .filter(|e| e.event_type == "canary_killed")
            .collect()
    }

    #[test]
    fn an_active_canary_whose_agent_was_terminated_is_reaped_and_its_end_is_recorded() {
        let (root, layout) = rig("terminated");
        create_by(&layout, "s_live", "left_running", Some("minuteman"));
        std::fs::write(layout.session_events("s_live"), b"").unwrap();
        let before = state::find_by_name(&layout, Some("minuteman"), "left_running").unwrap();
        assert!(before.active());
        terminate(&layout, "minuteman");

        let asked = clean_orphaned(&layout, false);
        assert!(
            asked.lines.iter().any(|l| l.contains("left_running") && l.contains("`minuteman`, which was terminated")),
            "{:?}",
            asked.lines
        );
        assert!(state::load(&layout, &before.id).is_ok(), "deleted before the operator said yes");
        assert!(killed_in(&layout, "s_live").is_empty(), "recorded a kill that had not happened");

        let done = clean_orphaned(&layout, true);
        assert!(done.ok && done.lines.iter().any(|l| l.contains("Removed 1")), "{:?}", done.lines);
        assert!(state::load(&layout, &before.id).is_err(), "the orphan is still there");
        let killed = killed_in(&layout, "s_live");
        assert_eq!(killed.len(), 1, "the reaped canary's end is not in its session's log");
        crate::events::validate(&killed[0]).expect("the declared canary_killed payload");
        assert_eq!(killed[0].payload["canary_id"], before.id.as_str());
        assert_eq!(killed[0].payload["killed_by"], "operator");
        assert!(killed[0].payload["reason"].as_str().unwrap().contains("terminated"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_whose_agent_was_deleted_is_reaped_even_with_its_session_gone() {
        let (root, layout) = rig("deleted");
        create_by(&layout, "s_gone", "no_one_home", Some("uninstalled_scout"));
        let _ = std::fs::remove_dir_all(layout.session("s_gone"));
        let before = state::find_by_name(&layout, Some("uninstalled_scout"), "no_one_home").unwrap();
        assert!(before.active());

        let done = clean_orphaned(&layout, true);
        assert!(
            done.lines.iter().any(|l| l.contains("`uninstalled_scout`, which was deleted")),
            "{:?}",
            done.lines
        );
        assert!(state::load(&layout, &before.id).is_err(), "the orphan is still there");
        assert!(!layout.session("s_gone").exists(), "cleaning a canary brought its session back");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_whose_session_ended_while_its_agent_lives_is_left_alone() {
        let (root, layout) = rig("lives");
        create_by(&layout, "s_gone", "still_minuteman", Some("minuteman"));
        let _ = std::fs::remove_dir_all(layout.session("s_gone"));
        let mut finished = state::find_by_name(&layout, Some("minuteman"), "still_minuteman").unwrap();
        crate::agents::index::activate(&layout, "minuteman", Policy::default()).expect("activate");

        let out = clean_orphaned(&layout, true);
        assert!(out.lines.iter().any(|l| l.contains("No orphaned")), "{:?}", out.lines);
        assert!(state::load(&layout, &finished.id).is_ok());

        finished.status = state::COMPLETE.into();
        state::save(&layout, Policy::default(), &finished).unwrap();
        let out = clean_orphaned(&layout, true);
        assert!(
            out.lines.iter().any(|l| l.contains("No orphaned")),
            "a finished canary was reaped for its session although its agent lives: {:?}",
            out.lines
        );
        assert!(state::load(&layout, &finished.id).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_agent_whose_directory_stays_while_its_manifest_is_moved_aside_is_not_called_deleted() {
        let (root, layout) = rig("manifest-aside");
        create_by(&layout, "s_1", "under_repair", Some("scout"));
        crate::agents::index::activate(&layout, "scout", Policy::default()).expect("an index row");
        std::fs::create_dir_all(layout.agents().join("scout")).unwrap();

        let out = clean_orphaned(&layout, true);
        assert!(out.lines.iter().any(|l| l.contains("No orphaned")), "an agent mid-repair had its canary reaped: {:?}", out.lines);
        assert!(state::find_by_name(&layout, Some("scout"), "under_repair").is_some());

        std::fs::remove_dir_all(layout.agents().join("scout")).unwrap();
        let out = clean_orphaned(&layout, true);
        assert!(
            out.lines.iter().any(|l| l.contains("`scout`, which was deleted")),
            "the control failed: an agent whose directory is gone was not called deleted: {:?}",
            out.lines
        );
        assert!(state::find_by_name(&layout, Some("scout"), "under_repair").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_agent_whose_package_cannot_be_read_is_not_called_deleted() {
        let (root, layout) = rig("unreadable-agent");
        create_by(&layout, "s_1", "maybe_orphan", Some("scout"));
        let dir = layout.agents().join("scout");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::agents::identity::MANIFEST_FILE), b"not toml [").unwrap();

        let out = clean_orphaned(&layout, true);
        assert!(out.lines.iter().any(|l| l.contains("No orphaned")), "{:?}", out.lines);
        assert!(state::find_by_name(&layout, Some("scout"), "maybe_orphan").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clean_without_a_scope_is_refused_rather_than_assumed() {
        let (root, layout) = rig("scope");
        let out = run(&layout, Policy::default(), &["clean"]);
        assert!(!out.ok);
        assert!(out.lines[0].contains("--orphaned"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_verbs_are_the_declared_ones() {
        let (root, layout) = rig("verbs");
        for args in [
            vec!["list"],
            vec!["list", "--all"],
            vec!["clean", "--orphaned"],
            vec!["clean", "--orphaned", "--yes"],
        ] {
            assert!(
                run(&layout, Policy::default(), &args).ok,
                "resolute canary {}",
                args.join(" ")
            );
        }
        assert!(!run(&layout, Policy::default(), &["poll"]).ok);
        let _ = std::fs::remove_dir_all(&root);
    }
}
