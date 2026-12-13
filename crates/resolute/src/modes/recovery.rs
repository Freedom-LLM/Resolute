use crate::events::ActionClass;

use super::gates::{MISS, SCOPE};

pub fn is_task_failure(class: ActionClass) -> bool {
    matches!(class, ActionClass::Write | ActionClass::Verification)
}

pub const RECOVERY_UNLOCKED: &str = "recovery_unlocked";
pub const RETRY_EXHAUSTED: &str = "retry_exhausted";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Clear,
    Locked,
    Unlocked,
    Exhausted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub path: Option<String>,
    stage: Stage,
    diagnosed: bool,
    evidence_since_diagnosis: bool,
    retried: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Engaged {
    pub roll_back_to: String,
    pub fragment: crate::context::fragments::Trigger,
    pub writes_locked: bool,
}

impl Recovery {
    pub fn new(path: Option<&str>) -> Recovery {
        Recovery {
            path: path.map(str::to_string),
            stage: Stage::Clear,
            diagnosed: false,
            evidence_since_diagnosis: false,
            retried: false,
        }
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn failed(&mut self) -> Option<Engaged> {
        match self.stage {
            Stage::Exhausted => None,
            Stage::Unlocked if self.retried => {
                self.stage = Stage::Exhausted;
                None
            }
            _ => {
                self.stage = Stage::Locked;
                self.diagnosed = false;
                self.evidence_since_diagnosis = false;
                Some(Engaged {
                    roll_back_to: SCOPE.to_string(),
                    fragment: crate::context::fragments::Trigger::FailureClassEvent,
                    writes_locked: true,
                })
            }
        }
    }

    pub fn saw_model_turn(&mut self, content: &str) {
        if self.stage == Stage::Locked && content.contains(MISS) {
            self.diagnosed = true;
            self.evidence_since_diagnosis = false;
        }
    }

    pub fn saw_tool_call(&mut self, class: ActionClass) {
        if self.stage == Stage::Locked
            && self.diagnosed
            && matches!(class, ActionClass::Evidence | ActionClass::Verification)
        {
            self.evidence_since_diagnosis = true;
            self.stage = Stage::Unlocked;
        }
        if self.stage == Stage::Unlocked && class == ActionClass::Write {
            self.retried = true;
        }
    }

    pub fn unlocked(&self) -> bool {
        self.diagnosed && self.evidence_since_diagnosis
    }

    fn could_be_about(&self, path: Option<&str>) -> bool {
        match (self.path.as_deref(), path) {
            (Some(held), Some(asked)) => held == asked,
            _ => true,
        }
    }

    fn refuses_a_write_to(&self, path: Option<&str>) -> bool {
        match self.stage {
            Stage::Locked => self.could_be_about(path),
            Stage::Exhausted => path.is_some() && self.path.as_deref() == path,
            Stage::Clear | Stage::Unlocked => false,
        }
    }

    fn recovering_what(&self) -> String {
        match &self.path {
            Some(path) => format!("`{path}`"),
            None => "an operation that named no file".to_string(),
        }
    }

    pub fn exhausted_guidance(&self) -> Option<String> {
        (self.stage == Stage::Exhausted).then(|| {
            format!(
                "Retry exhausted for {}. Report the failure to the operator, or take a \
                 fundamentally different approach - a different tool or a different file path \
                 is a new operation, not a retry.",
                self.recovering_what()
            )
        })
    }

    pub fn write_refusal(&self, path: Option<&str>) -> String {
        if let Some(guidance) = self.exhausted_guidance() {
            return guidance;
        }
        let held = match &self.path {
            Some(failed) => format!("Write-class actions are locked for `{failed}` after a failure"),
            None => "Write-class actions are locked after a failure that named no file".to_string(),
        };
        let this_call = match (path, &self.path) {
            (None, Some(_)) => ", and this call names no file, so it is held with it",
            _ => "",
        };
        format!(
            "{held}{this_call}. Diagnose with a MISS: statement, then gather evidence with one \
             read-class call, before retrying. The operator can release the lock with /unlock."
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CycleRecovery {
    paths: Vec<Recovery>,
    engaged: bool,
}

pub fn engaged_by(installed: &[super::package::ModePackage], active: &[String]) -> bool {
    active
        .iter()
        .filter_map(|name| installed.iter().find(|p| &p.name == name))
        .any(|p| p.policy.failure_recovery)
}

impl CycleRecovery {
    pub fn new() -> CycleRecovery {
        CycleRecovery {
            engaged: true,
            ..CycleRecovery::default()
        }
    }

    pub fn set_engaged(&mut self, engaged: bool) {
        self.engaged = engaged;
    }

    fn entry(&mut self, path: Option<&str>) -> &mut Recovery {
        if let Some(index) = self.paths.iter().position(|r| r.path.as_deref() == path) {
            return &mut self.paths[index];
        }
        self.paths.push(Recovery::new(path));
        self.paths.last_mut().expect("just pushed")
    }

    pub fn get(&self, path: Option<&str>) -> Option<&Recovery> {
        self.paths.iter().find(|r| r.path.as_deref() == path)
    }

    pub fn failed(&mut self, path: Option<&str>, class: ActionClass) -> Option<Engaged> {
        if !self.engaged || !is_task_failure(class) {
            return None;
        }
        self.entry(path).failed()
    }

    pub fn saw_model_turn(&mut self, content: &str) {
        for recovery in &mut self.paths {
            recovery.saw_model_turn(content);
        }
    }

    pub fn saw_tool_call(&mut self, path: Option<&str>, class: ActionClass) -> Vec<Option<String>> {
        let mut unlocked = Vec::new();
        let gathers_evidence = matches!(class, ActionClass::Evidence | ActionClass::Verification);
        for recovery in &mut self.paths {
            if gathers_evidence || recovery.could_be_about(path) {
                let before = recovery.stage;
                recovery.saw_tool_call(class);
                if before == Stage::Locked && recovery.stage == Stage::Unlocked {
                    unlocked.push(recovery.path.clone());
                }
            }
        }
        unlocked
    }

    pub fn write_refused_by(&self, path: Option<&str>) -> Option<&Recovery> {
        if !self.engaged {
            return None;
        }
        self.paths.iter().find(|r| r.refuses_a_write_to(path))
    }

    pub(crate) fn has_write_hold(&self) -> bool {
        self.engaged && self.paths.iter().any(|row| row.refuses_a_write_to(row.path.as_deref()))
    }

    pub fn writes_allowed(&self, path: Option<&str>) -> bool {
        self.write_refused_by(path).is_none()
    }

    pub fn released_by_the_operator(&mut self) -> usize {
        let mut released = 0;
        for recovery in &mut self.paths {
            if recovery.stage == Stage::Locked {
                recovery.stage = Stage::Unlocked;
                released += 1;
            }
        }
        released
    }

    pub fn begin_a_new_task(&mut self) {
        self.paths.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_names_match_the_literals_the_turn_loop_writes() {
        assert_eq!(RECOVERY_UNLOCKED, "recovery_unlocked");
        assert_eq!(RETRY_EXHAUSTED, "retry_exhausted");
        for name in [RECOVERY_UNLOCKED, RETRY_EXHAUSTED] {
            assert!(
                crate::events::lookup(name).is_some(),
                "{name} is not declared in the event schema, so the log refuses it"
            );
        }
    }

    #[test]
    fn only_write_and_verification_failures_recover() {
        assert!(is_task_failure(ActionClass::Write));
        assert!(is_task_failure(ActionClass::Verification));
        assert!(!is_task_failure(ActionClass::Evidence));
        assert!(!is_task_failure(ActionClass::Neutral));
    }

    #[test]
    fn reading_back_the_file_that_failed_counts_as_the_evidence_that_unlocks() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write).expect("a failed write engages recovery");
        assert!(!cycle.writes_allowed(Some("a.rs")));
        cycle.saw_model_turn("MISS: the edit assumed the old signature");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Verification);
        assert!(cycle.writes_allowed(Some("a.rs")), "reading the failed file back did not unlock it");
    }

    #[test]
    fn an_exhausted_path_is_released_when_a_new_task_begins() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write).unwrap();
        cycle.saw_model_turn("MISS: wrong assumption");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);
        assert_eq!(cycle.failed(Some("a.rs"), ActionClass::Write), None);
        assert_eq!(cycle.get(Some("a.rs")).map(Recovery::stage), Some(Stage::Exhausted));
        cycle.begin_a_new_task();
        assert!(cycle.get(Some("a.rs")).is_none(), "an exhausted path outlived the task it failed in");
        assert!(cycle.writes_allowed(Some("a.rs")));
    }

    #[test]
    fn a_failed_read_is_information_not_a_failure() {
        let mut cycle = CycleRecovery::new();
        assert_eq!(cycle.failed(Some("missing.rs"), ActionClass::Evidence), None);
        assert!(cycle.writes_allowed(Some("missing.rs")));
    }

    #[test]
    fn a_failure_rolls_back_to_scope_and_locks_writes_at_once() {
        let mut cycle = CycleRecovery::new();
        let engaged = cycle
            .failed(Some("src/main.rs"), ActionClass::Write)
            .expect("recovery engages");
        assert_eq!(engaged.roll_back_to, SCOPE);
        assert!(engaged.writes_locked);
        assert_eq!(
            engaged.fragment,
            crate::context::fragments::Trigger::FailureClassEvent
        );
        assert!(!cycle.writes_allowed(Some("src/main.rs")));
    }

    #[test]
    fn diagnosis_alone_does_not_unlock() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: the path was wrong");
        assert!(!cycle.writes_allowed(Some("a.rs")), "evidence still owed");
    }

    #[test]
    fn evidence_alone_does_not_unlock() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        assert!(!cycle.writes_allowed(Some("a.rs")), "diagnosis still owed");
    }

    #[test]
    fn diagnosis_then_evidence_unlocks() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: the file was never created");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        assert!(cycle.writes_allowed(Some("a.rs")));
        assert!(cycle.get(Some("a.rs")).unwrap().unlocked());
        assert_eq!(RECOVERY_UNLOCKED, "recovery_unlocked");
    }

    #[test]
    fn evidence_gathered_before_the_diagnosis_does_not_count() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_model_turn("MISS: wrong assumption");
        assert!(!cycle.writes_allowed(Some("a.rs")), "that read came too early");

        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        assert!(cycle.writes_allowed(Some("a.rs")));
    }

    #[test]
    fn the_evidence_call_does_not_have_to_succeed() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: no such directory");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        assert!(cycle.writes_allowed(Some("a.rs")));
    }

    #[test]
    fn the_lock_is_a_floor_not_a_judge() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS:");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        assert!(cycle.writes_allowed(Some("a.rs")));
    }

    #[test]
    fn one_failure_one_recovery_one_retry() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write).expect("first");
        cycle.saw_model_turn("MISS: diagnosis");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);

        assert_eq!(
            cycle.failed(Some("a.rs"), ActionClass::Write),
            None,
            "no second recovery cycle"
        );
        assert_eq!(cycle.get(Some("a.rs")).unwrap().stage(), Stage::Exhausted);
        assert_eq!(RETRY_EXHAUSTED, "retry_exhausted");
    }

    #[test]
    fn an_exhausted_path_stays_exhausted() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: x");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);
        cycle.failed(Some("a.rs"), ActionClass::Write);
        assert_eq!(cycle.failed(Some("a.rs"), ActionClass::Write), None);
        assert_eq!(cycle.get(Some("a.rs")).unwrap().stage(), Stage::Exhausted);
    }

    #[test]
    fn an_exhausted_path_tells_the_agent_what_is_left() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: x");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);
        cycle.failed(Some("a.rs"), ActionClass::Write);

        let guidance = cycle.get(Some("a.rs")).unwrap().exhausted_guidance().unwrap();
        assert!(guidance.contains("a.rs"), "{guidance}");
        assert!(guidance.contains("different"), "{guidance}");
    }

    #[test]
    fn a_different_file_path_is_a_new_operation_not_a_retry() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: x");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);
        cycle.failed(Some("a.rs"), ActionClass::Write);
        assert_eq!(cycle.get(Some("a.rs")).unwrap().stage(), Stage::Exhausted);

        assert!(
            cycle.failed(Some("b.rs"), ActionClass::Write).is_some(),
            "a fresh path gets its own recovery"
        );
        assert!(cycle.writes_allowed(Some("c.rs")), "untouched paths are free");
    }

    #[test]
    fn a_read_of_another_file_after_the_diagnosis_is_the_evidence() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("blocked/a.txt"), ActionClass::Write);
        cycle.saw_model_turn("MISS: blocked is a file, not a directory");
        cycle.saw_tool_call(Some("blocked"), ActionClass::Evidence);
        assert!(cycle.writes_allowed(Some("blocked/a.txt")), "the lock judged which file was read");
    }

    #[test]
    fn a_write_that_names_no_file_is_held_while_any_path_is_locked() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        assert!(!cycle.writes_allowed(None), "a shell write could be the locked file");
        assert!(cycle.writes_allowed(Some("b.rs")), "a named other file stays free");
        let refusal = cycle.write_refused_by(None).unwrap().write_refusal(None);
        assert!(refusal.contains("a.rs") && refusal.contains("names no file"), "{refusal}");
    }

    #[test]
    fn a_failure_that_named_no_file_holds_every_write() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(None, ActionClass::Verification).expect("a failed test run engages");
        assert!(!cycle.writes_allowed(Some("a.rs")));
        assert!(!cycle.writes_allowed(None));
        cycle.saw_model_turn("MISS: the test expects the old name");
        let unlocked = cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        assert_eq!(unlocked, vec![None]);
        assert!(cycle.writes_allowed(Some("a.rs")));
    }

    #[test]
    fn evidence_that_names_no_file_counts_for_the_locked_path() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.failed(Some("b.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: both edits assumed the old layout");
        let unlocked = cycle.saw_tool_call(None, ActionClass::Evidence);
        assert_eq!(unlocked, vec![Some("a.rs".to_string()), Some("b.rs".to_string())]);
        assert!(cycle.writes_allowed(Some("a.rs")) && cycle.writes_allowed(Some("b.rs")));
    }

    #[test]
    fn a_write_that_names_no_file_spends_the_retry_it_could_be() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: x");
        cycle.saw_tool_call(None, ActionClass::Evidence);
        cycle.saw_tool_call(None, ActionClass::Write);
        assert_eq!(cycle.failed(Some("a.rs"), ActionClass::Write), None);
        assert_eq!(cycle.get(Some("a.rs")).map(Recovery::stage), Some(Stage::Exhausted));
    }

    #[test]
    fn an_exhausted_path_does_not_hold_a_different_tool() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        cycle.saw_model_turn("MISS: x");
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Evidence);
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);
        cycle.failed(Some("a.rs"), ActionClass::Write);
        assert!(!cycle.writes_allowed(Some("a.rs")));
        assert!(cycle.writes_allowed(None));
    }

    #[test]
    fn the_operator_releases_a_locked_path_for_one_retry() {
        let mut cycle = CycleRecovery::new();
        cycle.failed(Some("a.rs"), ActionClass::Write);
        assert_eq!(cycle.released_by_the_operator(), 1);
        assert!(cycle.writes_allowed(Some("a.rs")) && cycle.writes_allowed(None));
        cycle.saw_tool_call(Some("a.rs"), ActionClass::Write);
        assert_eq!(cycle.failed(Some("a.rs"), ActionClass::Write), None);
        assert_eq!(cycle.released_by_the_operator(), 0);
    }
}
