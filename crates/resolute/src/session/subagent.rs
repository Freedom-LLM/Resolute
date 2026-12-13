use crate::events::{Event, LicenseClass};
use serde_json::{Map, Value};

pub const DEFAULT_MAX_CONCURRENT_CHILDREN: u32 = 5;
pub const NESTING_WARN_DEPTH: u32 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnParams {
    pub goal: String,
    pub model: Option<String>,
    pub context: Option<String>,
    pub mode: Option<String>,
    pub gate: Option<String>,
    pub max_turns: Option<u32>,
    pub timeout_sec: Option<u32>,
    pub wait: bool,
}

impl SpawnParams {
    pub fn new(goal: impl Into<String>) -> SpawnParams {
        SpawnParams {
            goal: goal.into(),
            model: None,
            context: None,
            mode: None,
            gate: None,
            max_turns: None,
            timeout_sec: None,
            wait: true,
        }
    }

    pub fn validate(&self) -> Result<(), SpawnError> {
        if self.goal.trim().is_empty() {
            return Err(SpawnError::MissingGoal);
        }
        if self.gate.is_some() && self.mode.is_none() {
            return Err(SpawnError::GateWithoutMode);
        }
        Ok(())
    }

    pub fn modeless(&self) -> bool {
        self.mode.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpawnError {
    MissingGoal,
    GateWithoutMode,
    TooManyChildren { limit: u32 },
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnError::MissingGoal => write!(f, "Spawn requires a goal."),
            SpawnError::GateWithoutMode => write!(
                f,
                "Spawn was given a gate but no mode. A gate only means something \
                 inside a mode; declare the mode too, or drop the gate."
            ),
            SpawnError::TooManyChildren { limit } => write!(
                f,
                "Max concurrent children ({limit}) reached. Wait for a child to \
                 complete; the limit is `max_concurrent_children` in the operator's configuration. The manual explains this under \"When a session or worker cannot start\"."
            ),
        }
    }
}

impl std::error::Error for SpawnError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnSource {
    SpawnTool,
    SkillSpawn,
}

impl SpawnSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SpawnSource::SpawnTool => "spawn_tool",
            SpawnSource::SkillSpawn => "skill_spawn",
        }
    }

    pub fn parse(raw: &str) -> Option<SpawnSource> {
        match raw {
            "spawn_tool" => Some(SpawnSource::SpawnTool),
            "skill_spawn" => Some(SpawnSource::SkillSpawn),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inheritance {
    pub permissions: Vec<String>,
    pub memory_partition: String,
    pub mode: Option<String>,
    pub gate: Option<String>,
    pub model_id: String,
    pub license_class: LicenseClass,
}

impl Inheritance {
    pub fn resolve(
        parent_permissions: &[String],
        memory_partition: &str,
        params: &SpawnParams,
        model_id: &str,
        license_class: LicenseClass,
    ) -> Inheritance {
        Inheritance {
            permissions: parent_permissions.to_vec(),
            memory_partition: memory_partition.to_string(),
            mode: params.mode.clone(),
            gate: params.gate.clone(),
            model_id: model_id.to_string(),
            license_class,
        }
    }
}

pub fn a_gate_the_child_cannot_start_at(
    layout: &crate::storage::Layout,
    params: &SpawnParams,
) -> Option<String> {
    let gate = params.gate.as_ref()?;
    let installed = crate::context::load::modes(layout);
    let mut gates = crate::modes::gates::GateState::for_modes(&installed, params.mode.as_slice());
    if gates.start_at(gate) {
        return None;
    }
    Some(format!(
        "Spawn asked to start at gate `{gate}`, which mode `{}` does not declare. Its gates \
         are {}. No child was started.",
        params.mode.as_deref().unwrap_or("none"),
        match gates.declared_gates() {
            declared if declared.is_empty() => "none".to_string(),
            declared => declared.join(", "),
        }
    ))
}

pub fn admit_child(live_children: u32, limit: u32) -> Result<(), SpawnError> {
    if live_children >= limit {
        return Err(SpawnError::TooManyChildren { limit });
    }
    Ok(())
}

pub fn concurrency_limit(config: &crate::config::Config) -> u32 {
    config
        .get("max_concurrent_children")
        .and_then(|entry| entry.node.as_integer())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_CHILDREN)
}

pub fn nesting_refusal(parent_depth: u32) -> Option<String> {
    (parent_depth >= NESTING_WARN_DEPTH).then(|| {
        format!(
            "it would sit at nesting depth {}, and sub-agents nest at most \
             {NESTING_WARN_DEPTH} deep. Flatten the task: have this session do the work, or \
             hand it to a sub-agent nearer the top. The manual explains this under \"When a session or worker cannot start\".",
            parent_depth + 1
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    MaxTurnsExceeded,
    Timeout,
    ModelChainExhausted,
    FatalError,
    Killed,
}

impl FailureReason {
    pub fn as_str(self) -> &'static str {
        match self {
            FailureReason::MaxTurnsExceeded => "max_turns_exceeded",
            FailureReason::Timeout => "timeout",
            FailureReason::ModelChainExhausted => "model_chain_exhausted",
            FailureReason::FatalError => "fatal_error",
            FailureReason::Killed => "killed",
        }
    }

    pub fn recorded_as(self) -> crate::session::state::Reason {
        match self {
            FailureReason::MaxTurnsExceeded | FailureReason::Timeout => {
                crate::session::state::Reason::ResourceLimit
            }
            FailureReason::Killed => crate::session::state::Reason::OperatorKill,
            FailureReason::ModelChainExhausted | FailureReason::FatalError => {
                crate::session::state::Reason::Error
            }
        }
    }

    pub fn parse(raw: &str) -> Option<FailureReason> {
        const ALL: [FailureReason; 5] = [
            FailureReason::MaxTurnsExceeded,
            FailureReason::Timeout,
            FailureReason::ModelChainExhausted,
            FailureReason::FatalError,
            FailureReason::Killed,
        ];
        ALL.into_iter().find(|r| r.as_str() == raw)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub child_session: String,
    pub outcome: Outcome,
    pub text: Option<String>,
    pub unrecorded: Vec<String>,
    pub operator_notices: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed(FailureReason),
    Detached,
}

pub fn detached_child_notice(child: &str) -> String {
    format!("Child session {child} is detached. Resume it with `resolute resume {child}` or wait.")
}

impl Report {
    pub fn completed(child_session: impl Into<String>, text: impl Into<String>) -> Report {
        Report {
            child_session: child_session.into(),
            outcome: Outcome::Completed,
            text: Some(text.into()),
            unrecorded: Vec::new(),
            operator_notices: Vec::new(),
        }
    }

    pub fn failed(
        child_session: impl Into<String>,
        reason: FailureReason,
        partial: Option<String>,
    ) -> Report {
        Report {
            child_session: child_session.into(),
            outcome: Outcome::Failed(reason),
            text: partial,
            unrecorded: Vec::new(),
            operator_notices: Vec::new(),
        }
    }

    pub fn detached(child_session: impl Into<String>) -> Report {
        let child_session = child_session.into();
        Report {
            text: Some(detached_child_notice(&child_session)),
            child_session,
            outcome: Outcome::Detached,
            unrecorded: Vec::new(),
            operator_notices: Vec::new(),
        }
    }

    pub fn status_word(&self) -> &'static str {
        match self.outcome {
            Outcome::Completed => "completed",
            Outcome::Failed(_) => "failed",
            Outcome::Detached => "detached",
        }
    }

    pub fn succeeded(&self) -> bool {
        matches!(self.outcome, Outcome::Completed)
    }

    pub fn to_result_payload(&self) -> Map<String, Value> {
        let mut result = Map::new();
        result.insert(
            "child_session".into(),
            Value::from(self.child_session.clone()),
        );
        if let Some(text) = &self.text {
            result.insert("report".into(), Value::from(text.clone()));
        }
        if let Outcome::Failed(reason) = self.outcome {
            result.insert("failure_reason".into(), Value::from(reason.as_str()));
        }
        if !self.operator_notices.is_empty() {
            result.insert("operator_notices".into(), Value::from(self.operator_notices.clone()));
        }
        if !self.unrecorded.is_empty() {
            result.insert("unrecorded".into(), Value::from(self.unrecorded.clone()));
        }
        result
    }

    pub fn noting(mut self, unrecorded: Vec<String>) -> Report {
        self.unrecorded.extend(unrecorded);
        self
    }
}

pub fn detached_result_payload(
    delivered: &crate::session::detached::Delivered,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("call_id".into(), Value::from(delivered.call_id.clone()));
    payload.insert("tool".into(), Value::from("Spawn"));
    payload.insert("success".into(), Value::from(delivered.success));
    payload.insert("result".into(), Value::Object(delivered.result.clone()));
    if !delivered.success {
        let reason = delivered
            .result
            .get("failure_reason")
            .and_then(Value::as_str)
            .unwrap_or("fatal_error");
        payload.insert("error".into(), Value::from(reason));
    }
    payload.insert("duration_ms".into(), Value::from(0));
    payload.insert("storage".into(), Value::from("inline"));
    payload
}

pub fn spawn_event(
    seq: u64,
    ts: &str,
    parent_session: &str,
    child_session: &str,
    params: &SpawnParams,
    inheritance: &Inheritance,
    source: SpawnSource,
) -> Event {
    let mut payload = Map::new();
    payload.insert("child_session".into(), Value::from(child_session));
    payload.insert("parent_session".into(), Value::from(parent_session));
    payload.insert("goal".into(), Value::from(params.goal.clone()));
    if let Some(context) = &params.context {
        payload.insert("context".into(), Value::from(context.clone()));
    }
    if let Some(mode) = &inheritance.mode {
        payload.insert("inherited_mode".into(), Value::from(mode.clone()));
    }
    payload.insert(
        "inherited_permissions".into(),
        Value::Array(
            inheritance
                .permissions
                .iter()
                .map(|p| Value::from(p.clone()))
                .collect(),
        ),
    );
    if let Some(turns) = params.max_turns {
        payload.insert("max_turns".into(), Value::from(turns));
    }
    if let Some(secs) = params.timeout_sec {
        payload.insert("timeout_sec".into(), Value::from(secs));
    }
    payload.insert("spawn_source".into(), Value::from(source.as_str()));

    Event::new(seq, ts, parent_session, "subagent_spawn", payload)
}

pub fn child_session_start_payload(
    project_path: &str,
    model_id: &str,
    parent_session: &str,
    params: &SpawnParams,
    config_snapshot: Map<String, Value>,
    pid: u32,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("project_path".into(), Value::from(project_path));
    payload.insert("model_id".into(), Value::from(model_id));
    if let Some(mode) = &params.mode {
        payload.insert("mode".into(), Value::from(mode.clone()));
    }
    payload.insert("parent_session".into(), Value::from(parent_session));
    payload.insert("config_snapshot".into(), Value::Object(config_snapshot));
    payload.insert("pid".into(), Value::from(pid));
    payload.insert("chained".into(), Value::Bool(true));
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::validate;

    fn params() -> SpawnParams {
        SpawnParams::new("Review auth.py for security issues")
    }

    fn inheritance(params: &SpawnParams) -> Inheritance {
        Inheritance::resolve(
            &["Read".to_string(), "Grep".to_string()],
            "project-alpha",
            params,
            "z-ai/glm-5.2",
            LicenseClass::Proprietary,
        )
    }

    #[test]
    fn spawn_defaults_match_the_declared_table() {
        let p = params();
        assert_eq!(p.max_turns, None, "a child has no turn limit it was not given");
        assert_eq!(p.timeout_sec, None, "a child has no time limit it was not given");
        assert!(p.wait, "blocking is the default");
        assert_eq!(p.mode, None);
        assert_eq!(p.gate, None);
        assert_eq!(p.context, None);
    }

    #[test]
    fn a_child_starts_cold_with_no_mode_or_gate() {
        let inherited = inheritance(&params());
        assert_eq!(inherited.mode, None);
        assert_eq!(inherited.gate, None);
    }

    #[test]
    fn a_declared_mode_is_used_rather_than_the_parents() {
        let mut p = params();
        p.mode = Some("delta".into());
        p.gate = Some("INTEL".into());
        let inherited = inheritance(&p);
        assert_eq!(inherited.mode.as_deref(), Some("delta"));
        assert_eq!(inherited.gate.as_deref(), Some("INTEL"));
    }

    #[test]
    fn permissions_and_the_memory_partition_are_inherited() {
        let inherited = inheritance(&params());
        assert_eq!(inherited.permissions, vec!["Read", "Grep"]);
        assert_eq!(inherited.memory_partition, "project-alpha");
    }

    #[test]
    fn a_goal_is_required() {
        let mut p = params();
        p.goal = "   ".into();
        assert_eq!(p.validate(), Err(SpawnError::MissingGoal));
    }

    #[test]
    fn a_gate_without_a_mode_is_refused() {
        let mut p = params();
        p.gate = Some("ATTACK".into());
        assert_eq!(p.validate(), Err(SpawnError::GateWithoutMode));
        assert!(
            p.validate()
                .unwrap_err()
                .to_string()
                .contains("declare the mode")
        );
    }

    #[test]
    fn a_modeless_spawn_validates() {
        assert_eq!(params().validate(), Ok(()));
    }

    #[test]
    fn the_concurrency_guard_admits_up_to_the_limit() {
        for live in 0..5 {
            assert_eq!(admit_child(live, 5), Ok(()));
        }
    }

    #[test]
    fn the_concurrency_guard_refuses_with_the_declared_sentence() {
        let err = admit_child(5, 5).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Max concurrent children (5) reached. Wait for a child to complete; the \
             limit is `max_concurrent_children` in the operator's configuration. The manual explains this under \"When a session or worker cannot start\"."
        );
    }

    #[test]
    fn the_concurrency_message_names_the_configured_limit_not_the_default() {
        let err = admit_child(12, 12).unwrap_err();
        assert!(err.to_string().contains("(12)"));
    }

    #[test]
    fn the_default_concurrency_limit_is_five() {
        assert_eq!(DEFAULT_MAX_CONCURRENT_CHILDREN, 5);
    }

    #[test]
    fn nesting_within_the_limit_is_not_refused() {
        for depth in 0..NESTING_WARN_DEPTH {
            assert_eq!(nesting_refusal(depth), None, "depth {depth}");
        }
    }

    #[test]
    fn nesting_past_the_limit_is_refused_naming_the_depth() {
        let said = nesting_refusal(NESTING_WARN_DEPTH).unwrap();
        assert!(said.contains("depth 11") && said.contains("at most 10"), "{said}");
        assert!(nesting_refusal(500).is_some());
    }

    #[test]
    fn every_failure_reason_round_trips() {
        for raw in [
            "max_turns_exceeded",
            "timeout",
            "model_chain_exhausted",
            "fatal_error",
            "killed",
        ] {
            assert_eq!(
                FailureReason::parse(raw).map(FailureReason::as_str),
                Some(raw)
            );
        }
        assert_eq!(FailureReason::parse("invented"), None);
    }

    #[test]
    fn a_failed_child_still_returns_its_partial_report() {
        let report = Report::failed(
            "s_child",
            FailureReason::MaxTurnsExceeded,
            Some("Found two issues before running out of turns".into()),
        );
        let result = report.to_result_payload();
        assert_eq!(result["failure_reason"], "max_turns_exceeded");
        assert!(result["report"].as_str().unwrap().contains("two issues"));
    }

    #[test]
    fn every_report_names_the_child_session_for_log_inspection() {
        for report in [
            Report::completed("s_child", "done"),
            Report::failed("s_child", FailureReason::FatalError, None),
        ] {
            assert_eq!(report.to_result_payload()["child_session"], "s_child");
        }
    }

    #[test]
    fn a_completed_report_carries_no_failure_reason() {
        let result = Report::completed("s_child", "All clear").to_result_payload();
        assert!(!result.contains_key("failure_reason"));
        assert_eq!(result["report"], "All clear");
    }

    #[test]
    fn the_spawn_event_belongs_to_the_parents_log() {
        let p = params();
        let event = spawn_event(
            3,
            &crate::events::clock::iso8601(1_000_000_000),
            "s_parent",
            "s_child",
            &p,
            &inheritance(&p),
            SpawnSource::SpawnTool,
        );
        assert_eq!(event.session, "s_parent");
        assert_eq!(event.payload["parent_session"], "s_parent");
        assert_eq!(event.payload["child_session"], "s_child");
    }

    #[test]
    fn the_spawn_event_validates_against_the_schema() {
        let p = params();
        let event = spawn_event(
            3,
            &crate::events::clock::iso8601(1_000_000_000),
            "s_parent",
            "s_child",
            &p,
            &inheritance(&p),
            SpawnSource::SpawnTool,
        );
        assert_eq!(validate(&event), Ok(()));
    }

    #[test]
    fn a_modeless_spawn_event_omits_the_mode_entirely() {
        let p = params();
        let event = spawn_event(
            3,
            "t",
            "s_parent",
            "s_child",
            &p,
            &inheritance(&p),
            SpawnSource::SpawnTool,
        );
        assert!(!event.payload.contains_key("inherited_mode"));
        assert!(!event.to_json().contains("null"));
    }

    #[test]
    fn both_spawn_sources_round_trip_and_are_recorded() {
        for source in [SpawnSource::SpawnTool, SpawnSource::SkillSpawn] {
            assert_eq!(SpawnSource::parse(source.as_str()), Some(source));
            let p = params();
            let event = spawn_event(3, "t", "s_parent", "s_child", &p, &inheritance(&p), source);
            assert_eq!(event.payload["spawn_source"], source.as_str());
        }
        assert_eq!(SpawnSource::parse("invented"), None);
    }

    #[test]
    fn the_spawn_event_records_the_inherited_permissions() {
        let p = params();
        let event = spawn_event(
            3,
            "t",
            "s_parent",
            "s_child",
            &p,
            &inheritance(&p),
            SpawnSource::SpawnTool,
        );
        let perms = event.payload["inherited_permissions"].as_array().unwrap();
        assert_eq!(perms.len(), 2);
    }

    #[test]
    fn the_child_session_start_carries_the_parent_pointer() {
        let p = params();
        let payload = child_session_start_payload(
            "/home/user/project",
            "z-ai/glm-5.2",
            "s_parent",
            &p,
            Map::new(),
            18234,
        );
        assert_eq!(payload["parent_session"], "s_parent");

        let event = Event::new(
            0,
            crate::events::clock::iso8601(1_000_000_000),
            "s_child",
            "session_start",
            payload,
        );
        assert_eq!(validate(&event), Ok(()));
    }

    #[test]
    fn a_modeless_child_session_start_omits_mode() {
        let p = params();
        let payload = child_session_start_payload("/p", "m", "s_parent", &p, Map::new(), 1);
        assert!(!payload.contains_key("mode"));
    }

    #[test]
    fn a_child_with_a_declared_mode_records_it_at_session_start() {
        let mut p = params();
        p.mode = Some("delta".into());
        let payload = child_session_start_payload("/p", "m", "s_parent", &p, Map::new(), 1);
        assert_eq!(payload["mode"], "delta");
    }
}
