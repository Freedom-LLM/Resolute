use crate::events::Event;

pub const MAX_CHARS: usize = 72;

pub(crate) enum NameProblem {
    Cleared(String),
    Unreadable,
}

impl NameProblem {
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Cleared(note) => {
                let prefix = format!("It was cleared from the {} on ", crate::context::cabinet::USER_TERM);
                let said = format!("First message cleared {}", note.strip_prefix(&prefix).unwrap_or(note).trim_end_matches('.'));
                let plain: String = said.chars().map(|ch| if ch.is_control() || crate::cli::ui::sanitize::reorders_or_hides(ch) { ' ' } else { ch }).collect();
                let limit = crate::cli::sessions_cmd::FIRST_WORDS_CHARS;
                if plain.chars().count() > limit {
                    format!("{}...", plain.chars().take(limit - 3).collect::<String>().trim_end())
                } else { plain }
            },
            Self::Unreadable => "Unreadable first message; use sessions verify".into(),
        }
    }

    fn for_the_description(self) -> String {
        match self {
            Self::Cleared(note) => format!("First message: {note}"),
            Self::Unreadable => "Unreadable first message; use sessions verify".into(),
        }
    }
}

pub(crate) fn content_for_name(layout: &crate::storage::Layout, id: &str, first: &Event) -> Result<Option<String>, NameProblem> {
    if first.payload.get("storage").and_then(serde_json::Value::as_str) != Some("spilled") {
        return Ok(first.payload.get("content").and_then(serde_json::Value::as_str).map(str::to_string));
    }
    match crate::events::log::content_in(&layout.session_cache(id), first) {
        Ok(None) => Err(NameProblem::Unreadable),
        Ok(said) => Ok(said),
        Err(why) => {
            if let crate::events::log::LogError::MissingBlob { hash } = &why
                && let Some(note) = crate::context::clearing::cleared_note(layout, id, hash) {
                return Err(if note.starts_with("It was cleared ") { NameProblem::Cleared(note) } else { NameProblem::Unreadable });
            }
            Err(NameProblem::Unreadable)
        }
    }
}

pub fn describe(layout: &crate::storage::Layout, id: &str, events: &[Event]) -> String {
    if let Some(first) = events.iter().find(|event| event.event_type == "user_msg") {
        match content_for_name(layout, id, first) {
            Ok(Some(content)) => {
                if let Some(line) = content.lines().find(|line| !line.trim().is_empty()) {
                    return clip(line.trim());
                }
            }
            Err(why) => return why.for_the_description(),
            Ok(None) => {}
        }
    }
    fallback(events)
}

fn fallback(events: &[Event]) -> String {
    if let Some(woke) = why_it_woke(events) {
        return woke;
    }
    match events.first() {
        Some(start) => format!("Session started {}", day_of(&start.ts)),
        None => "Empty session".to_string(),
    }
}

fn why_it_woke(events: &[Event]) -> Option<String> {
    let start = events.iter().find(|e| e.event_type == "session_start")?;
    let reason = start.payload.get("wake_reason").and_then(|v| v.as_str());
    let agent = start.payload.get("agent").and_then(|v| v.as_str());
    match (reason, agent) {
        (Some(reason), Some(agent)) => Some(format!("{} as {agent}", phrase(reason))),
        (Some(reason), None) => Some(phrase(reason).to_string()),
        (None, Some(agent)) => Some(format!("Ran as {agent}")),
        (None, None) => None,
    }
}

fn phrase(reason: &str) -> &str {
    match reason {
        "timer" | "cron" | "cron_fired" => "Ran on a schedule",
        "file_trigger" | "file_changed" => "Ran because a file changed",
        "hook_fired" => "Ran from a hook",
        "agent_message" => "Ran because another agent asked",
        "task_assigned" => "Ran on an assigned task",
        "operator" | "operator_initiated" => "Started by you",
        other => other,
    }
}

fn day_of(ts: &str) -> &str {
    ts.split('T').next().unwrap_or(ts)
}

fn clip(line: &str) -> String {
    if line.chars().count() <= MAX_CHARS {
        return line.to_string();
    }
    let mut out: String = line.chars().take(MAX_CHARS).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Context;
    use serde_json::{Value, json};

    fn describe(events: &[Event]) -> String {
        super::describe(&crate::storage::Layout::at(crate::storage::scratch::root()), "s_test", events)
    }

    fn fixture_ts() -> String {
        crate::events::clock::iso8601(1_000_000_000)
    }

    fn fixture_day() -> String {
        fixture_ts()
            .split('T')
            .next()
            .expect("the fixture carries a date")
            .to_string()
    }

    fn event(seq: u64, kind: &str, payload: Value) -> Event {
        Event {
            seq,
            ts: fixture_ts(),
            ts_ms: None,
            session: "s_test".into(),
            event_type: kind.into(),
            context: Context::default(),
            payload: payload.as_object().unwrap().clone(),
        }
    }

    fn start(payload: Value) -> Event {
        event(0, "session_start", payload)
    }

    #[test]
    fn a_session_is_described_by_what_the_operator_asked_for() {
        let events = vec![
            start(json!({"project_path": "/p", "model_id": "m", "config_snapshot": {}})),
            event(
                1,
                "user_msg",
                json!({"content": "refactor the auth module"}),
            ),
        ];
        assert_eq!(describe(&events), "refactor the auth module");
    }

    #[test]
    fn the_instruction_buried_at_the_top_of_a_paste_is_what_survives() {
        let pasted = format!("fix the auth bug\n{}", "log line\n".repeat(2000));
        let events = vec![
            start(json!({"project_path": "/p", "model_id": "m", "config_snapshot": {}})),
            event(1, "user_msg", json!({"content": pasted})),
        ];
        assert_eq!(describe(&events), "fix the auth bug");
    }

    #[test]
    fn a_long_request_is_clipped_and_says_so() {
        let long = "please go through every file in the repository and ".repeat(4);
        let events = vec![
            start(json!({"project_path": "/p", "model_id": "m", "config_snapshot": {}})),
            event(1, "user_msg", json!({"content": long})),
        ];
        let described = describe(&events);
        assert!(described.chars().count() <= MAX_CHARS + 3);
        assert!(described.ends_with("..."));
    }

    #[test]
    fn an_unattended_session_says_why_it_woke_and_as_whom() {
        let events = vec![start(json!({
            "project_path": "/p", "model_id": "m", "config_snapshot": {},
            "agent": "minuteman", "wake_reason": "timer",
        }))];
        assert_eq!(describe(&events), "Ran on a schedule as minuteman");
    }

    #[test]
    fn every_wake_source_reads_as_a_sentence_rather_than_an_identifier() {
        for (reason, expected) in [
            ("timer", "Ran on a schedule"),
            ("file_trigger", "Ran because a file changed"),
            ("hook_fired", "Ran from a hook"),
            ("agent_message", "Ran because another agent asked"),
            ("task_assigned", "Ran on an assigned task"),
        ] {
            let events = vec![start(json!({
                "project_path": "/p", "model_id": "m", "config_snapshot": {},
                "wake_reason": reason,
            }))];
            assert_eq!(describe(&events), expected, "for {reason}");
        }
    }

    #[test]
    fn there_is_no_jargon_and_no_identifier_left_showing() {
        let events = vec![start(json!({
            "project_path": "/p", "model_id": "m", "config_snapshot": {},
            "wake_reason": "file_trigger", "agent": "scout",
        }))];
        let described = describe(&events);
        assert!(!described.contains('_'), "{described}");
        assert!(
            described.contains("scout"),
            "the agent's name is not an identifier"
        );
    }

    #[test]
    fn an_agent_session_with_no_wake_reason_is_still_named_by_its_agent() {
        let events = vec![start(json!({
            "project_path": "/p", "model_id": "m", "config_snapshot": {},
            "agent": "scout",
        }))];
        assert_eq!(describe(&events), "Ran as scout");
    }

    #[test]
    fn the_operators_words_beat_the_wake_reason() {
        let events = vec![
            start(json!({
                "project_path": "/p", "model_id": "m", "config_snapshot": {},
                "wake_reason": "timer", "agent": "minuteman",
            })),
            event(1, "user_msg", json!({"content": "check the deploy"})),
        ];
        assert_eq!(describe(&events), "check the deploy");
    }

    #[test]
    fn a_session_with_nothing_to_go_on_falls_back_to_a_date_not_a_hash() {
        let events = vec![start(
            json!({"project_path": "/p", "model_id": "m", "config_snapshot": {}}),
        )];
        assert_eq!(
            describe(&events),
            format!("Session started {}", fixture_day())
        );
    }

    #[test]
    fn an_empty_log_says_so_rather_than_panicking() {
        assert_eq!(describe(&[]), "Empty session");
    }

    #[test]
    fn a_blank_first_message_does_not_produce_a_blank_description() {
        let events = vec![
            start(json!({"project_path": "/p", "model_id": "m", "config_snapshot": {}})),
            event(1, "user_msg", json!({"content": "\n\n   \n"})),
        ];
        assert_eq!(
            describe(&events),
            format!("Session started {}", fixture_day())
        );
    }

    #[test]
    fn there_is_no_model_call_anywhere_in_this_module() {
        let source = include_str!("describe.rs");
        let body = crate::reachability::strip_test_blocks(source);
        let code: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in ["gateway", "Provider", "complete(", "summarize"] {
            assert!(
                !code.contains(forbidden),
                "the description reached for `{forbidden}`; it must stay a \
                 substring of the log"
            );
        }
        assert!(
            code.contains("fn describe"),
            "there is no module body to check"
        );
    }
}
