use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::registry::Registry;
use crate::refusal::Refusal;
use crate::storage::Layout;

pub const SETTLE: Duration = Duration::from_secs(10);

pub fn active_modes(row: &Value) -> Vec<String> {
    row.get("modes")
        .and_then(Value::as_array)
        .map(|held| {
            held.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn installed(layout: &Layout) -> Value {
    let (rows, faults) = installed_and_not_loaded(layout);
    for fault in faults {
        crate::output::tell_whoever_acted(&fault.to_string());
    }
    rows
}

pub(crate) fn installed_and_not_loaded(layout: &Layout) -> (Value, Vec<String>) {
    let (found, faults) = crate::context::load::modes_and_faults(layout);
    let rows = found
        .iter()
        .map(|package| json!({
            "name": package.name,
            "summary": package.summary,
            "version": package.version,
            "activate_level": super::levels::mode_effect_needs(package, true).as_str(),
            "deactivate_level": super::levels::mode_effect_needs(package, false).as_str(),
        }))
        .collect::<Vec<_>>();
    (json!(rows), faults)
}

pub(crate) fn in_a_turn(registry: &Registry, session_id: &str) -> bool {
    registry
        .status(session_id)
        .is_ok_and(|row| row["state"].as_str().and_then(crate::session::state::State::parse).is_some_and(crate::session::state::State::is_mid_turn))
}

pub(crate) fn held_by_its_own_question(registry: &Registry, session_id: &str, command: &str) -> Result<(), Refusal> {
    match registry.is_asking(session_id) {
        true => Err(Refusal::of_the_caller(format!(
            "Session {session_id} is waiting on an answer to its own question, so `{command}` was not sent: it would have been \
             taken as that answer. Open the session and answer it, then ask for the change again."
        ))),
        false => Ok(()),
    }
}

fn queued_behind_the_turn(session_id: &str, command: &str, before: &[String]) -> String {
    format!(
        "Session {session_id} is in a turn and reads what it is sent between turns, so `{command}` \
         is queued and lands when this turn ends. Its modes are still {} until then.",
        if before.is_empty() { "none".to_string() } else { before.join(", ") }
    )
}

pub fn the_typed_switch(mode: &str, activate: bool) -> String {
    match activate {
        true => format!("/mode {mode}"),
        false => format!("/mode off {mode}"),
    }
}

pub fn switch_mode_from(
    registry: &Registry,
    layout: &Layout,
    session_id: &str,
    mode: &str,
    activate: bool,
    operator: &str,
) -> Result<Value, Refusal> {
    switch_mode_sending(registry, layout, session_id, mode, activate, operator, &|command| {
        registry.input_the_daemon_composed_by(session_id, command, operator)
    })
}

pub fn switch_mode_sending(
    registry: &Registry,
    layout: &Layout,
    session_id: &str,
    mode: &str,
    activate: bool,
    operator: &str,
    send: &dyn Fn(&str) -> Result<(), String>,
) -> Result<Value, Refusal> {
    registry.require_input_open(session_id).map_err(Refusal::of_the_caller)?;
    let before = registry
        .status(session_id)
        .map(|row| active_modes(&row))
        .map_err(Refusal::of_the_caller)?;

    let rebel = mode == crate::session::chosen::REBEL_MODE;
    let holds_it = |held: &String| held == mode || (rebel && held == crate::cli::ui::statusbar::REBEL);
    if before.iter().any(holds_it) == activate {
        return Ok(json!({
            "session_id": session_id,
            "mode": mode,
            "changed": false,
            "modes": before,
        }));
    }

    if activate {
        let packages = crate::context::load::modes(layout);
        if let Some(target) = packages.iter().find(|package| package.name == mode) {
            let active: Vec<crate::modes::package::ModePackage> = packages
                .iter()
                .filter(|package| before.contains(&package.name))
                .cloned()
                .collect();
            match crate::modes::composition::activate(target, &active) {
                crate::modes::composition::Activation::NeedsResolution(prompt) => {
                    return Err(Refusal::of_the_caller(
                        crate::modes::composition::unattended_refusal(&prompt),
                    ));
                }
                crate::modes::composition::Activation::HardReject { message, .. } => {
                    return Err(Refusal::of_the_caller(message));
                }
                _ => {}
            }
        }
    }

    if rebel && !activate {
        registry.turn_rebel_off(session_id, operator).map_err(Refusal::of_the_daemon)?;
        let now = registry.status(session_id).map(|row| active_modes(&row)).map_err(Refusal::of_the_caller)?;
        return Ok(json!({
            "session_id": session_id,
            "mode": mode,
            "changed": true,
            "modes": now,
        }));
    }

    let command = the_typed_switch(mode, activate);
    held_by_its_own_question(registry, session_id, &command)?;
    send(&command).map_err(Refusal::of_the_caller)?;

    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        let now = registry
            .status(session_id)
            .map(|row| active_modes(&row))
            .map_err(Refusal::of_the_caller)?;
        if now.iter().any(holds_it) == activate {
            return Ok(json!({
                "session_id": session_id,
                "mode": mode,
                "changed": true,
                "modes": now,
            }));
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let packages = crate::context::load::modes(layout);
    let declared: Vec<crate::modes::package::Declared<'_>> = packages
        .iter()
        .map(crate::modes::package::Declared::of)
        .collect();
    let blocked = activate
        .then(|| crate::modes::package::conflicting_active_mode(mode, &declared, &before))
        .flatten();
    match blocked {
        Some(other) => Err(Refusal::of_the_caller(format!(
            "`{mode}` conflicts with `{other}`, which this session has active. \
             Turn that off first, or ask for a mode that does not conflict."
        ))),
        None if in_a_turn(registry, session_id) => Err(Refusal::of_the_caller(queued_behind_the_turn(session_id, &command, &before))),
        None => Err(Refusal::of_the_daemon(format!(
            "The session did not change mode within {}s. Its modes are still {} and \
             nothing this call sent will change that.",
            SETTLE.as_secs(),
            before.join(", ")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offered_modes_name_the_server_level_for_each_direction() {
        let home = crate::storage::scratch::root().join(format!("mode-direction-levels-{}", crate::session::live::new_id()));
        let layout = Layout::at(&home);
        for (name, flag) in [("loose", "trust_read_verdicts"), ("strict", "force_prompt_unmatched"), ("closed", "disable_allowlist")] {
            let dir = layout.modes().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::modes::package::MANIFEST_FILE), format!("[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Test policy\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[classifier]\n{flag} = true\n")).unwrap();
            std::fs::write(dir.join("full.md"), "Test layer").unwrap();
        }
        let (rows, faults) = installed_and_not_loaded(&layout);
        assert!(faults.is_empty(), "{faults:?}");
        let modes = crate::context::load::modes(&layout);
        let broker = crate::daemon::perm::Broker::new();
        let expected: Vec<_> = modes.iter().map(|mode| {
            let level = |activate| super::super::levels::level_in_context(&crate::daemon::protocol::ClientMessage::ModeSet { session_id: String::new(), mode: mode.name.clone(), activate }, layout.root(), &broker);
            (mode.name.clone(), level(true), level(false))
        }).collect();
        std::fs::remove_dir_all(home).unwrap();
        for (name, activate, deactivate) in expected {
            let row = rows.as_array().unwrap().iter().find(|row| row["name"] == name).unwrap();
            assert_eq!(row["activate_level"], activate.as_str(), "{name} activation");
            assert_eq!(row["deactivate_level"], deactivate.as_str(), "{name} deactivation");
        }
    }

    #[test]
    fn a_mode_that_could_not_be_read_is_named_beside_the_modes_that_were() {
        let home = crate::storage::scratch::root().join(format!("modes-not-loaded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let layout = Layout::at(&home);
        std::fs::create_dir_all(layout.modes()).unwrap();
        let (whole, none) = installed_and_not_loaded(&layout);
        assert!(none.is_empty(), "the control failed: an empty modes folder reported {none:?}");
        let builtin = whole.as_array().map(Vec::len).unwrap_or(0);
        assert!(builtin > 0, "the control failed: no built-in mode was listed");

        let broken = layout.modes().join("unreadable-mode");
        std::fs::create_dir_all(broken.join(crate::modes::package::MANIFEST_FILE)).unwrap();
        let (rows, faults) = installed_and_not_loaded(&layout);
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            faults.iter().any(|fault| fault.contains("unreadable-mode")),
            "a mode whose manifest could not be read was dropped from the list without a word: {faults:?}"
        );
        assert!(
            !rows.as_array().unwrap().iter().any(|row| row["name"] == "unreadable-mode"),
            "the unreadable mode was listed as installed: {rows}"
        );
    }
}
