use serde_json::{Map, Value};

use crate::events::Event;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    pub seq: u64,
    pub event_type: String,
    pub subject: String,
    pub because: Vec<String>,
    pub rule: Option<String>,
    pub points_at: Vec<u64>,
}

impl Explanation {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "seq": self.seq,
            "type": self.event_type,
            "subject": self.subject,
            "because": self.because,
            "rule": self.rule,
            "points_at": self.points_at,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoSuchEvent { seq: u64 },
    NotExplainable { seq: u64, event_type: String },
    RecordsTheModel { seq: u64, event_type: String },
}

impl Refusal {
    pub fn message(&self) -> String {
        match self {
            Refusal::NoSuchEvent { seq } => {
                format!("This log holds no event {seq}.")
            }
            Refusal::RecordsTheModel { seq, event_type } => format!(
                "Event {seq} is a `{event_type}`, which records what the model produced \
                 rather than something the runtime decided. This explains the runtime's \
                 decisions only."
            ),
            Refusal::NotExplainable { seq, event_type } => format!(
                "Event {seq} is a `{event_type}`, which is not one of the runtime \
                 decisions this explains."
            ),
        }
    }
}

pub static EXPLAINED: &[&str] = &[
    "perm_request",
    "perm_grant",
    "grant_revoked",
    "skill_auto_loaded",
    "skill_loaded",
    "skill_invoked",
    "mode_change",
    "gate_change",
    "mode_conflict_prompt",
    "mode_resolution",
    "lock_engaged",
    "lock_released",
    "unlock_override",
    "context_pruned",
    "context_compacted",
    "stub_retrieved",
    "pin",
    "unpin",
    "model_fallback",
    "model_chain_exhausted",
    "tool_budget_exceeded",
    "resource_limit_hit",
    "hook_fired",
    "fragment_fired",
    "catastrophic_override",
    "user_msg",
    "tool_result",
];

pub fn explainable(event_type: &str) -> bool {
    EXPLAINED.contains(&event_type)
}

pub fn records_the_model(event_type: &str) -> bool {
    matches!(
        event_type,
        "model_turn" | "model_change" | "context_toggle" | "agent_message"
    )
}

pub fn why(events: &[Event], seq: u64) -> Result<Explanation, Refusal> {
    let Some(event) = events.iter().find(|event| event.seq == seq) else {
        return Err(Refusal::NoSuchEvent { seq });
    };
    if !explainable(&event.event_type) {
        if records_the_model(&event.event_type) {
            return Err(Refusal::RecordsTheModel {
                seq,
                event_type: event.event_type.clone(),
            });
        }
        return Err(Refusal::NotExplainable {
            seq,
            event_type: event.event_type.clone(),
        });
    }
    Ok(explain(events, event))
}

fn explain(events: &[Event], event: &Event) -> Explanation {
    let mut out = Explanation {
        seq: event.seq,
        event_type: event.event_type.clone(),
        subject: String::new(),
        because: Vec::new(),
        rule: None,
        points_at: Vec::new(),
    };
    let p = &event.payload;

    match event.event_type.as_str() {
        "perm_request" => {
            let tool = text(p, "tool").unwrap_or_else(|| "a tool".into());
            out.subject = format!("`{tool}` asked for permission");
            if let Some(class) = text(p, "action_class") {
                out.because
                    .push(format!("the call was classified as `{class}`"));
            }
            if let Some(layer) = text(p, "classifier_layer") {
                out.because
                    .push(format!("layer `{layer}` of the classifier decided that"));
            }
            if let Some(summary) = text(p, "args_summary") {
                out.because.push(format!("the call was `{summary}`"));
            }
            if let Some(scope) = p
                .get("sandbox")
                .and_then(Value::as_object)
                .and_then(|sandbox| sandbox.get("scope"))
                .and_then(Value::as_str)
            {
                out.because.push(format!("the sandbox scope was `{scope}`"));
            }
            if let Some(answer) = answer_to(events, event, p) {
                out.points_at.push(answer.seq);
                out.because.push(format!(
                    "you answered `{}` at event {}",
                    text(&answer.payload, "decision").unwrap_or_default(),
                    answer.seq
                ));
            }
            out.rule = Some(
                "A call in a class the operator has not granted is put to the operator. \
                 An answer of `granted_session` covers the rest of this session; \
                 `granted` covers this call alone; `denied` refuses it."
                    .into(),
            );
        }
        "perm_grant" if text(p, "decision").as_deref() == Some("not_asked") => {
            out.subject = format!(
                "`{}` was let through without a question to the operator",
                text(p, "tool").unwrap_or_default()
            );
            if let Some(passed_by) = text(p, "scope") {
                out.because.push(format!("it was passed by `{passed_by}`"));
            }
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
            out.rule = Some(
                "A call is put to the operator unless a reading tool, the read allowlist, a \
                 structural read, a model verdict of read, a grant, the server's trust or the \
                 rebel profile passes it; the record names which one did."
                    .into(),
            );
        }
        "perm_grant" => {
            let decision = text(p, "decision").unwrap_or_default();
            let covered_already =
                decision == "granted_standing" || decision == "granted_session_held";
            out.subject = match covered_already {
                true => format!("a permission was already covered, as `{decision}`"),
                false => format!("a permission was answered `{decision}`"),
            };
            if let Some(request) = request_for(events, event, p) {
                out.points_at.push(request.seq);
                out.because.push(format!(
                    "it answered the request at event {} for `{}`",
                    request.seq,
                    text(&request.payload, "tool").unwrap_or_default()
                ));
            }
            if let Some(operator) = text(p, "operator") {
                out.because.push(match covered_already {
                    true => format!("it was covered by a grant from {operator}"),
                    false => format!("`{operator}` answered it"),
                });
            }
            out.rule = Some(
                "A grant covers what its answer says and no more. It can be withdrawn \
                 while the session runs."
                    .into(),
            );
        }
        "grant_revoked" => {
            out.subject = format!(
                "the grant for `{}` was withdrawn",
                text(p, "tool").unwrap_or_default()
            );
            if let Some(operator) = text(p, "operator") {
                out.because.push(format!("`{operator}` withdrew it"));
            }
            out.rule = Some(
                "A withdrawn grant stops covering later calls. The next call in its class \
                 is put to the operator again."
                    .into(),
            );
        }
        "skill_auto_loaded" => {
            out.subject = format!(
                "the skill `{}` loaded itself",
                text(p, "skill").unwrap_or_default()
            );
            if let Some(path) = text(p, "trigger_path") {
                out.because.push(format!("`{path}` matched its trigger"));
            }
            if let Some(at) = whole_number(p, "trigger_event_seq") {
                out.points_at.push(at);
                out.because
                    .push(format!("the file was touched at event {at}"));
            }
            if let Some(slot) = whole_number(p, "slot_tokens") {
                out.because.push(format!(
                    "it took roughly {slot} tokens of the window, counted by word"
                ));
            }
            if let Some(also) = list(p, "also_matched") {
                out.because
                    .push(format!("`{also}` matched too and did not win"));
            }
            out.rule = Some(
                "A skill loads when a path it names is touched. Narrowing its trigger \
                 keeps it out of the window."
                    .into(),
            );
        }
        "skill_loaded" => {
            out.subject = format!(
                "the skill `{}` loaded",
                text(p, "skill").unwrap_or_default()
            );
            if let Some(trigger) = text(p, "load_trigger") {
                out.because.push(format!("`{trigger}` loaded it"));
            }
            out.rule = Some("A skill enters the window when something loads it.".into());
        }
        "skill_invoked" => {
            out.subject = format!("the skill `{}` ran", text(p, "skill").unwrap_or_default());
            if let Some(invocation) = text(p, "invocation") {
                out.because
                    .push(format!("it was invoked as `{invocation}`"));
            }
            if let Some(mode) = text(p, "context_mode") {
                out.because.push(format!("it ran in `{mode}` context"));
            }
        }
        "mode_change" => {
            out.subject = format!(
                "the mode `{}` was changed: the action was `{}`",
                text(p, "mode").unwrap_or_default(),
                text(p, "action").unwrap_or_else(|| "unnamed".into())
            );
            if let Some(stack) = list(p, "stack") {
                out.because.push(format!("the mode stack became `{stack}`"));
            }
            out.rule = Some(
                "A mode is a set of rules over the whole session. It stays until it is \
                 left."
                    .into(),
            );
        }
        "gate_change" => {
            out.subject = format!(
                "the gate moved from `{}` to `{}`",
                text(p, "from_gate").unwrap_or_default(),
                text(p, "to_gate").unwrap_or_default()
            );
            if let Some(trigger) = text(p, "trigger") {
                out.because.push(format!("`{trigger}` moved it"));
            }
            if let Some(mode) = text(p, "mode") {
                out.because.push(format!("the mode was `{mode}`"));
            }
            out.rule = Some("A gate is the stage a mode is in. Its rules change with it.".into());
        }
        "mode_conflict_prompt" => {
            out.subject = format!(
                "`{}` and `{}` disagreed",
                text(p, "target_mode").unwrap_or_default(),
                text(p, "conflicting_mode").unwrap_or_default()
            );
            let overlapping = members(p.get("overlapping_fields"), "field");
            if !overlapping.is_empty() {
                out.because
                    .push(format!("they both set `{}`", overlapping.join("`, `")));
            }
            if let Some(reason) = text(p, "refusal_reason") {
                out.because.push(reason);
            }
            out.rule = Some(
                "A field two modes both set is put to the operator rather than resolved \
                 silently."
                    .into(),
            );
        }
        "mode_resolution" => {
            out.subject = format!(
                "`{}` won the field `{}`",
                text(p, "chosen_mode").unwrap_or_default(),
                text(p, "field").unwrap_or_default()
            );
            out.rule = Some("The mode the operator chose holds the field.".into());
        }
        "lock_engaged" => {
            out.subject = format!("the gate `{}` locked", text(p, "gate").unwrap_or_default());
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
            if let Some(held) = text(p, "held_by") {
                out.because.push(format!("`{held}` holds it"));
            }
            out.rule = Some(
                "A lock holds a gate until its condition clears or the operator overrides \
                 it."
                .into(),
            );
        }
        "lock_released" => {
            out.subject = format!(
                "the gate `{}` unlocked",
                text(p, "gate").unwrap_or_default()
            );
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
        }
        "unlock_override" => {
            out.subject = format!(
                "the gate `{}` was unlocked by hand",
                text(p, "gate").unwrap_or_default()
            );
            if let Some(operator) = text(p, "operator") {
                out.because.push(format!("`{operator}` overrode it"));
            }
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
            out.rule = Some(
                "An override is recorded with who made it and why, and does not lift the \
                 lock for later sessions."
                    .into(),
            );
        }
        "context_pruned" => {
            out.subject = "content left the window".into();
            let removed = span_seqs(p.get("pruned_spans"));
            if !removed.is_empty() {
                out.because.push(format!(
                    "the events removed were {}",
                    removed
                        .iter()
                        .map(u64::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                out.points_at.extend(removed);
            }
            if let Some(freed) = whole_number(p, "tokens_freed") {
                out.because.push(format!("{freed} tokens came back"));
            }
            if p.get("released").and_then(Value::as_bool) == Some(true) {
                out.because
                    .push("the agent released it rather than the window filling".into());
            } else if p.get("forced").and_then(Value::as_bool) == Some(true) {
                out.because
                    .push("the window was over its threshold and pruning was forced".into());
            } else if p.contains_key("tokens_freed") {
                out.because.push("the window reached its threshold".into());
            }
            out.rule = Some(
                "Content is pruned when the window reaches its threshold and it is not \
                 pinned. Pinning keeps content in the window."
                    .into(),
            );
        }
        "context_compacted" => {
            out.subject = "a run of events was replaced by a summary".into();
            if let (Some(from), Some(to)) = (whole_number(p, "from_seq"), whole_number(p, "to_seq"))
            {
                out.because
                    .push(format!("events {from} to {to} were summarized"));
                out.points_at.push(from);
                out.points_at.push(to);
            }
            if let (Some(before), Some(after)) = (
                whole_number(p, "tokens_before"),
                whole_number(p, "tokens_after"),
            ) {
                out.because
                    .push(format!("the window went from {before} tokens to {after}"));
            }
            if let Some(model) = text(p, "summary_model") {
                out.because.push(format!("`{model}` wrote the summary"));
            }
            out.rule = Some(
                "Compaction replaces a run of events with a summary when the window \
                 cannot be brought under its threshold by pruning alone."
                    .into(),
            );
        }
        "stub_retrieved" => {
            out.subject = "a stub was fetched back".into();
            if let Some(at) = whole_number(p, "retrieved_seq") {
                out.points_at.push(at);
                out.because
                    .push(format!("it was the content of event {at}"));
            }
            if let Some(verdict) = text(p, "verdict") {
                out.because
                    .push(format!("the verdict on it was `{verdict}`"));
            }
            if let Some(superseded) = whole_number(p, "superseding_write_seq") {
                out.points_at.push(superseded);
                out.because
                    .push(format!("event {superseded} wrote over it since"));
            }
            out.rule = Some(
                "A stub stands in for content the window did not hold. Fetching it back \
                 says whether it is still what it was."
                    .into(),
            );
        }
        "pin" => {
            out.subject = format!(
                "event {} was pinned",
                whole_number(p, "pinned_seq").unwrap_or_default()
            );
            if let Some(at) = whole_number(p, "pinned_seq") {
                out.points_at.push(at);
            }
            if let Some(by) = text(p, "pinned_by") {
                out.because.push(format!("`{by}` pinned it"));
            }
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
            out.rule = Some("Pinned content is not pruned.".into());
        }
        "unpin" => {
            out.subject = format!(
                "event {} was unpinned",
                whole_number(p, "unpinned_seq").unwrap_or_default()
            );
            if let Some(at) = whole_number(p, "unpinned_seq") {
                out.points_at.push(at);
            }
            out.rule = Some("Unpinned content is pruned like anything else.".into());
        }
        "model_fallback" => {
            out.subject = format!(
                "the model moved from `{}` to `{}`",
                text(p, "from_model").unwrap_or_default(),
                text(p, "to_model").unwrap_or_default()
            );
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
            if let Some(status) = whole_number(p, "http_status") {
                out.because.push(format!("the provider answered {status}"));
            }
            if let Some(attempt) = whole_number(p, "retry_attempt") {
                out.because.push(format!("it was attempt {attempt}"));
            }
            out.rule = Some(
                "A model that cannot answer is followed by the next in its chain. The \
                 chain is the operator's to set."
                    .into(),
            );
        }
        "model_chain_exhausted" => {
            out.subject = "no model in the chain answered".into();
            if let Some(primary) = text(p, "primary_model") {
                out.because.push(format!("it began at `{primary}`"));
            }
            let tried = members(p.get("attempted"), "model");
            if !tried.is_empty() {
                out.because
                    .push(format!("it tried `{}`", tried.join("`, `")));
            }
            if let Some(last) = text(p, "last_error") {
                out.because.push(format!("the last answer was `{last}`"));
            }
            out.rule = Some(
                "The chain is tried in order and stops when it runs out. A longer chain \
                 has more to fall back to."
                    .into(),
            );
        }
        "tool_budget_exceeded" => {
            out.subject = format!(
                "`{}` ran out of budget",
                text(p, "tool").unwrap_or_default()
            );
            if let (Some(kind), Some(limit)) =
                (text(p, "limit_type"), whole_number(p, "limit_value"))
            {
                out.because.push(format!("its `{kind}` budget is {limit}"));
            }
            if let Some(current) = whole_number(p, "current_count") {
                out.because.push(format!("it had reached {current}"));
            }
            out.rule = Some(
                "A tool stops when it reaches its budget. The budget is the operator's \
                 to set."
                    .into(),
            );
        }
        "resource_limit_hit" => {
            out.subject = format!(
                "the `{}` limit was reached",
                text(p, "limit_type").unwrap_or_default()
            );
            if let (Some(limit), Some(current)) = (text(p, "limit_value"), text(p, "current_value"))
            {
                out.because
                    .push(format!("the limit is `{limit}` and it reached `{current}`"));
            }
            if let Some(action) = text(p, "action_taken") {
                out.because
                    .push(format!("the runtime's action was `{action}`"));
            }
            out.rule = Some(
                "A limit is enforced by the runtime, not asked about. Raising it is a \
                 configuration change."
                    .into(),
            );
        }
        "hook_fired" => {
            out.subject = format!("the hook `{}` fired", text(p, "hook").unwrap_or_default());
            if let Some(at) = text(p, "event") {
                out.because.push(format!("it is bound to `{at}`"));
            }
            if let Some(response) = text(p, "response") {
                out.because.push(if response == "failed" {
                    "it did not answer, so the action was let through".to_string()
                } else if response == "not_run" {
                    "it was not run: it had been given up on, so the action was let through"
                        .to_string()
                } else {
                    format!("it answered `{response}`")
                });
            }
            if let Some(reason) = text(p, "reason") {
                out.because.push(reason);
            }
            out.rule = Some(
                "A hook runs at the position it is bound to, every time that position is \
                 reached."
                    .into(),
            );
        }
        "fragment_fired" => {
            out.subject = "a fragment was added to the prompt".into();
            if let Some(trigger) = text(p, "trigger") {
                out.because.push(format!("`{trigger}` triggered it"));
            }
            if let Some(mode) = text(p, "mode") {
                out.because.push(format!("the mode was `{mode}`"));
            }
            out.rule = Some(
                "A fragment is added when its trigger matches, and belongs to the mode \
                 that declares it."
                    .into(),
            );
        }
        "catastrophic_override" => {
            out.subject = "a command matched a catastrophic pattern".into();
            if let Some(command) = text(p, "command") {
                out.because.push(format!("the command was `{command}`"));
            }
            if let Some(pattern) = text(p, "pattern_matched") {
                out.because
                    .push(format!("it matched the pattern `{pattern}`"));
            }
            match text(p, crate::sandbox::catastrophic::ROUTE).as_deref() {
                Some("rebel_bypass") => out.because.push(
                    "Rebel Mode was active and the configured posture for that pattern \
                     allowed it, so nobody was asked"
                        .into(),
                ),
                Some("type_back") => {
                    let [yes, no] = crate::sandbox::catastrophic::OPERATOR_ANSWERS;
                    match text(p, crate::sandbox::catastrophic::OPERATOR_RESPONSE).as_deref() {
                        Some(answer) if answer == yes => out
                            .because
                            .push("the operator typed the confirmation phrase".into()),
                        Some(answer) if answer == no => out
                            .because
                            .push("the operator did not type the confirmation phrase".into()),
                        Some(other) => out.because.push(format!(
                            "the recorded response was `{other}`, which is not an answer \
                             this build understands"
                        )),
                        None => out
                            .because
                            .push("the record does not say what the operator answered".into()),
                    }
                }
                Some(other) => {
                    out.because.push(format!(
                        "it took the `{other}` route, which is not one this build understands"
                    ));
                    if let Some(response) = text(p, crate::sandbox::catastrophic::OPERATOR_RESPONSE)
                    {
                        out.because
                            .push(format!("the recorded response was `{response}`"));
                    }
                }
                None => {
                    if let Some(response) = text(p, crate::sandbox::catastrophic::OPERATOR_RESPONSE)
                    {
                        out.because.push(format!(
                            "the recorded response was `{response}`, on a record that does \
                             not say whether anybody was asked"
                        ));
                    }
                }
            }
            out.rule = Some(
                "A command matching a catastrophic pattern does not run on the strength \
                 of the model asking for it. The pattern list is not configurable. Only \
                 Rebel Mode, configured per pattern by the operator, lets one through \
                 without a prompt."
                    .into(),
            );
        }
        "user_msg" | "tool_result" => {
            out.subject = if event.event_type == "user_msg" {
                "a message was held back from the window".into()
            } else {
                "a tool result was held back from the window".into()
            };
            if p.get("not_stored").and_then(Value::as_bool) == Some(true) {
                out.subject = "the original content was not stored".into();
                out.because.push("there was not enough room on the disk to file it".into());
                out.rule = Some("The original content cannot be retrieved. Free space before repeating the request or tool.".into());
            } else if p.get("not_stored").is_none() && p.get("content")
                .or_else(|| p.get("result").and_then(|result| result.get("content")))
                .and_then(Value::as_str)
                .is_some_and(|content| crate::context::stubs::is_unstored_notice(
                    content, event.seq, p.get("tool").and_then(Value::as_str).unwrap_or(&event.event_type),
                ))
            {
                out.subject = "the retained notice says the content was not stored".into();
                out.because.push("this older record retains a NOT STORED notice, without a separate storage-outcome flag".into());
                out.rule = Some("The notice says the original cannot be retrieved. Its disk-space cause cannot be independently confirmed from this record.".into());
            } else if p.get("stubbed_at_ingestion").and_then(Value::as_bool) == Some(true) {
                if let Some(bytes) = whole_number(p, "ingestion_threshold_bytes") {
                    out.because.push(format!(
                        "it arrived larger than the {bytes}-byte ingestion threshold"
                    ));
                }
                if let Some(tokens) = whole_number(p, "ingestion_threshold_tokens") {
                    out.because.push(format!(
                        "the threshold is also {tokens} tokens, estimated at four bytes each"
                    ));
                }
                out.rule = Some(
                    "Content larger than the ingestion threshold enters the window as a \
                     stub and can be fetched back. Raising the threshold lets more in."
                        .into(),
                );
            } else if text(p, "storage").as_deref() == Some("spilled") {
                out.subject = "the content was stored outside the log".into();
                if let Some(hash) = text(p, "blob_hash") {
                    out.because
                        .push(format!("it is held under the hash `{hash}`"));
                }
                out.rule = Some(
                    "Content over the inline threshold is written beside the log and the \
                     event carries its hash."
                        .into(),
                );
            } else {
                out.subject = "nothing was held back".into();
                out.because
                    .push("it was small enough to enter the window whole".into());
            }
        }
        _ => {}
    }

    if out.subject.is_empty() {
        out.subject = format!("a `{}` was recorded", event.event_type);
    }
    out.points_at.retain(|at| *at != event.seq);
    out.points_at.sort_unstable();
    out.points_at.dedup();
    out
}

fn answer_to<'a>(
    events: &'a [Event],
    request: &Event,
    p: &Map<String, Value>,
) -> Option<&'a Event> {
    let call_id = text(p, "call_id")?;
    events
        .iter()
        .filter(|event| {
            event.event_type == "perm_grant"
                && event.seq > request.seq
                && text(&event.payload, "call_id").as_deref() == Some(call_id.as_str())
        })
        .min_by_key(|event| event.seq)
}

fn request_for<'a>(
    events: &'a [Event],
    grant: &Event,
    p: &Map<String, Value>,
) -> Option<&'a Event> {
    let call_id = text(p, "call_id")?;
    events
        .iter()
        .filter(|event| {
            event.event_type == "perm_request"
                && event.seq < grant.seq
                && text(&event.payload, "call_id").as_deref() == Some(call_id.as_str())
        })
        .max_by_key(|event| event.seq)
}

fn members(field: Option<&Value>, key: &str) -> Vec<String> {
    field
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| match item {
                    Value::Object(fields) => {
                        fields.get(key).and_then(Value::as_str).map(str::to_string)
                    }
                    Value::String(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn span_seqs(spans: Option<&Value>) -> Vec<u64> {
    spans
        .and_then(Value::as_array)
        .map(|outer| {
            outer
                .iter()
                .filter_map(|span| match span {
                    Value::Object(fields) => fields.get("seq").and_then(Value::as_u64),
                    other => other.as_u64(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn text(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
}

fn whole_number(payload: &Map<String, Value>, key: &str) -> Option<u64> {
    payload.get(key).and_then(Value::as_u64)
}

fn list(payload: &Map<String, Value>, key: &str) -> Option<String> {
    let items: Vec<String> = payload
        .get(key)?
        .as_array()?
        .iter()
        .map(|item| match item {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect();
    (!items.is_empty()).then(|| items.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(seq: u64, kind: &str, payload: Value) -> Event {
        Event::new(
            seq,
            crate::events::clock::iso8601(21_204_000),
            "s_run",
            kind,
            payload.as_object().cloned().unwrap(),
        )
    }

    fn explained(events: &[Event], seq: u64) -> Explanation {
        why(events, seq).expect("an explanation")
    }

    #[test]
    fn a_permission_prompt_names_the_class_the_layer_and_the_answer() {
        let events = vec![
            event(
                0,
                "perm_request",
                json!({"tool": "Bash", "call_id": "c1", "action_class": "write",
                       "classifier_layer": "3", "args_summary": "rm -rf build",
                       "sandbox": {"scope": "project", "plugin": null}}),
            ),
            event(
                1,
                "perm_grant",
                json!({"call_id": "c1", "decision": "granted", "operator": "operator"}),
            ),
        ];
        let out = explained(&events, 0);
        assert_eq!(out.subject, "`Bash` asked for permission");
        let said = out.because.join(" | ");
        assert!(said.contains("classified as `write`"), "{said}");
        assert!(said.contains("layer `3`"), "{said}");
        assert!(said.contains("sandbox scope was `project`"), "{said}");
        assert!(said.contains("rm -rf build"), "{said}");
        assert!(said.contains("`granted`"), "{said}");
        assert_eq!(out.points_at, vec![1]);
        assert!(
            out.rule
                .as_deref()
                .is_some_and(|rule| rule.contains("session")),
            "{:?}",
            out.rule
        );
    }

    #[test]
    fn a_denied_permission_is_never_offered_a_way_to_grant_it() {
        let events = vec![
            event(
                0,
                "perm_request",
                json!({"tool": "Bash", "call_id": "c1", "action_class": "write",
                       "classifier_layer": 1, "args_summary": "x"}),
            ),
            event(
                1,
                "perm_grant",
                json!({"call_id": "c1", "decision": "denied", "operator": "operator"}),
            ),
        ];
        for seq in [0, 1] {
            let out = explained(&events, seq);
            let whole = format!("{} {} {:?}", out.subject, out.because.join(" "), out.rule);
            for offer in ["grant it now", "allow this", "click", "press", "retry with"] {
                assert!(
                    !whole.to_lowercase().contains(offer),
                    "a refusal offered a way out of itself: {whole}"
                );
            }
        }
    }

    #[test]
    fn a_grant_points_back_at_the_request_it_answered() {
        let events = vec![
            event(
                0,
                "perm_request",
                json!({"tool": "Write", "call_id": "c9", "action_class": "write",
                       "classifier_layer": 1, "args_summary": "x"}),
            ),
            event(
                4,
                "perm_grant",
                json!({"call_id": "c9", "decision": "granted_session", "operator": "operator"}),
            ),
        ];
        let out = explained(&events, 4);
        assert_eq!(out.points_at, vec![0]);
        assert!(out.because.join(" ").contains("`Write`"));
    }

    #[test]
    fn pruning_states_the_rule_as_a_rule_and_not_as_a_prediction() {
        let events = vec![event(
            7,
            "context_pruned",
            json!({"pruned_spans": [{"seq": 2, "tool": "Read", "bytes": 800},
                                    {"seq": 4, "tool": "Grep", "bytes": 90}],
                   "tokens_freed": 900}),
        )];
        let out = explained(&events, 7);
        assert_eq!(
            out.points_at,
            vec![2, 4],
            "the pruned spans are objects carrying a seq, not pairs"
        );
        assert!(out.because.join(" ").contains("900 tokens"));
        let rule = out.rule.expect("a rule");
        assert!(rule.contains("threshold"), "{rule}");
        assert!(
            rule.contains("Pinning keeps content in the window"),
            "{rule}"
        );
        for guess in ["would have", "might", "probably", "likely", "if you had"] {
            assert!(
                !rule.to_lowercase().contains(guess),
                "the rule predicts rather than states: {rule}"
            );
        }
    }

    #[test]
    fn forced_pruning_says_it_was_forced() {
        let events = vec![event(
            7,
            "context_pruned",
            json!({"pruned_spans": [], "tokens_freed": 10, "forced": true}),
        )];
        assert!(
            explained(&events, 7).because.join(" ").contains("forced"),
            "a forced prune read like an ordinary one"
        );
    }

    #[test]
    fn a_skill_that_loaded_itself_names_the_path_the_event_and_what_else_matched() {
        let events = vec![event(
            5,
            "skill_auto_loaded",
            json!({"skill": "review", "trigger_path": "src/**.rs", "trigger_event_seq": 3,
                   "slot_tokens": 800, "notice": "loaded", "also_matched": ["lint"]}),
        )];
        let out = explained(&events, 5);
        assert_eq!(out.points_at, vec![3]);
        let said = out.because.join(" | ");
        assert!(said.contains("src/**.rs"), "{said}");
        assert!(said.contains("800 tokens"), "{said}");
        assert!(said.contains("lint"), "{said}");
        assert!(out.rule.is_some());
    }

    #[test]
    fn a_stub_says_what_it_stood_for_and_whether_it_still_stands() {
        let events = vec![event(
            9,
            "stub_retrieved",
            json!({"retrieved_seq": 4, "verdict": "superseded", "storage": "inline",
                   "superseding_write_seq": 6}),
        )];
        let out = explained(&events, 9);
        assert_eq!(out.points_at, vec![4, 6]);
        assert!(out.because.join(" ").contains("superseded"));
    }

    #[test]
    fn a_message_stubbed_on_the_way_in_names_the_threshold_that_held_it_back() {
        let events = vec![event(
            1,
            "user_msg",
            json!({"content": "", "storage": "inline", "stubbed_at_ingestion": true,
                   "ingestion_threshold_bytes": 4096, "ingestion_threshold_tokens": 1024}),
        )];
        let out = explained(&events, 1);
        assert!(out.because.join(" ").contains("4096"));
        let rule = out.rule.expect("a rule");
        assert!(rule.contains("Raising the threshold"), "{rule}");
    }

    #[test]
    fn a_message_that_entered_whole_says_nothing_was_held_back() {
        let events = vec![event(
            1,
            "user_msg",
            json!({"content": "short", "storage": "inline"}),
        )];
        let out = explained(&events, 1);
        assert_eq!(out.subject, "nothing was held back");
        assert!(out.rule.is_none());
    }

    #[test]
    fn a_model_turn_is_refused_because_it_records_what_the_model_produced() {
        let events = vec![event(
            2,
            "model_turn",
            json!({"turn": 1, "finish_reason": "stop", "tokens_in": 1, "tokens_out": 1,
                   "latency_ms": 1, "storage": "inline"}),
        )];
        let refusal = why(&events, 2).expect_err("a model turn was explained");
        assert_eq!(
            refusal,
            Refusal::RecordsTheModel {
                seq: 2,
                event_type: "model_turn".to_string()
            }
        );
        assert!(
            refusal.message().contains("runtime's decisions only"),
            "{}",
            refusal.message()
        );
        assert!(!explainable("model_turn"));
        assert!(!explainable("tool_call"));
        assert!(!explainable("session_start"));

        let plain = why(
            &[event(3, "session_end", json!({"final_state": "completed"}))],
            3,
        )
        .expect_err("a session end was explained");
        assert_eq!(
            plain,
            Refusal::NotExplainable {
                seq: 3,
                event_type: "session_end".to_string()
            }
        );
        assert!(
            !plain.message().contains("the model produced"),
            "an event that has nothing to do with the model was blamed on it: {}",
            plain.message()
        );
    }

    #[test]
    fn an_event_that_is_not_in_the_log_is_named_rather_than_guessed_at() {
        let refusal = why(&[], 404).expect_err("an absent event was explained");
        assert_eq!(refusal, Refusal::NoSuchEvent { seq: 404 });
        assert!(refusal.message().contains("404"));
    }

    #[test]
    fn every_explainable_type_produces_a_subject_and_no_panic() {
        let payloads: &[(&str, Value)] = &[
            ("perm_request", json!({"tool": "Bash", "call_id": "c"})),
            ("perm_grant", json!({"call_id": "c", "decision": "once"})),
            ("grant_revoked", json!({"grant_id": "g", "tool": "Bash"})),
            ("skill_auto_loaded", json!({"skill": "s"})),
            ("skill_loaded", json!({"skill": "s"})),
            ("skill_invoked", json!({"skill": "s"})),
            ("mode_change", json!({"action": "enter", "mode": "m"})),
            ("gate_change", json!({"from_gate": "a", "to_gate": "b"})),
            ("mode_conflict_prompt", json!({"target_mode": "a"})),
            ("mode_resolution", json!({"field": "f", "chosen_mode": "m"})),
            ("lock_engaged", json!({"gate": "g"})),
            ("lock_released", json!({"gate": "g"})),
            ("unlock_override", json!({"gate": "g"})),
            ("context_pruned", json!({})),
            ("context_compacted", json!({})),
            ("stub_retrieved", json!({})),
            ("pin", json!({"pinned_seq": 1})),
            ("unpin", json!({"unpinned_seq": 1})),
            (
                "model_fallback",
                json!({"from_model": "a", "to_model": "b"}),
            ),
            ("model_chain_exhausted", json!({})),
            ("tool_budget_exceeded", json!({"tool": "Bash"})),
            ("resource_limit_hit", json!({"limit_type": "memory"})),
            ("hook_fired", json!({"hook": "h"})),
            ("fragment_fired", json!({})),
            ("catastrophic_override", json!({"command": "c"})),
            ("user_msg", json!({})),
            ("tool_result", json!({})),
        ];
        let named: std::collections::BTreeSet<&str> =
            payloads.iter().map(|(kind, _)| *kind).collect();
        for kind in &named {
            assert!(explainable(kind), "{kind} is not in the explainable set");
        }
        for (kind, payload) in payloads {
            let events = vec![event(1, kind, payload.clone())];
            let out = explained(&events, 1);
            assert!(!out.subject.is_empty(), "{kind} produced no subject");
            assert_eq!(out.event_type, *kind);
            let document = out.to_json();
            assert_eq!(document["seq"], 1);
            assert!(document["subject"].as_str().is_some_and(|s| !s.is_empty()));
        }
    }

    #[test]
    fn every_type_this_explains_is_a_real_event_type_with_an_arm_of_its_own() {
        let declared: std::collections::BTreeSet<&str> = crate::events::schema::EVENT_TYPES
            .iter()
            .map(|schema| schema.name)
            .collect();
        for kind in EXPLAINED {
            assert!(
                declared.contains(kind),
                "`{kind}` is explained and is not an event type the log carries"
            );
            assert!(explainable(kind), "`{kind}` is listed and not explainable");
            let events = vec![event(1, kind, json!({}))];
            let out = explained(&events, 1);
            assert_ne!(
                out.subject,
                format!("a `{kind}` was recorded"),
                "`{kind}` reaches the fallback rather than an arm of its own"
            );
        }
        for schema in crate::events::schema::EVENT_TYPES {
            if EXPLAINED.contains(&schema.name) {
                continue;
            }
            let events = vec![event(1, schema.name, json!({}))];
            let out = explain(&events, &events[0]);
            assert_eq!(
                out.subject,
                format!("a `{}` was recorded", schema.name),
                "`{}` has an arm and is not in the declared set, so it can never be \
                 reached through `why`",
                schema.name
            );
            assert!(
                out.rule.is_none(),
                "`{}` carries a rule it can never show",
                schema.name
            );
        }
        assert_eq!(EXPLAINED.len(), 27);
    }

    #[test]
    fn a_field_written_as_a_list_of_objects_is_read_by_its_member_and_not_dumped() {
        let events = vec![
            event(
                1,
                "model_chain_exhausted",
                json!({"primary_model": "a/b",
                       "attempted": [{"model": "a/b", "reason": "http", "http_status": 429},
                                     {"model": "c/d", "reason": "timeout"}],
                       "last_error": "no answer"}),
            ),
            event(
                2,
                "mode_conflict_prompt",
                json!({"target_mode": "rebel", "conflicting_mode": "sentinel",
                       "overlapping_fields": [{"field": "egress", "target_value": "deny",
                                               "active_value": "allow"}]}),
            ),
            event(
                3,
                "resource_limit_hit",
                json!({"limit_type": "memory", "limit_value": "512MB",
                       "current_value": "530MB", "action_taken": "tool_killed"}),
            ),
        ];
        let chain = explained(&events, 1).because.join(" | ");
        assert!(chain.contains("`a/b`, `c/d`"), "{chain}");
        assert!(
            !chain.contains("http_status"),
            "raw JSON reached the copy: {chain}"
        );

        let conflict = explained(&events, 2).because.join(" | ");
        assert!(conflict.contains("they both set `egress`"), "{conflict}");
        assert!(
            !conflict.contains("target_value"),
            "raw JSON reached the copy: {conflict}"
        );

        let limit = explained(&events, 3).because.join(" | ");
        assert!(limit.contains("`512MB`"), "{limit}");
        assert!(limit.contains("`530MB`"), "{limit}");
        assert!(limit.contains("`tool_killed`"), "{limit}");
    }

    #[test]
    fn a_bypassed_override_attributes_no_consent_and_a_prompted_one_does() {
        let described = |route: &str, response: Option<&str>| {
            let mut payload = json!({"command": "rm -rf /", "pattern_matched": "recursive root"})
                .as_object()
                .cloned()
                .unwrap();
            payload.insert(crate::sandbox::catastrophic::ROUTE.into(), json!(route));
            if let Some(answer) = response {
                payload.insert(
                    crate::sandbox::catastrophic::OPERATOR_RESPONSE.into(),
                    json!(answer),
                );
            }
            let events = vec![event(1, "catastrophic_override", Value::Object(payload))];
            let out = explained(&events, 1);
            format!("{} {}", out.subject, out.because.join(" "))
        };

        let bypassed = described("rebel_bypass", None);
        assert!(
            !bypassed.contains("stopped before it ran"),
            "an override that ran was described as stopped: {bypassed}"
        );
        assert!(
            bypassed.contains("nobody was asked"),
            "a route that prompts nobody did not say so: {bypassed}"
        );
        assert!(
            !bypassed.contains("the operator typed"),
            "consent was attributed on a path that asks nobody: {bypassed}"
        );

        let prompted = described("type_back", Some("yes"));
        assert!(
            prompted.contains("the operator typed the confirmation phrase"),
            "a confirmed type-back was not described as one: {prompted}"
        );
        assert!(
            !prompted.contains("nobody was asked"),
            "a prompted command was described as unprompted: {prompted}"
        );

        let refused = described("type_back", Some("no"));
        assert!(
            refused.contains("did not type the confirmation phrase"),
            "a refused type-back was not described as one: {refused}"
        );

        let mut older = json!({"command": "rm -rf /", "pattern_matched": "recursive root"})
            .as_object()
            .cloned()
            .unwrap();
        older.insert(
            crate::sandbox::catastrophic::OPERATOR_RESPONSE.into(),
            json!("yes"),
        );
        let events = vec![event(1, "catastrophic_override", Value::Object(older))];
        let out = explained(&events, 1);
        let whole = format!("{} {}", out.subject, out.because.join(" "));
        assert!(
            whole.contains("the recorded response was `yes`"),
            "a record that carries an answer but no route lost it: {whole}"
        );
        assert!(
            whole.contains("does not say whether anybody was asked"),
            "an unattributable answer was reported as if it were attributable: {whole}"
        );

        let unknown = described("sideways", Some("yes"));
        assert!(
            unknown.contains("not one this build understands"),
            "a route this build cannot read was not reported as unreadable: {unknown}"
        );
        assert!(
            !unknown.contains("does not say whether anybody was asked"),
            "a record that DOES name its route was described as if it did not: {unknown}"
        );
        let bare_unknown = described("sideways", None);
        assert!(
            bare_unknown.contains("not one this build understands"),
            "an unreadable route with no answer produced no hint at all: {bare_unknown}"
        );

        let illegible = described("type_back", Some("maybe"));
        assert!(
            illegible.contains("not an answer this build understands"),
            "an answer this build cannot read was reported as if it were read: {illegible}"
        );
        let silent = described("type_back", None);
        assert!(
            silent.contains("does not say what the operator answered"),
            "a prompted record with no answer said nothing about the answer: {silent}"
        );
        assert_ne!(
            illegible, silent,
            "an unreadable answer and no answer at all read identically"
        );
    }

    #[test]
    fn a_pair_is_found_by_sequence_number_and_not_by_position_in_the_file() {
        let events = vec![
            event(
                4,
                "perm_grant",
                json!({"call_id": "c1", "decision": "granted", "operator": "operator"}),
            ),
            event(
                0,
                "perm_request",
                json!({"tool": "Bash", "call_id": "c1", "action_class": "write",
                       "classifier_layer": "1", "args_summary": "x"}),
            ),
            event(
                9,
                "perm_grant",
                json!({"call_id": "c1", "decision": "denied", "operator": "operator"}),
            ),
        ];
        assert_eq!(
            explained(&events, 0).points_at,
            vec![4],
            "the first answer after the request was not the one taken"
        );
        assert_eq!(explained(&events, 9).points_at, vec![0]);
    }

    #[test]
    fn a_rule_states_a_rule_and_never_tells_the_operator_what_to_do() {
        for kind in EXPLAINED {
            let events = vec![event(1, kind, json!({}))];
            let Some(rule) = explained(&events, 1).rule else {
                continue;
            };
            for imperative in [
                "you should",
                "you can",
                "try ",
                "click",
                "press",
                "just ",
                "simply ",
                "re-run",
                "rerun",
                "grant it",
                "allow it",
                "turn off",
                "disable the",
            ] {
                assert!(
                    !rule.to_lowercase().contains(imperative),
                    "the rule for `{kind}` instructs rather than states: {rule}"
                );
            }
            assert!(
                rule.ends_with('.'),
                "the rule for `{kind}` is not a sentence: {rule}"
            );
        }
    }

    #[test]
    fn no_explanation_is_written_by_a_model() {
        let source = include_str!("why.rs");
        let shipping = crate::reachability::strip_test_blocks(source);
        for reached in [
            "gateway::",
            "provider.chat",
            "summary_model\": ",
            "complete(",
        ] {
            assert!(
                !shipping.contains(reached),
                "the explanation reached a model to write itself: {reached}"
            );
        }
        assert!(
            !shipping.contains("async"),
            "the explanation does anything a model call would need"
        );
    }

    #[test]
    fn an_explanation_carries_only_what_the_runtime_decided() {
        let source = include_str!("why.rs");
        let shipping = crate::reachability::strip_test_blocks(source);
        for chosen in ["the model chose", "the model decided", "the agent wanted"] {
            assert!(
                !shipping.contains(chosen),
                "the explanation claims to know why the model chose something: {chosen}"
            );
        }
    }
}
