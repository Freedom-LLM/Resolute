use crate::events::Event;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    pub modes: Option<Vec<String>>,
    pub gate: Option<(String, String)>,
    pub rulings: Vec<Ruled>,
    pub rebel: bool,
    pub context_enabled: Option<bool>,
    pub plan_approval: Option<bool>,
    pub model: Option<String>,
    pub fell_back_to: Option<String>,
    pub locked: Vec<String>,
}

pub fn model_said(model: &str, fell_back_to: Option<&str>) -> String {
    match fell_back_to {
        Some(to) if to != model => format!("{model} (its latest turn fell back to {to})"),
        _ => model.to_string(),
    }
}

pub fn follow_the_serving_model(model: &mut Option<String>, fell_back_to: &mut Option<String>, event: &Event) -> bool {
    let to = || event.payload.get("to_model").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_string);
    let before = (model.clone(), fell_back_to.clone());
    match event.event_type.as_str() {
        "model_change" => {
            if let Some(id) = to() {
                *model = Some(id);
                *fell_back_to = None;
            }
        }
        "model_fallback" => {
            if let Some(id) = to() {
                *fell_back_to = Some(id);
            }
        }
        "model_turn" => {
            if let (Some(held), Some(stamped)) = (fell_back_to.as_deref(), event.context.model_id.as_deref())
                && stamped != held
            {
                *fell_back_to = None;
            }
        }
        "model_chain_exhausted" => *fell_back_to = None,
        "error" if event.payload.get("source").and_then(Value::as_str) == Some("model")
            && event.payload.get("context").and_then(|context| context.get("timeout")).and_then(Value::as_bool) != Some(true) =>
        {
            *fell_back_to = None
        }
        _ => {}
    }
    before != (model.clone(), fell_back_to.clone())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ruled {
    pub field: String,
    pub target_mode: String,
    pub conflicting_mode: String,
    pub chosen_mode: String,
}

pub const REBEL_MODE: &str = "rebel";

const UNREADABLE_LINE: &str = "unreadable_line";

fn payload_str<'a>(event: &'a Event, key: &str) -> Option<&'a str> {
    event.payload.get(key).and_then(Value::as_str)
}

pub fn fold(events: &[Event]) -> Chosen {
    let mut chosen = Chosen::default();
    let mut prompted: Option<(String, String)> = None;
    for event in events {
        if !matches!(event.event_type.as_str(), "mode_conflict_prompt" | "mode_resolution" | "session_state_change") {
            prompted = None;
        }
        match event.event_type.as_str() {
            "session_start" => {
                chosen.model = payload_str(event, "model_id")
                    .filter(|id| !id.is_empty() && *id != "unconfigured")
                    .map(str::to_string);
            }
            "model_change" | "model_fallback" | "model_turn" | "model_chain_exhausted" | "error" => {
                follow_the_serving_model(&mut chosen.model, &mut chosen.fell_back_to, event);
            }
            "lock_engaged" => {
                if let Some(gate) = payload_str(event, "gate").filter(|gate| !chosen.locked.iter().any(|held| held == gate)) {
                    chosen.locked.push(gate.to_string());
                }
            }
            "lock_released" => {
                if let Some(gate) = payload_str(event, "gate") {
                    chosen.locked.retain(|held| held != gate);
                }
            }
            crate::modes::sentinel::TOGGLE_EVENT => {
                if let Some(enabled) = event.payload.get("enabled").and_then(Value::as_bool) {
                    chosen.plan_approval = Some(enabled);
                }
            }
            "context_toggle" => {
                if let Some(enabled) = event.payload.get("enabled").and_then(Value::as_bool) {
                    chosen.context_enabled = Some(enabled);
                }
            }
            "mode_change" => {
                if payload_str(event, "mode") == Some(REBEL_MODE) {
                    chosen.rebel = payload_str(event, "action") == Some("activate");
                }
                let named = payload_str(event, "mode").filter(|name| !name.is_empty() && *name != REBEL_MODE && *name != crate::cli::ui::statusbar::REBEL);
                let stack = event.payload.get("stack").and_then(Value::as_array);
                if stack.is_none()
                    && let Some(name) = named
                {
                    let held = chosen.modes.get_or_insert_with(Vec::new);
                    match payload_str(event, "action") {
                        Some("activate") if !held.iter().any(|mode| mode == name) => held.push(name.to_string()),
                        Some("deactivate") => held.retain(|mode| mode != name),
                        _ => {}
                    }
                    chosen.gate = None;
                }
                if let Some(stack) = stack {
                    chosen.modes = Some(
                        stack
                            .iter()
                            .filter_map(Value::as_str)
                            .filter(|name| *name != crate::cli::ui::statusbar::REBEL)
                            .map(str::to_string)
                            .collect(),
                    );
                    chosen.gate = None;
                }
            }
            "gate_change" => {
                if let (Some(mode), Some(to)) = (payload_str(event, "mode"), payload_str(event, "to_gate")) {
                    chosen.gate = Some((mode.to_string(), to.to_string()));
                }
            }
            "mode_conflict_prompt" => {
                prompted = match (payload_str(event, "target_mode"), payload_str(event, "conflicting_mode")) {
                    (Some(target), Some(conflicting)) => {
                        Some((target.to_string(), conflicting.to_string()))
                    }
                    _ => None,
                };
            }
            "mode_resolution" => {
                if let (Some((target, conflicting)), Some(field), Some(chosen_mode)) =
                    (&prompted, payload_str(event, "field"), payload_str(event, "chosen_mode"))
                {
                    let same_pair = |ruled: &Ruled| {
                        (ruled.target_mode == *target && ruled.conflicting_mode == *conflicting)
                            || (ruled.target_mode == *conflicting && ruled.conflicting_mode == *target)
                    };
                    if chosen_mode != target.as_str() && chosen_mode != conflicting.as_str() {
                        continue;
                    }
                    chosen.rulings.retain(|ruled| ruled.field != field || !same_pair(ruled));
                    chosen.rulings.push(Ruled {
                        field: field.to_string(),
                        target_mode: target.clone(),
                        conflicting_mode: conflicting.clone(),
                        chosen_mode: chosen_mode.to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    chosen
}

pub fn the_agent_a_resume_runs_as(layout: &crate::storage::Layout, id: &str, asked: Option<&str>) -> Result<Option<String>, String> {
    let reading = crate::session::reading::of_session(layout, id)
        .map_err(|err| format!("Session {id} was not resumed: its log cannot be read, so who it ran as cannot be told: {err}"))?;
    let logged = reading
        .events
        .iter()
        .find(|event| event.event_type == "session_start")
        .and_then(|event| event.payload.get("agent"))
        .and_then(Value::as_str)
        .filter(|agent| !agent.is_empty())
        .map(str::to_string);
    let ran_as = match &logged {
        Some(logged) => format!("ran as `{logged}`"),
        None => "ran as no agent".to_string(),
    };
    match asked {
        Some(asked) if logged.as_deref() != Some(asked) => Err(format!(
            "Session {id} {ran_as}, so it was not resumed as `{asked}`. A resumed session keeps \
             who it ran as; leave out `--agent`, or start a new session as `{asked}`."
        )),
        _ => Ok(logged),
    }
}

pub fn chosen_in(layout: &crate::storage::Layout, session_id: &str) -> Result<Chosen, String> {
    let at = layout.session_events(session_id);
    let text = crate::storage::atomic::read_regular_text(&at).map_err(|err| format!("{}: {err}", at.display()))?;
    let events: Vec<Event> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .map(|(at, line)| {
            Event::from_json(line).unwrap_or_else(|_| Event {
                seq: at as u64,
                ts: String::new(),
                ts_ms: None,
                session: session_id.to_string(),
                event_type: UNREADABLE_LINE.to_string(),
                context: Default::default(),
                payload: serde_json::Map::new(),
            })
        })
        .collect();
    Ok(fold(&events))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(seq: u64, kind: &str, payload: Value) -> Event {
        let Value::Object(payload) = payload else {
            panic!("payload must be an object")
        };
        Event {
            seq,
            ts: crate::events::clock::iso8601(1_000_000_000),
            ts_ms: None,
            session: "s".into(),
            event_type: kind.into(),
            context: Default::default(),
            payload,
        }
    }

    fn a_pair_ruled(chosen_mode: &str) -> Vec<Event> {
        vec![
            event(1, "mode_conflict_prompt", json!({"target_mode": "y", "conflicting_mode": "x", "overlapping_fields": []})),
            event(2, "session_state_change", json!({"from_state": "running", "to_state": "waiting_mode_resolution", "reason": "mode_conflict"})),
            event(3, "mode_resolution", json!({"field": "max_turns", "chosen_mode": chosen_mode, "target_value": "5", "active_value": "9"})),
            event(4, "session_state_change", json!({"from_state": "waiting_mode_resolution", "to_state": "running", "reason": "mode_resolved"})),
            event(5, "mode_change", json!({"action": "activate", "mode": "y", "stack": ["x", "y"]})),
        ]
    }

    fn ruled(chosen: &Chosen) -> Vec<(String, String)> {
        chosen.rulings.iter().map(|ruled| (ruled.field.clone(), ruled.chosen_mode.clone())).collect()
    }

    #[test]
    fn a_resolution_after_a_torn_prompt_does_not_overwrite_the_ruling_of_the_prompt_before() {
        let dir = crate::storage::scratch::root().join(format!("chosen-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        std::fs::create_dir_all(layout.session_events("s").parent().unwrap()).unwrap();
        let mut lines: Vec<String> = a_pair_ruled("x").iter().map(Event::to_json).collect();
        lines.push("{\"seq\":6,\"ts\":\"".to_string() + &crate::events::clock::iso8601(1_000_000_000) + "\",\"session\":\"s\",\"type\":\"mode_conflict_prompt\",\"payload\":{\"target_mode\":\"w\",\"confl");
        lines.push(event(7, "session_state_change", json!({"from_state": "running", "to_state": "waiting_mode_resolution", "reason": "mode_conflict"})).to_json());
        lines.push(event(8, "mode_resolution", json!({"field": "max_turns", "chosen_mode": "w", "target_value": "1", "active_value": "5"})).to_json());
        std::fs::write(layout.session_events("s"), lines.join("\n") + "\n").unwrap();
        let chosen = chosen_in(&layout, "s").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            ruled(&chosen),
            vec![("max_turns".to_string(), "x".to_string())],
            "a resolution whose prompt line was torn overwrote the ruling of the prompt before it"
        );
    }

    #[test]
    fn a_resolution_attaches_only_to_the_prompt_just_before_it() {
        let mut events = a_pair_ruled("x");
        events.push(event(6, "user_msg", json!({"content": "go on"})));
        events.push(event(7, "mode_resolution", json!({"field": "max_turns", "chosen_mode": "y", "target_value": "5", "active_value": "9"})));
        assert_eq!(
            ruled(&fold(&events)),
            vec![("max_turns".to_string(), "x".to_string())],
            "a resolution with no prompt just before it was taken as a ruling for an older pair"
        );
        let mut two_fields = a_pair_ruled("x");
        two_fields.insert(3, event(3, "mode_resolution", json!({"field": "temperature", "chosen_mode": "y", "target_value": "0.2", "active_value": "0.7"})));
        let mut both = ruled(&fold(&two_fields));
        both.sort();
        assert_eq!(
            both,
            vec![("max_turns".to_string(), "x".to_string()), ("temperature".to_string(), "y".to_string())],
            "the control failed: two fields resolved for one prompt are not both kept"
        );
    }

    #[test]
    fn a_ruling_for_a_mode_outside_its_pair_is_dropped() {
        assert!(
            fold(&a_pair_ruled("w")).rulings.is_empty(),
            "a ruling naming a mode that is not one of its pair was kept"
        );
        assert_eq!(ruled(&fold(&a_pair_ruled("y"))), vec![("max_turns".to_string(), "y".to_string())], "the control failed");
    }

    #[test]
    fn a_mode_change_without_a_stack_moves_the_mode_it_names() {
        let off = fold(&[
            event(1, "mode_change", json!({"action": "activate", "mode": "deep-reasoning", "stack": ["deep-reasoning"]})),
            event(2, "mode_change", json!({"action": "deactivate", "mode": "deep-reasoning"})),
        ]);
        assert_eq!(off.modes, Some(Vec::new()), "a mode the log turned off without a stack comes back on resume");
        let on = fold(&[
            event(1, "mode_change", json!({"action": "activate", "mode": "a", "stack": ["a"]})),
            event(2, "mode_change", json!({"action": "activate", "mode": "b"})),
            event(3, "mode_change", json!({"action": "activate", "mode": "b"})),
        ]);
        assert_eq!(on.modes, Some(vec!["a".to_string(), "b".to_string()]), "a mode the log turned on without a stack is not taken up, or is taken up twice");
        let rebel = fold(&[event(1, "mode_change", json!({"action": "activate", "mode": "rebel"}))]);
        assert!(rebel.rebel, "the control failed: Rebel is not on");
        assert_eq!(rebel.modes, None, "Rebel was added to the mode stack as if it were a mode");
    }

    #[test]
    fn a_log_with_no_choices_restores_nothing_but_its_model() {
        let chosen = fold(&[event(1, "session_start", json!({"model_id": "m1"}))]);
        assert_eq!(chosen.model.as_deref(), Some("m1"));
        assert_eq!(chosen.modes, None);
        assert_eq!(chosen.context_enabled, None);
        assert!(!chosen.rebel);
    }

    #[test]
    fn an_unconfigured_start_names_no_model() {
        let chosen = fold(&[event(1, "session_start", json!({"model_id": "unconfigured"}))]);
        assert_eq!(chosen.model, None);
    }

    #[test]
    fn the_last_of_each_choice_wins() {
        let chosen = fold(&[
            event(1, "session_start", json!({"model_id": "m1"})),
            event(2, "model_change", json!({"from_model": "m1", "to_model": "m2"})),
            event(3, "context_toggle", json!({"enabled": false})),
            event(4, "mode_change", json!({"action": "activate", "mode": "a", "stack": ["a"]})),
            event(5, "gate_change", json!({"from_gate": "SCOPE", "to_gate": "INTEL", "mode": "a", "trigger": "mode_rule"})),
            event(6, "mode_change", json!({"action": "activate", "mode": "rebel", "stack": ["a", "Rebel"]})),
        ]);
        assert_eq!(chosen.model.as_deref(), Some("m2"));
        assert_eq!(chosen.context_enabled, Some(false));
        assert_eq!(chosen.modes, Some(vec!["a".to_string()]));
        assert!(chosen.rebel);
        assert_eq!(chosen.gate, None, "a later mode change rebuilds the gates");
    }

    #[test]
    fn rebel_turned_off_is_not_on() {
        let chosen = fold(&[
            event(1, "mode_change", json!({"action": "activate", "mode": "rebel", "stack": ["Rebel"]})),
            event(2, "mode_change", json!({"action": "deactivate", "mode": "rebel", "stack": []})),
        ]);
        assert!(!chosen.rebel);
        assert_eq!(chosen.modes, Some(Vec::new()));
    }

    #[test]
    fn a_gate_after_the_last_mode_change_is_kept() {
        let chosen = fold(&[
            event(1, "mode_change", json!({"action": "activate", "mode": "a", "stack": ["a"]})),
            event(2, "gate_change", json!({"from_gate": "SCOPE", "to_gate": "VERIFY", "mode": "a", "trigger": "mode_rule"})),
        ]);
        assert_eq!(chosen.gate, Some(("a".to_string(), "VERIFY".to_string())));
    }

    #[test]
    fn a_ruling_is_read_with_the_prompt_it_answered() {
        let chosen = fold(&[
            event(1, "mode_conflict_prompt", json!({"target_mode": "b", "conflicting_mode": "a", "overlapping_fields": []})),
            event(2, "mode_resolution", json!({"field": "max_turns", "chosen_mode": "a"})),
            event(3, "mode_resolution", json!({"field": "max_turns", "chosen_mode": "b"})),
        ]);
        assert_eq!(
            chosen.rulings,
            vec![Ruled {
                field: "max_turns".into(),
                target_mode: "b".into(),
                conflicting_mode: "a".into(),
                chosen_mode: "b".into(),
            }]
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn chosen_context_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session_events("sample"), || chosen_in(&layout, "sample").map(|_| ()))
        });
    }
}
