pub mod allowlist;
pub mod bash;

use crate::events::{ActionClass, Event};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pruning {
    Aggressive,
    Longer,
    UntilSuperseded,
    PerMode,
}

impl ActionClass {
    pub fn precedence(self) -> u8 {
        match self {
            ActionClass::Evidence => 0,
            ActionClass::Verification => 1,
            ActionClass::Neutral => 2,
            ActionClass::Write => 3,
        }
    }

    pub fn prompts_by_default(self) -> bool {
        match self {
            ActionClass::Evidence | ActionClass::Verification => false,
            ActionClass::Write | ActionClass::Neutral => true,
        }
    }

    pub fn is_read_class(self) -> bool {
        matches!(self, ActionClass::Evidence | ActionClass::Verification)
    }

    pub fn pruning(self) -> Pruning {
        match self {
            ActionClass::Evidence => Pruning::Aggressive,
            ActionClass::Verification => Pruning::Longer,
            ActionClass::Write => Pruning::UntilSuperseded,
            ActionClass::Neutral => Pruning::PerMode,
        }
    }
}

pub fn worst_match_wins(classes: impl IntoIterator<Item = ActionClass>) -> Option<ActionClass> {
    classes.into_iter().max_by_key(|c| c.precedence())
}

pub trait WriteHistory {
    fn wrote_before(&self, path: &str, seq: u64) -> bool;

    fn wrote_anything_before(&self, seq: u64) -> bool;
}

pub struct LogHistory<'a> {
    events: &'a [Event],
    project: String,
}

impl<'a> LogHistory<'a> {
    fn class_of(&self, event: &Event) -> Option<ActionClass> {
        (event.event_type == "tool_call")
            .then(|| class_the_result_carries(self.events, event))
            .flatten()
            .or(event.context.action_class)
    }

    pub fn new(events: &'a [Event]) -> LogHistory<'a> {
        let project = events
            .iter()
            .find(|e| e.event_type == "session_start")
            .and_then(|e| e.payload.get("project_path"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        LogHistory { events, project }
    }
}

pub fn class_the_result_carries(events: &[Event], call: &Event) -> Option<ActionClass> {
    crate::events::result_of(events, call).and_then(|result| result.context.action_class)
}

pub fn paths_of(event: &Event) -> Vec<String> {
    let Some(tool) = event.payload.get("tool").and_then(|v| v.as_str()) else {
        return Vec::new();
    };
    let Some(args) = event.payload.get("args").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    if tool == "Bash" {
        let Some(command) = args.get("command").and_then(|v| v.as_str()) else {
            return Vec::new();
        };
        let mut named = crate::sandbox::classifier::literal_write_targets(command);
        named.extend(crate::sandbox::classifier::literal_path_operands(command));
        return named;
    }
    crate::tools::call::path_args(tool)
        .iter()
        .filter_map(|name| args.get(*name).and_then(|v| v.as_str()))
        .map(str::to_string)
        .collect()
}

impl WriteHistory for LogHistory<'_> {
    fn wrote_before(&self, path: &str, seq: u64) -> bool {
        let wanted = crate::context::staleness::project_relative(&self.project, path);
        self.events.iter().any(|event| {
            event.seq < seq
                && self.class_of(event) == Some(ActionClass::Write)
                && paths_of(event)
                    .iter()
                    .any(|p| crate::context::staleness::project_relative(&self.project, p) == wanted)
        })
    }

    fn wrote_anything_before(&self, seq: u64) -> bool {
        self.events
            .iter()
            .any(|event| event.seq < seq && self.class_of(event) == Some(ActionClass::Write))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Anchor {
    None,
    Path(String),
    Project,
}

pub fn positional(
    base: ActionClass,
    anchor: &Anchor,
    seq: u64,
    history: &dyn WriteHistory,
) -> ActionClass {
    if base != ActionClass::Evidence {
        return base;
    }
    let preceded = match anchor {
        Anchor::None => false,
        Anchor::Path(path) => history.wrote_before(path, seq),
        Anchor::Project => history.wrote_anything_before(seq),
    };
    if preceded {
        ActionClass::Verification
    } else {
        base
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub base: ActionClass,
    pub anchor: Anchor,
}

impl Element {
    pub fn new(base: ActionClass) -> Element {
        Element {
            base,
            anchor: Anchor::None,
        }
    }

    pub fn at(base: ActionClass, path: impl Into<String>) -> Element {
        Element {
            base,
            anchor: Anchor::Path(path.into()),
        }
    }
}

pub fn pathless_anchor(
    tool: &str,
    args: &serde_json::Map<String, serde_json::Value>,
    allowlist: &allowlist::Allowlist,
) -> Anchor {
    let is_test_runner = tool == "Bash"
        && args
            .get("command")
            .and_then(|v| v.as_str())
            .is_some_and(|command| allowlist.is_test_runner(command));
    if is_test_runner {
        Anchor::Project
    } else {
        Anchor::None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub seq: u64,
    pub tool: String,
    pub elements: Vec<Element>,
}

pub fn classify(call: &Call, history: &dyn WriteHistory) -> Option<ActionClass> {
    worst_match_wins(
        call.elements
            .iter()
            .map(|e| positional(e.base, &e.anchor, call.seq, history)),
    )
}

pub fn base_of_native(class: crate::tools::ToolClass) -> ActionClass {
    class.as_action_class()
}

pub fn base_of_command(class: crate::sandbox::classifier::Class) -> ActionClass {
    match class {
        crate::sandbox::classifier::Class::Evidence => ActionClass::Evidence,
        crate::sandbox::classifier::Class::Write => ActionClass::Write,
    }
}

pub fn freeze_onto(event: &mut Event, class: ActionClass) -> Result<(), AlreadyClassified> {
    if let Some(existing) = event.context.action_class {
        return Err(AlreadyClassified {
            seq: event.seq,
            existing,
            attempted: class,
        });
    }
    event.context.action_class = Some(class);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlreadyClassified {
    pub seq: u64,
    pub existing: ActionClass,
    pub attempted: ActionClass,
}

impl std::fmt::Display for AlreadyClassified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "event {} is already classified {} and cannot be reclassified {}. The log is \
             authoritative, not the classifier.",
            self.seq,
            self.existing.as_str(),
            self.attempted.as_str()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value, json};

    fn write_event(seq: u64, tool: &str, path: &str) -> Event {
        let mut payload = Map::new();
        payload.insert("tool".into(), json!(tool));
        payload.insert("call_id".into(), json!(format!("c{seq}")));
        payload.insert("args".into(), json!({"path": path, "content": "x"}));
        payload.insert("budget_remaining".into(), json!({"session": 1, "turn": 1}));
        let mut event = Event::new(seq, crate::events::clock::iso8601(1_000_000_000), "s1", "tool_call", payload);
        event.context.action_class = Some(ActionClass::Write);
        event
    }

    fn read_call(seq: u64, path: &str) -> Call {
        Call {
            seq,
            tool: "Read".into(),
            elements: vec![Element::at(ActionClass::Evidence, path)],
        }
    }

    struct NoWrites;
    impl WriteHistory for NoWrites {
        fn wrote_before(&self, _path: &str, _seq: u64) -> bool {
            false
        }
        fn wrote_anything_before(&self, _seq: u64) -> bool {
            false
        }
    }

    #[test]
    fn the_taxonomy_is_four_classes_and_each_parses_back_from_its_own_name() {
        let all = [
            ActionClass::Evidence,
            ActionClass::Verification,
            ActionClass::Write,
            ActionClass::Neutral,
        ];
        let names: Vec<&str> = all.iter().map(|c| c.as_str()).collect();
        assert_eq!(names, vec!["evidence", "verification", "write", "neutral"]);
        for class in all {
            assert_eq!(ActionClass::parse(class.as_str()), Some(class));
        }
    }

    #[test]
    fn only_the_read_classes_skip_the_prompt_by_default() {
        assert!(ActionClass::Write.prompts_by_default());
        assert!(ActionClass::Neutral.prompts_by_default());
        assert!(!ActionClass::Evidence.prompts_by_default());
        assert!(!ActionClass::Verification.prompts_by_default());
    }

    #[test]
    fn checking_your_own_work_never_costs_a_prompt() {
        assert_eq!(
            ActionClass::Evidence.prompts_by_default(),
            ActionClass::Verification.prompts_by_default()
        );
        assert!(ActionClass::Verification.is_read_class());
    }

    #[test]
    fn each_class_earns_its_own_pruning_schedule() {
        assert_eq!(ActionClass::Evidence.pruning(), Pruning::Aggressive);
        assert_eq!(ActionClass::Verification.pruning(), Pruning::Longer);
        assert_eq!(ActionClass::Write.pruning(), Pruning::UntilSuperseded);
        assert_eq!(ActionClass::Neutral.pruning(), Pruning::PerMode);
    }

    #[test]
    fn verification_survives_pruning_longer_than_evidence() {
        assert_ne!(
            ActionClass::Evidence.pruning(),
            ActionClass::Verification.pruning()
        );
    }

    #[test]
    fn the_precedence_is_write_neutral_verification_evidence() {
        assert!(ActionClass::Write.precedence() > ActionClass::Neutral.precedence());
        assert!(ActionClass::Neutral.precedence() > ActionClass::Verification.precedence());
        assert!(ActionClass::Verification.precedence() > ActionClass::Evidence.precedence());
    }

    #[test]
    fn the_agent_cannot_hide_a_write_inside_a_batch_of_reads() {
        let classes = [
            ActionClass::Evidence,
            ActionClass::Evidence,
            ActionClass::Write,
            ActionClass::Evidence,
        ];
        assert_eq!(worst_match_wins(classes), Some(ActionClass::Write));
    }

    #[test]
    fn neutral_wins_when_nothing_writes() {
        assert_eq!(
            worst_match_wins([
                ActionClass::Evidence,
                ActionClass::Neutral,
                ActionClass::Verification
            ]),
            Some(ActionClass::Neutral)
        );
    }

    #[test]
    fn evidence_only_stays_evidence() {
        assert_eq!(
            worst_match_wins([ActionClass::Evidence, ActionClass::Evidence]),
            Some(ActionClass::Evidence)
        );
    }

    #[test]
    fn nothing_analyzed_is_not_quietly_the_safest_class() {
        assert_eq!(worst_match_wins([]), None);
    }

    #[test]
    fn the_same_read_is_evidence_before_a_write_and_verification_after() {
        let log = vec![write_event(10, "Write", "src/auth.py")];
        let history = LogHistory::new(&log);

        assert_eq!(
            classify(&read_call(5, "src/auth.py"), &history),
            Some(ActionClass::Evidence)
        );
        assert_eq!(
            classify(&read_call(15, "src/auth.py"), &history),
            Some(ActionClass::Verification)
        );
    }

    #[test]
    fn the_classifier_looks_backward_never_forward() {
        let empty: Vec<Event> = Vec::new();
        let before = classify(&read_call(5, "src/auth.py"), &LogHistory::new(&empty));

        let log = vec![write_event(10, "Write", "src/auth.py")];
        let after = classify(&read_call(5, "src/auth.py"), &LogHistory::new(&log));

        assert_eq!(before, after);
        assert_eq!(after, Some(ActionClass::Evidence));
    }

    #[test]
    fn a_shell_read_of_a_file_the_session_wrote_is_verification_and_a_shell_write_counts_as_one() {
        let shell = |seq: u64, command: &str, class: ActionClass| {
            let mut payload = serde_json::Map::new();
            payload.insert("tool".into(), "Bash".into());
            payload.insert("args".into(), serde_json::json!({ "command": command }));
            let mut event = Event::new(seq, "2126-07-31T00:00:00Z", "s1", "tool_call", payload);
            event.context.action_class = Some(class);
            event
        };
        let wrote = vec![write_event(10, "Write", "src/auth.py")];
        let history = LogHistory::new(&wrote);
        assert!(history.wrote_before("./src/auth.py", 15), "one file named two ways was two files");
        let by_shell = vec![shell(10, "sed -i s/a/b/ src/auth.py", ActionClass::Write)];
        assert!(LogHistory::new(&by_shell).wrote_before("src/auth.py", 15), "a shell write was not in the history");
        let read_by_shell = vec![shell(10, "cat src/auth.py", ActionClass::Evidence)];
        assert!(!LogHistory::new(&read_by_shell).wrote_before("src/auth.py", 15), "a shell read counted as a write");
    }

    #[test]
    fn a_write_to_a_different_path_does_not_make_a_read_verification() {
        let log = vec![write_event(10, "Write", "src/other.rs")];
        assert_eq!(
            classify(&read_call(15, "src/auth.py"), &LogHistory::new(&log)),
            Some(ActionClass::Evidence)
        );
    }

    #[test]
    fn a_write_stays_a_write_however_much_preceded_it() {
        let log = vec![write_event(10, "Write", "src/auth.py")];
        let history = LogHistory::new(&log);
        for base in [
            ActionClass::Write,
            ActionClass::Neutral,
            ActionClass::Verification,
        ] {
            assert_eq!(
                positional(base, &Anchor::Path("src/auth.py".into()), 20, &history),
                base,
                "{base:?}"
            );
        }
    }

    #[test]
    fn a_read_of_nothing_in_particular_cannot_be_verification() {
        assert_eq!(
            positional(ActionClass::Evidence, &Anchor::None, 20, &NoWrites),
            ActionClass::Evidence
        );
    }

    #[test]
    fn a_read_class_event_in_the_log_is_not_a_write_for_this_purpose() {
        let mut log = vec![write_event(10, "Read", "src/auth.py")];
        log[0].context.action_class = Some(ActionClass::Evidence);
        assert_eq!(
            classify(&read_call(15, "src/auth.py"), &LogHistory::new(&log)),
            Some(ActionClass::Evidence)
        );
    }

    #[test]
    fn positional_adjustment_is_per_element_not_per_call() {
        let log = vec![write_event(10, "Write", "a.txt")];
        let history = LogHistory::new(&log);
        let call = Call {
            seq: 20,
            tool: "Bash".into(),
            elements: vec![
                Element::at(ActionClass::Evidence, "a.txt"),
                Element::at(ActionClass::Evidence, "b.txt"),
            ],
        };
        assert_eq!(classify(&call, &history), Some(ActionClass::Verification));
    }

    #[test]
    fn adjustment_happens_before_the_collapse() {
        let log = vec![write_event(10, "Write", "a.txt")];
        let history = LogHistory::new(&log);
        let elements = vec![
            Element::at(ActionClass::Evidence, "a.txt"),
            Element::at(ActionClass::Evidence, "b.txt"),
        ];
        let collapsed_first = worst_match_wins(elements.iter().map(|e| e.base));
        assert_eq!(
            collapsed_first,
            Some(ActionClass::Evidence),
            "the wrong order"
        );

        let call = Call {
            seq: 20,
            tool: "Bash".into(),
            elements,
        };
        assert_eq!(classify(&call, &history), Some(ActionClass::Verification));
    }

    #[test]
    fn a_native_tool_starts_from_its_own_declaration() {
        use crate::tools::ToolClass;
        assert_eq!(base_of_native(ToolClass::Evidence), ActionClass::Evidence);
        assert_eq!(base_of_native(ToolClass::Write), ActionClass::Write);
        assert_eq!(base_of_native(ToolClass::Neutral), ActionClass::Neutral);
    }

    #[test]
    fn no_tool_can_declare_itself_verification() {
        use crate::tools::ToolClass;
        for class in [ToolClass::Evidence, ToolClass::Write, ToolClass::Neutral] {
            assert_ne!(base_of_native(class), ActionClass::Verification);
        }
    }

    #[test]
    fn a_bash_command_starts_from_the_six_layer_verdict() {
        use crate::sandbox::classifier::Class;
        assert_eq!(base_of_command(Class::Evidence), ActionClass::Evidence);
        assert_eq!(base_of_command(Class::Write), ActionClass::Write);
    }

    #[test]
    fn a_native_write_tool_reaches_the_envelope_as_write() {
        let call = Call {
            seq: 3,
            tool: "Write".into(),
            elements: vec![Element::at(
                base_of_native(crate::tools::ToolClass::Write),
                "src/main.rs",
            )],
        };
        assert_eq!(classify(&call, &NoWrites), Some(ActionClass::Write));
    }

    #[test]
    fn classifying_touches_only_the_envelope() {
        let mut event = write_event(4, "Write", "src/main.rs");
        event.context.action_class = None;
        let payload_before = event.payload.clone();

        freeze_onto(&mut event, ActionClass::Write).expect("first classification");

        assert_eq!(event.payload, payload_before, "payload untouched");
        assert_eq!(event.context.action_class, Some(ActionClass::Write));
    }

    #[test]
    fn an_event_cannot_be_reclassified() {
        let mut event = write_event(4, "Write", "src/main.rs");
        assert_eq!(event.context.action_class, Some(ActionClass::Write));

        let err = freeze_onto(&mut event, ActionClass::Evidence).expect_err("refused");
        assert_eq!(err.existing, ActionClass::Write);
        assert_eq!(err.attempted, ActionClass::Evidence);
        assert_eq!(
            event.context.action_class,
            Some(ActionClass::Write),
            "the frozen class stands"
        );
        assert!(err.to_string().contains("authoritative"), "{err}");
    }

    #[test]
    fn the_same_log_prefix_always_produces_the_same_class() {
        let log = vec![
            write_event(2, "Write", "src/auth.py"),
            write_event(6, "Edit", "src/other.rs"),
        ];
        let call = read_call(9, "src/auth.py");
        let first = classify(&call, &LogHistory::new(&log));
        for _ in 0..5 {
            assert_eq!(classify(&call, &LogHistory::new(&log)), first);
        }
        assert_eq!(first, Some(ActionClass::Verification));
    }

    #[test]
    fn the_history_is_read_off_the_log_itself() {
        let log = vec![write_event(10, "Write", "src/auth.py")];
        let history = LogHistory::new(&log);
        assert!(history.wrote_before("src/auth.py", 11));
        assert!(!history.wrote_before("src/auth.py", 10), "strictly before");
        assert!(!history.wrote_before("src/elsewhere.py", 11));
    }

    #[test]
    fn a_path_is_read_from_the_event_the_way_the_tool_declared_it() {
        let mut event = write_event(1, "Convert", "ignored");
        event.payload.insert(
            "args".into(),
            json!({"source": "doc.md", "target_format": "html"}),
        );
        assert_eq!(paths_of(&event), vec!["doc.md".to_string()]);

        assert!(!paths_of(&event).contains(&"html".to_string()));
    }

    #[test]
    fn an_event_with_no_recognizable_path_contributes_nothing() {
        let mut event = write_event(1, "Write", "x");
        event.payload.remove("args");
        assert!(paths_of(&event).is_empty());

        event.payload.insert("args".into(), Value::Null);
        assert!(paths_of(&event).is_empty());
    }
}
