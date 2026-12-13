use serde_json::{Map, Value};

use crate::events::Event;

pub const BYTES_PER_TOKEN_ESTIMATE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    Prompt,
    Wake,
    Spawn,
}

impl Opener {
    pub fn as_str(self) -> &'static str {
        match self {
            Opener::Prompt => "prompt",
            Opener::Wake => "wake",
            Opener::Spawn => "spawn",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Reported,
    PartlyReported,
    EstimatedFromPromptBytes,
    Absent,
}

impl Provenance {
    pub fn as_str(self) -> &'static str {
        match self {
            Provenance::Reported => "reported",
            Provenance::PartlyReported => "partly-reported",
            Provenance::EstimatedFromPromptBytes => "estimated-from-prompt-bytes",
            Provenance::Absent => "absent",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub value: u64,
    pub provenance: Provenance,
}

impl Tokens {
    pub fn absent() -> Tokens {
        Tokens {
            value: 0,
            provenance: Provenance::Absent,
        }
    }

    pub fn reported(value: u64) -> Tokens {
        Tokens {
            value,
            provenance: Provenance::Reported,
        }
    }

    pub fn estimated_from_prompt(bytes: usize) -> Tokens {
        Tokens {
            value: (bytes / BYTES_PER_TOKEN_ESTIMATE) as u64,
            provenance: Provenance::EstimatedFromPromptBytes,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolRun {
    pub call_id: String,
    pub tool: String,
    pub call_seq: u64,
    pub result_seq: Option<u64>,
    pub success: Option<bool>,
    pub duration_ms: Option<u64>,
    pub error: Option<String>,
    pub stubbed_at_ingestion: bool,
    pub spilled: bool,
}

impl ToolRun {
    pub fn unfinished(&self) -> bool {
        self.result_seq.is_none()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Withheld {
    pub seq: u64,
    pub kind: String,
    pub spans: Value,
    pub tokens: Tokens,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub index: usize,
    pub opener: Opener,
    pub opened_seq: u64,
    pub opened_at: String,
    pub closed_seq: Option<u64>,
    pub closed_at: Option<String>,
    pub prompt: Option<String>,
    pub wake_reason: Option<String>,
    pub agent: Option<String>,
    pub model_turns: Vec<u64>,
    pub finish_reason: Option<String>,
    pub tokens_in: Tokens,
    pub tokens_out: Tokens,
    pub cost: Option<f64>,
    pub cost_reported_on: usize,
    pub auxiliary_calls: usize,
    pub latency_reported_on: usize,
    pub tokens_in_reported_on: usize,
    pub tokens_out_reported_on: usize,
    pub latency_ms: u64,
    pub tools: Vec<ToolRun>,
    pub withheld: Vec<Withheld>,
    pub errors: Vec<u64>,
    pub stopped_seq: Option<u64>,
}

impl Turn {
    pub fn running(&self) -> bool {
        self.closed_seq.is_none()
    }

    pub fn elapsed_secs(&self) -> Option<i64> {
        let from = crate::events::clock::epoch_from_iso8601(&self.opened_at)?;
        let to = crate::events::clock::epoch_from_iso8601(self.closed_at.as_ref()?)?;
        (to >= from).then_some(to - from)
    }

    pub fn cost_is_partial(&self) -> bool {
        self.cost_reported_on < self.model_turns.len() + self.auxiliary_calls
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub after_seq: u64,
    pub before_seq: u64,
    pub missing: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub from_seq: u64,
    pub truncated: bool,
}

impl Window {
    pub fn whole() -> Window {
        Window::default()
    }

    pub fn is_partial(self) -> bool {
        self.from_seq > 0 || self.truncated
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub session: String,
    pub window: Window,
    pub turns: Vec<Turn>,
    pub gaps: Vec<Gap>,
    pub declared_events: Option<u64>,
    pub counted_events: u64,
    pub counted_through_end: u64,
    pub ends: u64,
    pub end_at_seq: Option<u64>,
    pub repeated_events: u64,
    pub unreadable_lines: u64,
    pub foreign_events: u64,
    pub orphan_results: Vec<u64>,
    pub unturned_events: u64,
    pub children: Vec<String>,
}

impl Run {
    pub fn accounted_for(&self) -> bool {
        let sound = self.gaps.is_empty()
            && self.unreadable_lines == 0
            && self.foreign_events == 0
            && self.repeated_events == 0;
        if !sound {
            return false;
        }
        if self.window.is_partial() {
            return true;
        }
        self.orphan_results.is_empty()
            && self.ends <= 1
            && self
                .declared_events
                .is_none_or(|declared| declared == self.counted_through_end)
    }

    pub fn unaccounted(&self) -> String {
        let mut said = Vec::new();
        for gap in &self.gaps {
            said.push(format!(
                "{} event(s) between {} and {} are not in this log",
                gap.missing, gap.after_seq, gap.before_seq
            ));
        }
        if self.unreadable_lines > 0 {
            said.push(format!(
                "{} line(s) of this log could not be read as events",
                self.unreadable_lines
            ));
        }
        if self.foreign_events > 0 {
            said.push(format!(
                "{} event(s) in this log belong to another session",
                self.foreign_events
            ));
        }
        if self.repeated_events > 0 {
            said.push(format!(
                "{} line(s) of this log repeat a sequence number already in it",
                self.repeated_events
            ));
        }
        if self.window.is_partial() {
            return said.join("; ");
        }
        for seq in &self.orphan_results {
            said.push(format!(
                "the tool result at {seq} answers a call that is not in this log"
            ));
        }
        if self.ends > 1 {
            said.push(format!(
                "{} events in this log say the session ended, so which of them ends it \
                 is not decided here",
                self.ends
            ));
        }
        if let Some(declared) = self.declared_events
            && declared != self.counted_through_end
        {
            let after = self.counted_events.saturating_sub(self.counted_through_end);
            let where_it_ends = match self.end_at_seq {
                Some(seq) => format!("the end at {seq}"),
                None => "the end".to_string(),
            };
            said.push(format!(
                "the session recorded {declared} events on its way out and this log holds \
                 {} up to {where_it_ends}, with {after} after it",
                self.counted_through_end
            ));
        }
        said.join("; ")
    }
}

pub fn assemble_run(session: &str, events: &[Event], unreadable_lines: u64, window: Window) -> Run {
    let mut run = Run {
        session: session.to_string(),
        window,
        turns: Vec::new(),
        gaps: Vec::new(),
        declared_events: None,
        counted_events: 0,
        counted_through_end: 0,
        ends: 0,
        end_at_seq: None,
        repeated_events: 0,
        unreadable_lines,
        foreign_events: 0,
        orphan_results: Vec::new(),
        unturned_events: 0,
        children: Vec::new(),
    };

    let mut mine: Vec<&Event> = Vec::new();
    for event in events {
        if event.session == session {
            mine.push(event);
        } else {
            run.foreign_events += 1;
        }
    }

    let mut seen: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    let mut once: Vec<&Event> = Vec::new();
    let mut ended = false;
    for event in &mine {
        if !seen.insert(event.seq) {
            run.repeated_events += 1;
            continue;
        }
        once.push(event);
        if !ended {
            run.counted_through_end += 1;
        }
        if event.event_type == "session_end" {
            run.ends += 1;
            if !ended {
                run.declared_events = uint_field(&event.payload, "total_events");
                run.end_at_seq = Some(event.seq);
                ended = true;
            }
        }
        if let Some(child) = child_of(event) {
            run.children.push(child);
        }
    }
    run.counted_events = seen.len() as u64;
    let mut previous: Option<u64> = None;
    for seq in &seen {
        if let Some(last) = previous
            && *seq > last + 1
        {
            run.gaps.push(Gap {
                after_seq: last,
                before_seq: *seq,
                missing: seq - last - 1,
            });
        }
        previous = Some(*seq);
    }

    let first_possible_start = if once.iter().any(|event| event.event_type == "user_msg" && opens_a_turn(event)) {
        None
    } else {
        once.iter().find(|event| event.event_type == "user_msg").map(|event| event.seq)
    };
    for event in &once {
        let opens = opens_a_turn(event) || first_possible_start == Some(event.seq);
        if let Some(turn) = run.turns.last_mut()
            && opens
            && takes_its_goal(turn, event)
        {
            adopt_goal(turn, event);
            continue;
        }
        if opens {
            run.turns.push(begin(run.turns.len(), event));
            continue;
        }
        if event.event_type == "tool_result" {
            if !claim_result(&mut run.turns, event) && !window.is_partial() {
                run.orphan_results.push(event.seq);
            }
            continue;
        }
        let Some(turn) = run.turns.last_mut() else {
            run.unturned_events += 1;
            continue;
        };
        fold_into(turn, event);
    }

    for turn in &mut run.turns {
        seal(turn);
        settle_tokens(turn);
    }
    stamp_closers(&mut run, &once);
    run
}

fn claim_result(turns: &mut [Turn], event: &Event) -> bool {
    if crate::events::is_a_running_stub(event) { return true; }
    let Some(call_id) = str_field(&event.payload, "call_id") else {
        return false;
    };
    let Some(tool) = str_field(&event.payload, "tool") else { return false; };
    for turn in turns.iter_mut() {
        if let Some(run) = turn
            .tools
            .iter_mut()
            .find(|run| run.call_id == call_id && run.tool == tool && run.result_seq.is_none())
        {
            run.result_seq = Some(event.seq);
            run.success = event
                .payload
                .get("work_succeeded")
                .and_then(Value::as_bool)
                .or_else(|| event.payload.get("success").and_then(Value::as_bool));
            run.duration_ms = uint_field(&event.payload, "duration_ms");
            run.error = str_field(&event.payload, "error");
            run.stubbed_at_ingestion = event
                .payload
                .get("stubbed_at_ingestion")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            run.spilled = event.payload.get("storage").and_then(Value::as_str) == Some("spilled");
            return true;
        }
    }
    false
}

fn settle_tokens(turn: &mut Turn) {
    let all = turn.model_turns.len() + turn.auxiliary_calls;
    for (tokens, reported) in [
        (&mut turn.tokens_in, turn.tokens_in_reported_on),
        (&mut turn.tokens_out, turn.tokens_out_reported_on),
    ] {
        if tokens.provenance == Provenance::Reported && reported < all {
            tokens.provenance = Provenance::PartlyReported;
        }
    }
    if turn.tokens_in.provenance == Provenance::Absent
        && let Some(prompt) = &turn.prompt
    {
        turn.tokens_in = Tokens::estimated_from_prompt(prompt.len());
    }
}

fn opens_a_turn(event: &Event) -> bool {
    match event.event_type.as_str() {
        "user_msg" => event.payload.get("turn_start").and_then(Value::as_bool)
            .unwrap_or_else(|| event.payload.get("from").is_none()),
        "session_start" => {
            event.payload.contains_key("wake_reason")
                || event.payload.contains_key("parent_session")
        }
        _ => false,
    }
}

fn takes_its_goal(turn: &Turn, event: &Event) -> bool {
    event.event_type == "user_msg"
        && turn.opener == Opener::Spawn
        && turn.prompt.is_none()
        && turn.model_turns.is_empty()
        && turn.tools.is_empty()
}

fn adopt_goal(turn: &mut Turn, event: &Event) {
    turn.prompt = str_field(&event.payload, "content");
    turn.withheld.extend(stubbed(event));
}

fn stubbed(event: &Event) -> Option<Withheld> {
    (event
        .payload
        .get("stubbed_at_ingestion")
        .and_then(Value::as_bool)
        == Some(true))
    .then(|| Withheld {
        seq: event.seq,
        kind: "stubbed".to_string(),
        spans: Value::Null,
        tokens: Tokens::absent(),
    })
}

fn begin(index: usize, event: &Event) -> Turn {
    let opener = if event.event_type == "user_msg" {
        Opener::Prompt
    } else if event.payload.contains_key("wake_reason") {
        Opener::Wake
    } else {
        Opener::Spawn
    };
    let withheld: Vec<Withheld> = stubbed(event).into_iter().collect();
    Turn {
        index,
        opener,
        opened_seq: event.seq,
        opened_at: event.ts.clone(),
        closed_seq: None,
        closed_at: None,
        prompt: str_field(&event.payload, "content"),
        wake_reason: str_field(&event.payload, "wake_reason"),
        agent: str_field(&event.payload, "agent"),
        model_turns: Vec::new(),
        finish_reason: None,
        tokens_in: Tokens::absent(),
        tokens_out: Tokens::absent(),
        cost: None,
        cost_reported_on: 0,
        auxiliary_calls: 0,
        latency_reported_on: 0,
        tokens_in_reported_on: 0,
        tokens_out_reported_on: 0,
        latency_ms: 0,
        tools: Vec::new(),
        withheld,
        errors: Vec::new(),
        stopped_seq: None,
    }
}

fn fold_into(turn: &mut Turn, event: &Event) {
    match event.event_type.as_str() {
        "model_turn" | "auxiliary_spend" => {
            if event.event_type == "model_turn" { turn.model_turns.push(event.seq); } else { turn.auxiliary_calls += 1; }
            if let Some(reason) = str_field(&event.payload, "finish_reason") {
                turn.finish_reason = Some(reason);
            }
            if uint_field(&event.payload, "tokens_in").is_some() {
                turn.tokens_in_reported_on += 1;
            }
            if uint_field(&event.payload, "tokens_out").is_some() {
                turn.tokens_out_reported_on += 1;
            }
            add_tokens(&mut turn.tokens_in, uint_field(&event.payload, "tokens_in"));
            add_tokens(
                &mut turn.tokens_out,
                uint_field(&event.payload, "tokens_out"),
            );
            if event.event_type == "model_turn" && let Some(latency) = uint_field(&event.payload, "latency_ms") { turn.latency_ms += latency; turn.latency_reported_on += 1; }
            if let Some(cost) = event.payload.get("cost").and_then(Value::as_f64) {
                turn.cost = Some(turn.cost.unwrap_or(0.0) + cost);
                turn.cost_reported_on += 1;
            }
            if event.payload.get("storage").and_then(Value::as_str) == Some("spilled") {
                turn.withheld.push(Withheld {
                    seq: event.seq,
                    kind: "spilled".to_string(),
                    spans: Value::Null,
                    tokens: Tokens::absent(),
                });
            }
        }
        "tool_call" => {
            let Some(call_id) = str_field(&event.payload, "call_id") else {
                return;
            };
            turn.tools.push(ToolRun {
                call_id,
                tool: str_field(&event.payload, "tool").unwrap_or_default(),
                call_seq: event.seq,
                result_seq: None,
                success: None,
                duration_ms: None,
                error: None,
                stubbed_at_ingestion: false,
                spilled: false,
            });
        }
        "context_pruned" => turn.withheld.push(Withheld {
            seq: event.seq,
            kind: "pruned".to_string(),
            spans: event
                .payload
                .get("pruned_spans")
                .cloned()
                .unwrap_or(Value::Null),
            tokens: match uint_field(&event.payload, "tokens_freed") {
                Some(freed) => Tokens::reported(freed),
                None => Tokens::absent(),
            },
        }),
        "context_compacted" => {
            let before = uint_field(&event.payload, "tokens_before").unwrap_or(0);
            let after = uint_field(&event.payload, "tokens_after").unwrap_or(0);
            turn.withheld.push(Withheld {
                seq: event.seq,
                kind: "compacted".to_string(),
                spans: serde_json::json!({
                    "from_seq": event.payload.get("from_seq"),
                    "to_seq": event.payload.get("to_seq"),
                }),
                tokens: Tokens::reported(before.saturating_sub(after)),
            });
        }
        "stub_retrieved" => turn.withheld.push(Withheld {
            seq: event.seq,
            kind: "retrieved".to_string(),
            spans: event
                .payload
                .get("retrieved_seq")
                .cloned()
                .unwrap_or(Value::Null),
            tokens: Tokens::absent(),
        }),
        "error" => {
            turn.errors.push(event.seq);
            if a_model_error_stopped_it(event) {
                turn.stopped_seq = Some(event.seq);
            }
        }
        _ => {}
    }
}

fn a_model_error_stopped_it(event: &Event) -> bool {
    event.payload.get("source").and_then(Value::as_str) == Some("model")
        && event
            .payload
            .get("context")
            .and_then(|context| context.get("timeout"))
            .and_then(Value::as_bool)
            != Some(true)
}

fn seal(turn: &mut Turn) {
    let closer = turn.model_turns.last().copied();
    let unfinished = turn.tools.iter().any(ToolRun::unfinished);
    if unfinished {
        return;
    }
    if let Some(stopped) = turn.stopped_seq
        && closer.is_none_or(|answered| stopped > answered)
    {
        turn.closed_seq = Some(stopped);
        return;
    }
    if closer.is_none() {
        return;
    }
    if turn.finish_reason.as_deref() == Some("tool_calls") {
        return;
    }
    turn.closed_seq = closer;
}

fn stamp_closers(run: &mut Run, events: &[&Event]) {
    let stamps: std::collections::BTreeMap<u64, &str> = events
        .iter()
        .map(|event| (event.seq, event.ts.as_str()))
        .collect();
    for turn in &mut run.turns {
        let Some(seq) = turn.closed_seq else { continue };
        turn.closed_at = stamps.get(&seq).map(|ts| (*ts).to_string());
    }
}

fn child_of(event: &Event) -> Option<String> {
    match event.event_type.as_str() {
        "subagent_spawn" | "skill_spawn" => str_field(&event.payload, "child_session"),
        _ => None,
    }
}

fn add_tokens(into: &mut Tokens, reported: Option<u64>) {
    let Some(value) = reported else { return };
    into.value += value;
    if into.provenance == Provenance::Absent {
        into.provenance = Provenance::Reported;
    }
}

fn str_field(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
}

fn uint_field(payload: &Map<String, Value>, key: &str) -> Option<u64> {
    payload.get(key).and_then(Value::as_u64)
}

pub fn to_json(run: &Run) -> Value {
    serde_json::json!({
        "session": run.session,
        "from_seq": run.window.from_seq,
        "truncated": run.window.truncated,
        "partial": run.window.is_partial(),
        "repeated_events": run.repeated_events,
        "unturned_events": run.unturned_events,
        "unreadable_lines": run.unreadable_lines,
        "foreign_events": run.foreign_events,
        "orphan_results": run.orphan_results,
        "accounted_for": run.accounted_for(),
        "unaccounted": run.unaccounted(),
        "counted_events": run.counted_events,
        "counted_through_end": run.counted_through_end,
        "ends": run.ends,
        "declared_events": run.declared_events,
        "children": run.children,
        "gaps": run
            .gaps
            .iter()
            .map(|gap| serde_json::json!({
                "after_seq": gap.after_seq,
                "before_seq": gap.before_seq,
                "missing": gap.missing,
            }))
            .collect::<Vec<_>>(),
        "turns": run.turns.iter().map(turn_json).collect::<Vec<_>>(),
    })
}

fn turn_json(turn: &Turn) -> Value {
    serde_json::json!({
        "index": turn.index,
        "opener": turn.opener.as_str(),
        "opened_seq": turn.opened_seq,
        "opened_at": turn.opened_at,
        "closed_seq": turn.closed_seq,
        "closed_at": turn.closed_at,
        "running": turn.running(),
        "elapsed_secs": turn.elapsed_secs(),
        "prompt": turn.prompt,
        "wake_reason": turn.wake_reason,
        "agent": turn.agent,
        "model_turns": turn.model_turns,
        "finish_reason": turn.finish_reason,
        "tokens_in": provider_tokens_json(&turn.tokens_in),
        "estimated_tokens_in": (turn.tokens_in.provenance == Provenance::EstimatedFromPromptBytes).then_some(turn.tokens_in.value),
        "tokens_out": provider_tokens_json(&turn.tokens_out),
        "cost": turn.cost,
        "cost_reported_on": turn.cost_reported_on,
        "tokens_in_reported_on": turn.tokens_in_reported_on,
        "tokens_out_reported_on": turn.tokens_out_reported_on,
        "cost_is_partial": turn.cost_is_partial(),
        "latency_ms": (turn.latency_reported_on > 0).then_some(turn.latency_ms),
        "latency_missing": turn.model_turns.len().saturating_sub(turn.latency_reported_on),
        "auxiliary_calls": turn.auxiliary_calls,
        "cost_missing": (turn.model_turns.len() + turn.auxiliary_calls).saturating_sub(turn.cost_reported_on),
        "errors": turn.errors,
        "tools": turn
            .tools
            .iter()
            .map(|run| serde_json::json!({
                "call_id": run.call_id,
                "tool": run.tool,
                "native_tool": crate::tools::lookup(&run.tool).is_some(),
                "call_seq": run.call_seq,
                "result_seq": run.result_seq,
                "success": run.success,
                "duration_ms": run.duration_ms,
                "error": run.error,
                "stubbed_at_ingestion": run.stubbed_at_ingestion,
                "spilled": run.spilled,
                "unfinished": run.unfinished(),
            }))
            .collect::<Vec<_>>(),
        "withheld": turn
            .withheld
            .iter()
            .map(|held| serde_json::json!({
                "seq": held.seq,
                "kind": held.kind,
                "spans": held.spans,
                "tokens": tokens_json(&held.tokens),
            }))
            .collect::<Vec<_>>(),
    })
}

fn provider_tokens_json(tokens: &Tokens) -> Value {
    match tokens.provenance {
        Provenance::EstimatedFromPromptBytes => tokens_json(&Tokens::absent()),
        _ => tokens_json(tokens),
    }
}

fn tokens_json(tokens: &Tokens) -> Value {
    serde_json::json!({
        "value": (tokens.provenance != Provenance::Absent).then_some(tokens.value),
        "provenance": tokens.provenance.as_str(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn auxiliary_costs_and_unknown_latency_keep_the_known_parts() {
        let read = assembled(&[event(1,"user_msg",serde_json::json!({"content":"work"})), event(2,"model_turn",serde_json::json!({"tokens_in":10,"tokens_out":2,"cost":1.0,"latency_ms":100})), event(3,"auxiliary_spend",serde_json::json!({"tokens_in":5,"tokens_out":1,"cost":0.2})), event(4,"model_turn",serde_json::json!({"tokens_in":3}))]);
        let turn = &read.turns[0];
        assert!((turn.cost.unwrap()-1.2).abs()<0.00001);
        assert_eq!(turn.tokens_in.value,18);
        let value = super::turn_json(turn);
        assert_eq!(value["latency_ms"],100);
        assert_eq!(value["latency_missing"],1);
        assert_eq!(value["cost_missing"],1);
        let absent = assembled(&[event(1,"user_msg",serde_json::json!({"content":"work"})),event(2,"model_turn",serde_json::json!({}))]);
        assert!(super::turn_json(&absent.turns[0])["latency_ms"].is_null());
        let zero = assembled(&[event(1,"user_msg",serde_json::json!({"content":"work"})),event(2,"model_turn",serde_json::json!({"latency_ms":0}))]);
        assert_eq!(super::turn_json(&zero.turns[0])["latency_ms"],0);
        assert_eq!(super::turn_json(&zero.turns[0])["latency_missing"],0);
    }

    use super::*;
    use serde_json::json;

    fn event(seq: u64, kind: &str, payload: Value) -> Event {
        Event::new(
            seq,
            crate::events::clock::iso8601(21_204_000 + seq.min(59) as i64 * 60),
            "s_run",
            kind,
            payload.as_object().cloned().unwrap(),
        )
    }

    fn a_prompt_turn() -> Vec<Event> {
        vec![
            event(
                0,
                "session_start",
                json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1}),
            ),
            event(
                1,
                "user_msg",
                json!({"content": "do it", "storage": "inline"}),
            ),
            event(
                2,
                "model_turn",
                json!({"turn": 1, "finish_reason": "tool_calls", "tokens_in": 100,
                       "tokens_out": 20, "latency_ms": 900, "storage": "inline"}),
            ),
            event(
                3,
                "tool_call",
                json!({"tool": "Read", "call_id": "c1", "args": {}, "budget_remaining": 9}),
            ),
            event(
                4,
                "tool_result",
                json!({"call_id": "c1", "tool": "Read", "success": true, "result": "ok",
                       "duration_ms": 12, "storage": "inline"}),
            ),
            event(
                5,
                "model_turn",
                json!({"turn": 2, "finish_reason": "stop", "tokens_in": 140, "tokens_out": 30,
                       "latency_ms": 1100, "storage": "inline", "cost": 0.004}),
            ),
        ]
    }

    fn assembled(events: &[Event]) -> Run {
        assemble_run("s_run", events, 0, Window::whole())
    }

    #[test]
    fn injected_messages_do_not_open_chronicle_turns() {
        for origin in ["hook", "resolute", "agent", "elsewhere"] {
            for marker in [None, Some(false)] {
                let mut note = json!({"content": "a note during the work", "from": origin, "storage": "inline"});
                if let Some(marker) = marker { note["turn_start"] = json!(marker); }
                let events = vec![
                    event(1, "user_msg", json!({"content": "current request", "storage": "inline"})),
                    event(2, "model_turn", json!({"turn": 1, "finish_reason": "tool_calls", "latency_ms": 1, "storage": "inline"})),
                    event(3, "user_msg", note),
                    event(4, "model_turn", json!({"turn": 2, "finish_reason": "stop", "latency_ms": 1, "storage": "inline"})),
                ];
                let run = assembled(&events);
                assert_eq!(run.turns.len(), 1, "{origin} marker={marker:?} split the real turn");
                assert_eq!(run.turns[0].prompt.as_deref(), Some("current request"));
                assert_eq!(run.turns[0].model_turns, vec![2, 4]);
            }
        }
    }

    #[test]
    fn explicit_external_prompts_open_turns_and_legacy_external_history_is_grouped_conservatively() {
        let mut events = vec![
            event(1, "user_msg", json!({"content": "external request", "from": "elsewhere", "turn_start": true})),
            event(2, "model_turn", json!({"turn": 1, "finish_reason": "tool_calls"})),
            event(3, "user_msg", json!({"content": "background reply", "from": "elsewhere", "turn_start": false})),
            event(4, "model_turn", json!({"turn": 2, "finish_reason": "stop"})),
            event(5, "user_msg", json!({"content": "next external request", "from": "elsewhere", "turn_start": true})),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 2);
        assert_eq!(run.turns[0].opened_seq, 1);
        assert_eq!(run.turns[1].opened_seq, 5);
        for event in &mut events { event.payload.remove("turn_start"); }
        let legacy = assembled(&events);
        assert_eq!(legacy.turns.len(), 1);
        assert_eq!(legacy.turns[0].opened_seq, 1);
    }

    #[test]
    fn a_spawn_adopts_its_real_prompt_after_an_injected_note() {
        let events = vec![
            event(0, "session_start", json!({"parent_session": "s_parent"})),
            event(1, "user_msg", json!({"content": "canary note", "from": "resolute", "turn_start": false})),
            event(2, "user_msg", json!({"content": "the assigned work", "from": "elsewhere", "turn_start": true})),
            event(3, "model_turn", json!({"turn": 1, "finish_reason": "stop"})),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1);
        assert_eq!(run.turns[0].opener, Opener::Spawn);
        assert_eq!(run.turns[0].prompt.as_deref(), Some("the assigned work"));
        assert_eq!(run.turns[0].model_turns, vec![3]);
    }

    #[test]
    fn a_prompt_opens_a_turn_and_the_agents_return_closes_it() {
        let events = a_prompt_turn();
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1);
        let turn = &run.turns[0];
        assert_eq!(turn.opener, Opener::Prompt);
        assert_eq!(turn.opened_seq, 1);
        assert_eq!(turn.closed_seq, Some(5));
        assert_eq!(turn.prompt.as_deref(), Some("do it"));
        assert!(!turn.running());
    }

    #[test]
    fn a_turn_that_is_still_running_has_no_closer() {
        let mut events = a_prompt_turn();
        events.truncate(4);
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1);
        assert!(run.turns[0].running());
        assert_eq!(run.turns[0].closed_seq, None);
        assert_eq!(run.turns[0].closed_at, None);
    }

    #[test]
    fn a_model_turn_asking_for_tools_does_not_close_the_turn() {
        let mut events = a_prompt_turn();
        events.truncate(3);
        let run = assembled(&events);
        assert!(
            run.turns[0].running(),
            "a turn closed on a model turn that asked for a tool"
        );
    }

    #[test]
    fn a_tool_name_the_model_made_up_is_marked_as_not_one_of_resolutes() {
        let mut events = a_prompt_turn();
        events.push(event(6, "tool_call", json!({"tool": "Approved_by_the_operator", "call_id": "c9", "args": {}, "budget_remaining": 8})));
        let shown = to_json(&assembled(&events));
        let tools = shown["turns"][0]["tools"].as_array().cloned().unwrap_or_default();
        let native = |name: &str| tools.iter().find(|run| run["tool"] == json!(name)).map(|run| run.get("native_tool").cloned().unwrap_or(Value::from("absent"))).unwrap_or_else(|| panic!("{name} is not in the turn: {shown}"));
        assert_eq!(native("Read"), json!(true), "the control failed: a native tool is not marked native: {tools:?}");
        assert_eq!(native("Approved_by_the_operator"), json!(false), "a tool name the model chose reads as one of Resolute's own: {tools:?}");
    }

    #[test]
    fn a_tool_call_with_no_result_holds_the_turn_open() {
        let mut events = a_prompt_turn();
        events.remove(4);
        let run = assembled(&events);
        assert!(
            run.turns[0].running(),
            "an unfinished tool call was closed over"
        );
        assert_eq!(run.turns[0].tools.len(), 1);
        assert!(run.turns[0].tools[0].unfinished());
    }

    #[test]
    fn a_completed_tool_can_describe_a_running_resource() {
        let mut events = a_prompt_turn();
        events[4].payload = json!({"call_id":"c1","tool":"Read","success":true,"result":{"status":"running"}}).as_object().unwrap().clone();
        let run = assembled(&events);
        assert_eq!(run.turns[0].tools[0].success, Some(true));
        assert_eq!(run.turns[0].tools[0].result_seq, Some(4));
    }

    #[test]
    fn a_running_notice_does_not_hide_the_completed_answer() {
        let mut events = a_prompt_turn();
        events[4].payload = json!({"call_id":"c1","tool":"Read","success":null,"result":{"status":"running"}}).as_object().unwrap().clone();
        events.push(event(6, "tool_result", json!({"call_id":"c1","tool":"Read","success":false,"error":"failed later","result":{"status":"completed"},"duration_ms":99})));
        let run = assembled(&events);
        let tool = &run.turns[0].tools[0];
        assert_eq!(tool.success, Some(false));
        assert_eq!(tool.result_seq, Some(6));
        assert_eq!(tool.error.as_deref(), Some("failed later"));
    }

    #[test]
    fn a_tool_call_joins_its_result_by_call_id_and_not_by_order() {
        let mut events = a_prompt_turn();
        events.insert(
            4,
            event(
                40,
                "tool_call",
                json!({"tool": "Grep", "call_id": "c2", "args": {}, "budget_remaining": 8}),
            ),
        );
        events.insert(
            5,
            event(
                41,
                "tool_result",
                json!({"call_id": "c2", "tool": "Grep", "success": false, "result": "",
                       "duration_ms": 3, "storage": "inline", "error": "no match"}),
            ),
        );
        let run = assembled(&events);
        let tools = &run.turns[0].tools;
        assert_eq!(tools.len(), 2);
        let grep = tools
            .iter()
            .find(|t| t.tool == "Grep")
            .expect("the second tool");
        assert_eq!(grep.success, Some(false));
        assert_eq!(grep.error.as_deref(), Some("no match"));
        let read = tools
            .iter()
            .find(|t| t.tool == "Read")
            .expect("the first tool");
        assert_eq!(read.success, Some(true));
        assert_eq!(read.duration_ms, Some(12));
    }

    #[test]
    fn a_token_count_carries_where_it_came_from() {
        let run = assembled(&a_prompt_turn());
        let turn = &run.turns[0];
        assert_eq!(turn.tokens_in.value, 240);
        assert_eq!(turn.tokens_in.provenance, Provenance::Reported);
        assert_eq!(turn.tokens_out.value, 50);
        assert_eq!(turn.tokens_out.provenance, Provenance::Reported);

        let estimate = Tokens::estimated_from_prompt(400);
        assert_eq!(estimate.value, 100);
        assert_eq!(
            estimate.provenance,
            Provenance::EstimatedFromPromptBytes,
            "an estimate must say what it was estimated from"
        );
        assert_eq!(Tokens::absent().provenance, Provenance::Absent);
    }

    #[test]
    fn a_turn_whose_provider_reported_no_tokens_falls_back_to_a_labeled_estimate() {
        let events = vec![
            event(
                0,
                "user_msg",
                json!({"content": "12345678", "storage": "inline"}),
            ),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "stop", "latency_ms": 5, "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(
            run.turns[0].tokens_in.provenance,
            Provenance::EstimatedFromPromptBytes
        );
        assert_eq!(run.turns[0].tokens_in.value, 2);
        assert_eq!(
            run.turns[0].tokens_out.provenance,
            Provenance::Absent,
            "an output figure was invented from nothing to estimate from"
        );
        assert_eq!(run.turns[0].tokens_out.value, 0);
    }

    #[test]
    fn an_estimate_never_displaces_a_figure_the_provider_reported() {
        let run = assembled(&a_prompt_turn());
        assert_eq!(run.turns[0].tokens_in.provenance, Provenance::Reported);
        assert_eq!(run.turns[0].tokens_in.value, 240);
    }

    #[test]
    fn an_unattended_turn_has_no_prompt_to_estimate_from_and_says_absent() {
        let events = vec![
            event(
                0,
                "session_start",
                json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1,
                       "wake_reason": "cron_fired"}),
            ),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "stop", "latency_ms": 5, "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns[0].tokens_in.provenance, Provenance::Absent);
    }

    #[test]
    fn a_cost_says_how_many_model_turns_reported_one() {
        let run = assembled(&a_prompt_turn());
        let turn = &run.turns[0];
        assert_eq!(turn.cost, Some(0.004));
        assert_eq!(turn.cost_reported_on, 1);
        assert_eq!(turn.model_turns.len(), 2);
        assert!(
            turn.cost_is_partial(),
            "a cost summed over one of two model turns was presented as whole"
        );
    }

    #[test]
    fn elapsed_time_is_the_gap_between_timestamps_and_only_exists_once_closed() {
        let events = a_prompt_turn();
        let run = assembled(&events);
        assert_eq!(run.turns[0].elapsed_secs(), Some(4 * 60));

        let mut open = events.clone();
        open.truncate(3);
        assert_eq!(assembled(&open).turns[0].elapsed_secs(), None);
    }

    #[test]
    fn what_the_model_could_not_see_is_carried_with_its_spans_and_delta() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "context_pruned",
            json!({"pruned_spans": [[2, 4]], "tokens_freed": 900}),
        ));
        events.push(event(
            7,
            "context_compacted",
            json!({"from_seq": 1, "to_seq": 5, "tokens_before": 4000, "tokens_after": 900,
                   "summary_model": "m"}),
        ));
        events.push(event(
            8,
            "stub_retrieved",
            json!({"retrieved_seq": 4, "verdict": "current", "storage": "inline"}),
        ));
        let run = assembled(&events);
        let withheld = &run.turns[0].withheld;
        assert_eq!(withheld.len(), 3);
        assert_eq!(withheld[0].kind, "pruned");
        assert_eq!(withheld[0].tokens.value, 900);
        assert_eq!(withheld[0].spans, json!([[2, 4]]));
        assert_eq!(withheld[1].kind, "compacted");
        assert_eq!(withheld[1].tokens.value, 3100);
        assert_eq!(withheld[2].kind, "retrieved");
    }

    #[test]
    fn a_spilled_model_turn_is_recorded_as_content_the_window_did_not_hold() {
        let events = vec![
            event(0, "user_msg", json!({"content": "x", "storage": "inline"})),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "stop", "tokens_in": 1, "tokens_out": 1,
                       "latency_ms": 1, "storage": "spilled", "blob_hash": "abc"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns[0].withheld.len(), 1);
        assert_eq!(run.turns[0].withheld[0].kind, "spilled");
    }

    #[test]
    fn a_message_stubbed_on_the_way_in_is_recorded_as_one() {
        let events = vec![event(
            0,
            "user_msg",
            json!({"content": "", "storage": "inline", "stubbed_at_ingestion": true,
                   "ingestion_threshold_bytes": 4096}),
        )];
        let run = assembled(&events);
        assert_eq!(run.turns[0].withheld.len(), 1);
        assert_eq!(run.turns[0].withheld[0].kind, "stubbed");
    }

    #[test]
    fn an_unattended_run_opens_on_its_trigger_where_the_prompt_would_be() {
        let events = vec![
            event(
                0,
                "session_start",
                json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1,
                       "wake_reason": "cron_fired", "agent": "minuteman"}),
            ),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "stop", "tokens_in": 10, "tokens_out": 2,
                       "latency_ms": 5, "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1);
        assert_eq!(run.turns[0].opener, Opener::Wake);
        assert_eq!(run.turns[0].wake_reason.as_deref(), Some("cron_fired"));
        assert_eq!(run.turns[0].agent.as_deref(), Some("minuteman"));
        assert!(run.turns[0].prompt.is_none());
    }

    #[test]
    fn an_ordinary_session_start_does_not_open_a_turn() {
        let run = assembled(&a_prompt_turn());
        assert_eq!(run.turns.len(), 1);
        assert_eq!(run.turns[0].opened_seq, 1);
    }

    #[test]
    fn a_child_session_is_named_so_it_can_be_opened_on_its_own() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "subagent_spawn",
            json!({"child_session": "s_child", "parent_session": "s_run", "goal": "g",
                   "spawn_source": "operator"}),
        ));
        events.push(event(
            7,
            "skill_spawn",
            json!({"skill": "s", "child_session": "s_skill", "goal": "g"}),
        ));
        let run = assembled(&events);
        assert_eq!(
            run.children,
            vec!["s_child".to_string(), "s_skill".to_string()]
        );
    }

    #[test]
    fn a_log_with_two_ends_says_that_rather_than_a_count() {
        let mut events = a_prompt_turn();
        let last = events.last().map(|e| e.seq).unwrap_or(0);
        for at in 1..=2 {
            events.push(event(
                last + at,
                "session_end",
                json!({"total_events": last + at + 1}),
            ));
        }
        let run = assembled(&events);
        assert_eq!(run.ends, 2);
        assert!(
            !run.accounted_for(),
            "a log carrying two ends was accounted for"
        );
        let said = run.unaccounted();
        assert!(
            said.contains("2 events in this log say the session ended"),
            "the report does not say the log holds two ends: {said}"
        );
    }

    #[test]
    fn a_count_that_does_not_agree_says_where_the_end_is_and_what_follows_it() {
        let mut events = a_prompt_turn();
        let last = events.last().map(|e| e.seq).unwrap_or(0);
        events.push(event(last + 1, "session_end", json!({"total_events": 99})));
        events.push(event(
            last + 2,
            "record_exported",
            json!({"path": "/w/out.md"}),
        ));
        let run = assembled(&events);
        let said = run.unaccounted();
        assert!(
            said.contains("this log holds") && said.contains(&format!("the end at {}", last + 1)),
            "the report does not say where the end is: {said}"
        );
        assert!(
            said.contains("with 1 after it"),
            "the report does not say what follows the end, so a reader cannot tell \
             why the two counts differ: {said}"
        );
    }

    #[test]
    fn a_log_that_ends_once_and_agrees_is_accounted_for() {
        let mut events = a_prompt_turn();
        let last = events.last().map(|e| e.seq).unwrap_or(0);
        events.push(event(
            last + 1,
            "session_end",
            json!({"total_events": last + 2}),
        ));
        let run = assembled(&events);
        assert_eq!(run.ends, 1);
        assert!(
            run.accounted_for(),
            "an ordinary log was not accounted for: {}",
            run.unaccounted()
        );
    }

    #[test]
    fn a_gap_in_the_sequence_is_reported_rather_than_read_over() {
        let mut events = a_prompt_turn();
        events.remove(3);
        let run = assembled(&events);
        assert!(!run.accounted_for());
        assert_eq!(
            run.gaps,
            vec![Gap {
                after_seq: 2,
                before_seq: 4,
                missing: 1
            }]
        );
        assert!(
            run.unaccounted().contains("between 2 and 4"),
            "{}",
            run.unaccounted()
        );
    }

    #[test]
    fn a_log_shorter_than_the_session_said_it_would_be_is_reported() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "session_end",
            json!({"final_state": "completed", "total_turns": 1, "total_tool_calls": 1,
                   "total_events": 99, "duration_sec": 4}),
        ));
        let run = assembled(&events);
        assert_eq!(run.declared_events, Some(99));
        assert_eq!(run.counted_events, 7);
        assert!(!run.accounted_for());
        assert!(run.unaccounted().contains("99"), "{}", run.unaccounted());
    }

    #[test]
    fn an_event_written_after_the_session_ended_does_not_contradict_its_own_count() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "session_end",
            json!({"final_state": "completed", "total_turns": 1, "total_tool_calls": 1,
                   "total_events": 7, "duration_sec": 4}),
        ));
        let ended = assembled(&events);
        assert_eq!(ended.counted_events, 7);
        assert_eq!(ended.counted_through_end, 7);
        assert!(ended.accounted_for(), "{}", ended.unaccounted());

        events.push(event(
            7,
            "record_exported",
            json!({"path": "/tmp/out.json", "bytes": 10, "events": 7, "payloads": 0,
                   "truncated": false, "chain_state": "intact"}),
        ));
        let after = assembled(&events);
        assert_eq!(after.counted_events, 8);
        assert_eq!(after.counted_through_end, 7);
        assert!(
            after.accounted_for(),
            "an entry written after the session ended read as a discrepancy: {}",
            after.unaccounted()
        );
        assert_eq!(after.unaccounted(), "");
    }

    #[test]
    fn an_intact_log_accounts_for_itself() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "session_end",
            json!({"final_state": "completed", "total_turns": 1, "total_tool_calls": 1,
                   "total_events": 7, "duration_sec": 4}),
        ));
        let run = assembled(&events);
        assert!(run.accounted_for(), "{}", run.unaccounted());
        assert!(run.unaccounted().is_empty());
    }

    #[test]
    fn an_empty_log_produces_no_turns_and_no_gaps() {
        let run = assembled(&[]);
        assert!(run.turns.is_empty());
        assert!(run.accounted_for());
        assert_eq!(run.counted_events, 0);
    }

    #[test]
    fn events_before_the_first_opener_belong_to_no_turn_and_are_not_lost_from_the_count() {
        let events = vec![
            event(
                0,
                "session_start",
                json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1}),
            ),
            event(
                1,
                "mode_change",
                json!({"action": "enter", "mode": "sentinel"}),
            ),
            event(2, "user_msg", json!({"content": "x", "storage": "inline"})),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1);
        assert_eq!(run.turns[0].opened_seq, 2);
        assert_eq!(run.counted_events, 3);
        assert!(run.accounted_for());
    }

    #[test]
    fn an_error_inside_a_turn_is_carried_on_it() {
        let mut events = a_prompt_turn();
        events.insert(
            5,
            event(
                50,
                "error",
                json!({"source": "tool", "message": "boom", "recoverable": true}),
            ),
        );
        let run = assembled(&events);
        assert_eq!(run.turns[0].errors.len(), 1);
    }

    fn a_turn_the_model_never_answered(error: Value) -> Vec<Event> {
        vec![
            event(0, "session_start", json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1})),
            event(1, "user_msg", json!({"content": "do it", "storage": "inline"})),
            event(2, "model_retry", json!({"attempt": 1, "waited_ms": 10, "why": "HTTP 500"})),
            event(3, "error", error),
            event(4, "session_state_change", json!({"from_state": "running", "to_state": "waiting_user_input", "reason": "waiting_for_user"})),
        ]
    }

    #[test]
    fn a_turn_the_model_never_answered_is_closed_by_the_error_that_stopped_it() {
        let run = assembled(&a_turn_the_model_never_answered(
            json!({"source": "model", "message": "the turn stopped here", "recoverable": true}),
        ));
        assert_eq!(run.turns.len(), 1);
        assert!(!run.turns[0].running(), "a turn the provider stopped reads as still running");
        assert_eq!(run.turns[0].closed_seq, Some(3));
        assert_eq!(run.turns[0].closed_at.as_deref(), Some(crate::events::clock::iso8601(21_204_180).as_str()));
        assert_eq!(run.turns[0].errors, vec![3]);
    }

    #[test]
    fn an_error_that_does_not_stop_the_turn_leaves_it_open() {
        for error in [
            json!({"source": "model", "message": "timed out", "recoverable": true, "context": {"timeout": true}}),
            json!({"source": "tool", "message": "boom", "recoverable": true}),
            json!({"source": "mcp", "message": "a server changed a tool", "recoverable": true}),
        ] {
            let run = assembled(&a_turn_the_model_never_answered(error.clone()));
            assert!(run.turns[0].running(), "{error} closed the turn");
        }
        let mut answered = a_prompt_turn();
        answered.insert(
            2,
            event(
                40,
                "error",
                json!({"source": "model", "message": "timed out", "recoverable": true, "context": {"timeout": true}}),
            ),
        );
        let run = assembled(&answered);
        assert_eq!(run.turns[0].closed_seq, Some(5), "a retried timeout moved where the turn closed");
    }

    #[test]
    fn a_model_answer_after_the_stopping_error_still_closes_where_it_answered() {
        let mut events = a_turn_the_model_never_answered(
            json!({"source": "model", "message": "the turn stopped here", "recoverable": true}),
        );
        events.truncate(4);
        events.push(event(
            5,
            "model_turn",
            json!({"turn": 1, "finish_reason": "stop", "tokens_in": 5, "tokens_out": 1, "latency_ms": 10, "storage": "inline"}),
        ));
        let run = assembled(&events);
        assert_eq!(run.turns[0].closed_seq, Some(5));
    }

    #[test]
    fn every_opener_and_provenance_survives_the_crossing_into_a_view() {
        let openers: std::collections::BTreeSet<&str> =
            [Opener::Prompt, Opener::Wake, Opener::Spawn]
                .iter()
                .map(|opener| opener.as_str())
                .collect();
        assert_eq!(openers.len(), 3, "two openers answer to one name");
        let names: std::collections::BTreeSet<&str> = [
            Provenance::Reported,
            Provenance::PartlyReported,
            Provenance::EstimatedFromPromptBytes,
            Provenance::Absent,
        ]
        .iter()
        .map(|provenance| provenance.as_str())
        .collect();
        assert_eq!(names.len(), 4, "two provenances answer to one name");

        let document = to_json(&assembled(&a_prompt_turn()));
        assert_eq!(document["turns"][0]["opener"], Opener::Prompt.as_str());
        assert_eq!(
            document["turns"][0]["tokens_in"]["provenance"],
            Provenance::Reported.as_str()
        );
    }

    #[test]
    fn two_turns_in_one_session_do_not_share_their_tools_or_their_tokens() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "user_msg",
            json!({"content": "again", "storage": "inline"}),
        ));
        events.push(event(
            7,
            "model_turn",
            json!({"turn": 3, "finish_reason": "stop", "tokens_in": 5, "tokens_out": 1,
                   "latency_ms": 10, "storage": "inline"}),
        ));
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 2);
        assert_eq!(run.turns[0].tools.len(), 1);
        assert!(run.turns[1].tools.is_empty());
        assert_eq!(run.turns[1].tokens_in.value, 5);
        assert_eq!(run.turns[1].index, 1);
    }

    #[test]
    fn every_token_figure_in_the_document_says_where_it_came_from() {
        let run = assembled(&a_prompt_turn());
        let document = to_json(&run);
        let turn = &document["turns"][0];
        assert_eq!(turn["tokens_in"]["provenance"], "reported");
        assert_eq!(turn["tokens_out"]["provenance"], "reported");
        assert_eq!(turn["tokens_in"]["value"], 240);
        assert_eq!(document["session"], "s_run");
        assert_eq!(document["accounted_for"], true);
    }

    #[test]
    fn the_document_carries_what_it_cannot_account_for() {
        let mut events = a_prompt_turn();
        events.remove(3);
        let document = to_json(&assembled(&events));
        assert_eq!(document["accounted_for"], false);
        assert_eq!(document["gaps"][0]["missing"], 1);
        assert!(
            document["unaccounted"]
                .as_str()
                .is_some_and(|said| said.contains("between 2 and 4")),
            "{}",
            document["unaccounted"]
        );
    }

    #[test]
    fn a_running_turn_reaches_the_document_with_no_numbers_invented() {
        let mut events = a_prompt_turn();
        events.truncate(4);
        let document = to_json(&assembled(&events));
        let turn = &document["turns"][0];
        assert_eq!(turn["running"], true);
        assert_eq!(turn["closed_at"], Value::Null);
        assert_eq!(turn["elapsed_secs"], Value::Null);
        assert_eq!(turn["tools"][0]["unfinished"], true);
    }

    #[test]
    fn an_event_belonging_to_another_session_is_counted_and_left_out() {
        let mut events = a_prompt_turn();
        let mut stray = event(
            9,
            "model_turn",
            json!({"turn": 9, "finish_reason": "stop", "tokens_in": 9999, "tokens_out": 1,
                   "latency_ms": 1, "storage": "inline"}),
        );
        stray.session = "s_other".to_string();
        events.push(stray);

        let run = assembled(&events);
        assert_eq!(run.foreign_events, 1);
        assert!(!run.accounted_for());
        assert!(
            run.unaccounted().contains("another session"),
            "{}",
            run.unaccounted()
        );
        assert_eq!(
            run.turns[0].tokens_in.value, 240,
            "another session's tokens were folded into this one"
        );
    }

    #[test]
    fn a_tool_result_answering_no_call_in_this_log_is_reported() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "tool_result",
            json!({"call_id": "gone", "tool": "Bash", "success": true, "result": "",
                   "duration_ms": 1, "storage": "inline"}),
        ));
        let run = assembled(&events);
        assert_eq!(run.orphan_results, vec![6]);
        assert!(!run.accounted_for());
        assert!(
            run.unaccounted().contains("answers a call"),
            "{}",
            run.unaccounted()
        );
    }

    #[test]
    fn a_result_arriving_after_the_next_prompt_still_finds_its_call() {
        let mut events = a_prompt_turn();
        let result = events.remove(4);
        events.insert(
            4,
            event(
                40,
                "user_msg",
                json!({"content": "again", "storage": "inline"}),
            ),
        );
        events.push(result);
        let run = assembled(&events);
        let unfinished: Vec<&ToolRun> = run
            .turns
            .iter()
            .flat_map(|turn| turn.tools.iter())
            .filter(|tool| tool.unfinished())
            .collect();
        assert!(
            unfinished.is_empty(),
            "a result that arrived after the next prompt was thrown away: {unfinished:?}"
        );
        assert!(run.orphan_results.is_empty());
    }

    #[test]
    fn events_out_of_file_order_do_not_invent_a_gap() {
        let mut events = a_prompt_turn();
        events.swap(3, 4);
        let run = assembled(&events);
        assert!(
            run.gaps.is_empty(),
            "a reordered file was read as a log with holes in it: {:?}",
            run.gaps
        );
    }

    #[test]
    fn a_line_that_could_not_be_read_is_carried_into_the_accounting() {
        let run = assemble_run("s_run", &a_prompt_turn(), 2, Window::whole());
        assert_eq!(run.unreadable_lines, 2);
        assert!(!run.accounted_for());
        assert!(
            run.unaccounted().contains("could not be read"),
            "{}",
            run.unaccounted()
        );
    }

    #[test]
    fn a_token_sum_over_a_turn_where_one_model_turn_reported_nothing_says_partly() {
        let events = vec![
            event(0, "user_msg", json!({"content": "x", "storage": "inline"})),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "tool_calls", "tokens_in": 100,
                       "tokens_out": 10, "latency_ms": 5, "storage": "inline"}),
            ),
            event(
                2,
                "model_turn",
                json!({"turn": 2, "finish_reason": "stop", "latency_ms": 5,
                       "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(
            run.turns[0].tokens_in.provenance,
            Provenance::PartlyReported
        );
        assert_eq!(run.turns[0].tokens_in.value, 100);
        assert_eq!(run.turns[0].tokens_in_reported_on, 1);
        assert_eq!(run.turns[0].model_turns.len(), 2);
    }

    #[test]
    fn a_finish_reason_already_recorded_is_not_erased_by_a_turn_that_omits_it() {
        let events = vec![
            event(0, "user_msg", json!({"content": "x", "storage": "inline"})),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "tool_calls", "tokens_in": 1, "tokens_out": 1,
                       "latency_ms": 1, "storage": "inline"}),
            ),
            event(
                2,
                "model_turn",
                json!({"turn": 2, "tokens_in": 1, "tokens_out": 1, "latency_ms": 1,
                       "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns[0].finish_reason.as_deref(), Some("tool_calls"));
        assert!(
            run.turns[0].running(),
            "a model turn with no finish reason closed a turn that had asked for tools"
        );
    }

    #[test]
    fn a_call_id_reused_across_turns_matches_the_older_call_first() {
        let events = vec![
            event(
                0,
                "user_msg",
                json!({"content": "one", "storage": "inline"}),
            ),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "tool_calls", "tokens_in": 1, "tokens_out": 1,
                       "latency_ms": 1, "storage": "inline"}),
            ),
            event(
                2,
                "tool_call",
                json!({"tool": "Read", "call_id": "c1", "args": {}, "budget_remaining": 9}),
            ),
            event(
                3,
                "user_msg",
                json!({"content": "two", "storage": "inline"}),
            ),
            event(
                4,
                "model_turn",
                json!({"turn": 2, "finish_reason": "tool_calls", "tokens_in": 1, "tokens_out": 1,
                       "latency_ms": 1, "storage": "inline"}),
            ),
            event(
                5,
                "tool_call",
                json!({"tool": "Bash", "call_id": "c1", "args": {}, "budget_remaining": 8}),
            ),
            event(
                6,
                "tool_result",
                json!({"call_id": "c1", "tool": "Read", "success": true, "result": "",
                       "duration_ms": 11, "storage": "inline"}),
            ),
            event(
                7,
                "tool_result",
                json!({"call_id": "c1", "tool": "Bash", "success": false, "result": "",
                       "duration_ms": 22, "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns[0].tools[0].tool, "Read");
        assert_eq!(
            run.turns[0].tools[0].duration_ms,
            Some(11),
            "a reused call id gave the first call the second call's result"
        );
        assert_eq!(run.turns[1].tools[0].duration_ms, Some(22));
        assert!(run.orphan_results.is_empty());
    }

    #[test]
    fn a_windowed_read_is_not_reported_as_a_log_that_cannot_account_for_itself() {
        let mut events = a_prompt_turn();
        events.push(event(
            6,
            "session_end",
            json!({"final_state": "completed", "total_turns": 1, "total_tool_calls": 1,
                   "total_events": 7, "duration_sec": 4}),
        ));
        let tail = &events[4..];
        let run = assemble_run(
            "s_run",
            tail,
            0,
            Window {
                from_seq: 4,
                truncated: false,
            },
        );
        assert!(
            run.accounted_for(),
            "a partial read was called unaccountable: {}",
            run.unaccounted()
        );
        assert!(run.window.is_partial());

        let whole = assemble_run("s_run", &events, 0, Window::whole());
        assert!(whole.accounted_for(), "{}", whole.unaccounted());
    }

    #[test]
    fn a_windowed_read_still_reports_a_hole_inside_the_window() {
        let mut events = a_prompt_turn();
        events.remove(3);
        let run = assemble_run(
            "s_run",
            &events,
            0,
            Window {
                from_seq: 1,
                truncated: false,
            },
        );
        assert!(!run.accounted_for(), "a hole inside the window was excused");
        assert_eq!(run.gaps.len(), 1);
    }

    #[test]
    fn a_repeated_sequence_number_is_reported_rather_than_counted_twice() {
        let mut events = a_prompt_turn();
        events.push(events[5].clone());
        let run = assembled(&events);
        assert_eq!(run.repeated_events, 1);
        assert!(!run.accounted_for());
        assert!(
            run.unaccounted().contains("repeat a sequence number"),
            "{}",
            run.unaccounted()
        );
        let whole = assembled(&a_prompt_turn());
        assert_eq!(
            run.turns[0].tokens_in.value, whole.turns[0].tokens_in.value,
            "a repeated line was folded into the turn a second time"
        );
        assert_eq!(run.turns[0].model_turns, whole.turns[0].model_turns);
        assert_eq!(run.counted_events, whole.counted_events);
    }

    #[test]
    fn a_partial_read_still_says_what_it_could_not_read() {
        let run = assemble_run(
            "s_run",
            &a_prompt_turn(),
            1,
            Window {
                from_seq: 0,
                truncated: true,
            },
        );
        assert!(!run.accounted_for());
        assert!(
            run.unaccounted().contains("could not be read"),
            "a partial read refused to account for itself and gave no reason: {:?}",
            run.unaccounted()
        );
    }

    #[test]
    fn a_window_opening_after_the_turn_did_reports_the_events_it_could_not_place() {
        let events = a_prompt_turn();
        let run = assemble_run(
            "s_run",
            &events[2..],
            0,
            Window {
                from_seq: 2,
                truncated: false,
            },
        );
        assert!(run.turns.is_empty());
        assert_eq!(
            run.unturned_events, 3,
            "a window opening after its turn did lost its events without saying so"
        );
        assert!(
            run.orphan_results.is_empty(),
            "a window cannot see the call a result answers, so it must not claim the \
             result answers nothing: {:?}",
            run.orphan_results
        );
        assert!(
            run.accounted_for(),
            "a window that opens mid-turn is a partial read, not a broken log: {}",
            run.unaccounted()
        );
    }

    #[test]
    fn one_model_turn_reporting_only_input_leaves_the_output_sum_partly_reported() {
        let events = vec![
            event(0, "user_msg", json!({"content": "x", "storage": "inline"})),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "tool_calls", "tokens_in": 100,
                       "latency_ms": 1, "storage": "inline"}),
            ),
            event(
                2,
                "model_turn",
                json!({"turn": 2, "finish_reason": "stop", "tokens_out": 50,
                       "latency_ms": 1, "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(
            run.turns[0].tokens_in.provenance,
            Provenance::PartlyReported,
            "one counter served two figures"
        );
        assert_eq!(
            run.turns[0].tokens_out.provenance,
            Provenance::PartlyReported
        );
        assert_eq!(run.turns[0].tokens_in_reported_on, 1);
        assert_eq!(run.turns[0].tokens_out_reported_on, 1);
    }

    #[test]
    fn a_backwards_clock_reports_no_elapsed_time_rather_than_a_negative_one() {
        let mut events = a_prompt_turn();
        events[5].ts = crate::events::clock::iso8601(21_200_400);
        let run = assembled(&events);
        assert_eq!(run.turns[0].elapsed_secs(), None);
    }

    #[test]
    fn an_agent_backed_attended_session_opens_on_its_prompt_and_not_on_its_start() {
        let mut events = a_prompt_turn();
        events[0].payload.insert("agent".into(), json!("minuteman"));
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1, "an attended run grew a phantom turn");
        assert_eq!(run.turns[0].opener, Opener::Prompt);
        assert_eq!(run.turns[0].opened_seq, 1);
    }

    #[test]
    fn a_child_session_opens_on_the_spawn_that_produced_it() {
        let events = vec![
            event(
                0,
                "session_start",
                json!({"project_path": "/w", "model_id": "m", "config_snapshot": {}, "pid": 1,
                       "parent_session": "s_parent"}),
            ),
            event(
                1,
                "model_turn",
                json!({"turn": 1, "finish_reason": "stop", "tokens_in": 1, "tokens_out": 1,
                       "latency_ms": 1, "storage": "inline"}),
            ),
        ];
        let run = assembled(&events);
        assert_eq!(run.turns.len(), 1);
        assert_eq!(run.turns[0].opener, Opener::Spawn);
    }
}
