use crate::events::ActionClass;

pub type Gate = String;

pub const SCOPE: &str = "SCOPE";
pub const INTEL: &str = "INTEL";
pub const ATTACK: &str = "ATTACK";
pub const VERIFY: &str = "VERIFY";

pub const DONE: &str = "DONE";
pub const KNOWN: &str = "KNOWN";
pub const VERIFIED: &str = "VERIFIED";
pub const MISS: &str = "MISS:";
pub const REPORT: &str = "REPORT";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enforcement {
    Enforced,
    Nudged,
    None,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub gates: Vec<Gate>,
    pub enforce_gates: Vec<Gate>,
    pub nudge_gates: Vec<Gate>,
}

impl Policy {
    pub fn modeless() -> Policy {
        Policy::default()
    }

    pub fn enforcement(&self, gate: &str) -> Enforcement {
        if self.enforce_gates.iter().any(|g| g == gate) {
            Enforcement::Enforced
        } else if self.nudge_gates.iter().any(|g| g == gate) {
            Enforcement::Nudged
        } else {
            Enforcement::None
        }
    }

    pub fn first_gate(&self) -> Option<&str> {
        self.gates.first().map(String::as_str)
    }

    pub fn next_gate(&self, current: &str) -> Option<&str> {
        let index = self.gates.iter().position(|g| g == current)?;
        self.gates.get(index + 1).map(String::as_str)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GateCycle {
    pub gate: Gate,
    tokens: Vec<String>,
    writes: Vec<Option<String>>,
    verified_since_last_write: bool,
}

impl GateCycle {
    pub fn entering(gate: &str) -> GateCycle {
        GateCycle {
            gate: gate.to_string(),
            ..GateCycle::default()
        }
    }

    pub fn saw_model_turn(&mut self, content: &str) {
        for token in [DONE, KNOWN, VERIFIED, MISS, REPORT] {
            if says_the_word(content, token) {
                self.tokens.push(token.to_string());
            }
        }
    }

    pub fn has_token(&self, token: &str) -> bool {
        self.tokens.iter().any(|t| t == token)
    }

    pub fn saw_tool_call(&mut self, class: ActionClass, path: Option<&str>) {
        match class {
            ActionClass::Write => {
                self.writes.push(path.map(str::to_string));
                self.verified_since_last_write = false;
            }
            ActionClass::Verification => self.verified_since_last_write = true,
            _ => {}
        }
    }

    pub fn wrote_anything(&self) -> bool {
        !self.writes.is_empty()
    }

    pub fn verified_since_last_write(&self) -> bool {
        self.verified_since_last_write
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    NoDone { gate: Gate },
    Unverified { gate: Gate },
}

impl Blocked {
    pub fn held_gate(&self) -> &Gate {
        match self {
            Blocked::NoDone { gate } | Blocked::Unverified { gate } => gate,
        }
    }

    pub fn fragment_trigger(&self) -> crate::context::fragments::Trigger {
        match self {
            Blocked::NoDone { .. } => crate::context::fragments::Trigger::NoDoneDeclaration,
            Blocked::Unverified { .. } => {
                crate::context::fragments::Trigger::WritesWithoutVerification
            }
        }
    }
}

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Blocked::NoDone { gate } => write!(
                f,
                "Gate {gate} lock: write-class actions are blocked until a DONE declaration \
                 appears in this gate cycle."
            ),
            Blocked::Unverified { gate } => write!(
                f,
                "Gate {gate} lock: no successful check has been credited since the last write. Run a check before \
                 reporting."
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Nudge(crate::context::fragments::Trigger),
    Block(Blocked),
}

pub fn check_write(policy: &Policy, cycle: &GateCycle, class: ActionClass) -> Decision {
    if class != ActionClass::Write {
        return Decision::Allow;
    }
    if cycle.has_token(DONE) {
        return Decision::Allow;
    }
    match policy.enforcement(&cycle.gate) {
        Enforcement::Enforced => Decision::Block(Blocked::NoDone {
            gate: cycle.gate.clone(),
        }),
        Enforcement::Nudged => {
            Decision::Nudge(crate::context::fragments::Trigger::NoDoneDeclaration)
        }
        Enforcement::None => Decision::Allow,
    }
}

pub fn check_completion(policy: &Policy, cycle: &GateCycle) -> Decision {
    if !cycle.wrote_anything() || cycle.verified_since_last_write() {
        return Decision::Allow;
    }
    match policy.enforcement(&cycle.gate) {
        Enforcement::Enforced => Decision::Block(Blocked::Unverified {
            gate: cycle.gate.clone(),
        }),
        Enforcement::Nudged => {
            Decision::Nudge(crate::context::fragments::Trigger::WritesWithoutVerification)
        }
        Enforcement::None => Decision::Allow,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lock {
    pub gate: Gate,
    pub reason: &'static str,
    pub held_by: &'static str,
}

pub const VERIFICATION_REQUIRED: &str = "verification_required";

pub const NO_DONE_DECLARATION: &str = "no_done_declaration";

pub const VERIFICATION_PASSED: &str = "verification_passed";
pub const OPERATOR_RELEASED: &str = "operator_released";
pub const NOT_CARRIED_OVER_A_RESUME: &str = "not_carried_over_a_resume";

pub const DONE_DECLARED: &str = "done_declared";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockChange {
    Engaged(Lock),
    Released { gate: Gate, reason: &'static str },
}

impl LockChange {
    pub fn payload(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut payload = serde_json::Map::new();
        match self {
            LockChange::Engaged(lock) => {
                payload.insert("gate".into(), lock.gate.clone().into());
                payload.insert("reason".into(), lock.reason.into());
                payload.insert("held_by".into(), lock.held_by.into());
            }
            LockChange::Released { gate, reason } => {
                payload.insert("gate".into(), gate.clone().into());
                payload.insert("reason".into(), (*reason).into());
            }
        }
        payload
    }

    pub fn is_engaged(&self) -> bool {
        matches!(self, LockChange::Engaged(_))
    }
}

pub fn current_lock(policy: &Policy, cycle: &GateCycle, unlocked: bool) -> Option<Lock> {
    if unlocked {
        return None;
    }
    if let Decision::Block(Blocked::NoDone { gate }) =
        check_write(policy, cycle, ActionClass::Write)
    {
        return Some(Lock {
            gate,
            reason: NO_DONE_DECLARATION,
            held_by: "system",
        });
    }
    if let Decision::Block(Blocked::Unverified { gate }) = check_completion(policy, cycle) {
        return Some(Lock {
            gate,
            reason: VERIFICATION_REQUIRED,
            held_by: "system",
        });
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unlock {
    pub gate: Gate,
    pub mode: String,
    pub session: String,
}

impl Unlock {
    pub fn confirmation(&self) -> String {
        format!("Gate {} lock released. Mode: {}.", self.gate, self.mode)
    }
}

pub const UNLOCK_EVENT: &str = "unlock_override";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unlocked {
    pub gate: Gate,
    pub log: Unlock,
}

pub fn unlock(cycle: &GateCycle, mode: &str, session: &str) -> Unlocked {
    Unlocked {
        gate: cycle.gate.clone(),
        log: Unlock {
            gate: cycle.gate.clone(),
            mode: mode.to_string(),
            session: session.to_string(),
        },
    }
}

pub const ANCHORS: &[&str] = &[DONE, KNOWN, VERIFIED, REPORT];

pub fn says_the_word(content: &str, word: &str) -> bool {
    let part_of_a_word = |c: char| c.is_alphanumeric() || c == '_';
    content.match_indices(word).any(|(at, _)| {
        !content[..at].chars().next_back().is_some_and(part_of_a_word)
            && !content[at + word.len()..].chars().next().is_some_and(part_of_a_word)
    })
}

pub fn gate_list(layer_text: &str) -> Vec<Gate> {
    for line in layer_text.lines() {
        let normalized = line.replace('\u{2192}', "->");
        if !normalized.contains("->") {
            continue;
        }
        let names: Vec<Gate> = normalized
            .split("->")
            .enumerate()
            .filter_map(|(index, piece)| {
                let mut words = piece.split_whitespace();
                let word = if index == 0 {
                    words.next_back()?
                } else {
                    words.next()?
                };
                let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
                let is_name = word.len() >= 3
                    && word
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit());
                is_name.then(|| word.to_string())
            })
            .collect();
        if names.len() >= 2 {
            return names;
        }
    }
    Vec::new()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub from: Gate,
    pub to: Gate,
    pub mode: String,
    pub trigger: &'static str,
}

#[derive(Clone, Debug, Default)]
pub struct GateState {
    pub policy: Policy,
    pub cycle: GateCycle,
    pub mode: String,
    complete: bool,
    unlocked: bool,
    reported_lock: Option<Lock>,
    plan_hold: bool,
}

impl GateState {
    pub fn carried_into(self, fresh: GateState) -> GateState {
        if self.mode != fresh.mode || self.policy.gates != fresh.policy.gates || !fresh.active() {
            return fresh;
        }
        GateState {
            policy: fresh.policy,
            plan_hold: fresh.plan_hold,
            ..self
        }
    }

    pub fn new(policy: Policy, mode: &str) -> GateState {
        let Some(first) = policy.first_gate().map(str::to_string) else {
            return GateState::default();
        };
        GateState {
            cycle: GateCycle::entering(&first),
            policy,
            mode: mode.to_string(),
            complete: false,
            unlocked: false,
            reported_lock: None,
            plan_hold: false,
        }
    }

    pub fn cycle_set_aside(installed: &[super::package::ModePackage], active: &[String], arriving: &str) -> Option<String> {
        let running = active
            .iter()
            .filter(|name| name.as_str() != arriving)
            .filter_map(|name| installed.iter().find(|p| &p.name == name))
            .find(|p| !gate_list(&p.layer_full).is_empty())?;
        let arriving_package = installed.iter().find(|p| p.name == arriving)?;
        if gate_list(&arriving_package.layer_full).is_empty() {
            return None;
        }
        Some(format!(
            "Mode {arriving} draws its own gate cycle, and mode {} already runs one; one gate cycle \
             runs at a time, so {arriving}'s is not used while {} is on.",
            running.name, running.name
        ))
    }

    pub fn for_modes(installed: &[super::package::ModePackage], active: &[String]) -> GateState {
        let packages: Vec<&super::package::ModePackage> = active
            .iter()
            .filter_map(|name| installed.iter().find(|p| &p.name == name))
            .collect();
        if packages.is_empty() {
            return GateState::default();
        }

        let drawn = packages
            .iter()
            .map(|p| (p.name.clone(), gate_list(&p.layer_full)))
            .find(|(_, gates)| !gates.is_empty());
        let (owner, gates) = match drawn {
            Some(drawn) => drawn,
            None => {
                let declaring = packages.iter().find(|p| {
                    !p.policy.enforce_gates.is_empty() || !p.policy.nudge_gates.is_empty()
                });
                match declaring {
                    Some(package) => (package.name.clone(), Vec::new()),
                    None => return GateState::default(),
                }
            }
        };

        let owned: Vec<super::package::ModePackage> = packages.into_iter().cloned().collect();
        let policy = super::composition::compose(&owned).gate_policy(gates);
        if policy.gates.is_empty() {
            return GateState::default();
        }
        GateState::new(policy, &owner)
    }

    pub fn set_plan_hold(&mut self, hold: bool) {
        self.plan_hold = hold;
    }

    pub fn plan_hold(&self) -> bool {
        self.plan_hold
    }

    pub fn active(&self) -> bool {
        !self.policy.gates.is_empty()
    }

    pub fn gate(&self) -> &str {
        &self.cycle.gate
    }

    pub fn cycle_bounds(&self) -> Option<(String, String)> {
        if !self.active() {
            return None;
        }
        Some((
            self.policy.gates.first()?.clone(),
            self.policy.gates.last()?.clone(),
        ))
    }

    pub fn declared_gates(&self) -> Vec<String> {
        self.policy.gates.clone()
    }

    pub fn start_at(&mut self, gate: &str) -> bool {
        if !self.policy.gates.iter().any(|g| g == gate) {
            return false;
        }
        self.cycle = GateCycle::entering(gate);
        self.unlocked = false;
        self.complete = false;
        true
    }

    pub fn cycle_has_token(&self, token: &str) -> bool {
        self.cycle.has_token(token)
    }

    fn closing_anchor(&self) -> Option<&'static str> {
        let index = self
            .policy
            .gates
            .iter()
            .position(|g| *g == self.cycle.gate)?;
        ANCHORS.get(index).or(ANCHORS.last()).copied()
    }

    fn move_to(&mut self, to: &str, trigger: &'static str) -> Transition {
        let from = std::mem::replace(&mut self.cycle.gate, to.to_string());
        if self.policy.gates.first().map(String::as_str) == Some(to) {
            self.cycle = GateCycle::entering(to);
        }
        self.unlocked = false;
        self.complete = self.policy.next_gate(to).is_none();
        Transition {
            from,
            to: to.to_string(),
            mode: self.mode.clone(),
            trigger,
        }
    }

    pub fn saw_model_turn(&mut self, content: &str) -> Option<Transition> {
        if !self.active() {
            return None;
        }
        self.cycle.saw_model_turn(content);
        let anchor = self.closing_anchor()?;
        if !says_the_word(content, anchor) {
            return None;
        }
        if self.plan_hold && self.policy.next_gate(&self.cycle.gate) == Some(ATTACK) {
            return None;
        }
        let next = self.policy.next_gate(&self.cycle.gate)?.to_string();
        Some(self.move_to(&next, "mode_rule"))
    }

    pub fn saw_user_message(&mut self) -> Option<Transition> {
        if !self.active() || !self.complete {
            return None;
        }
        let first = self.policy.first_gate()?.to_string();
        let transition = self.move_to(&first, "mode_rule");
        self.complete = false;
        Some(transition)
    }

    pub fn roll_back(&mut self) -> Option<Transition> {
        if !self.active() {
            return None;
        }
        let target = self
            .policy
            .gates
            .iter()
            .find(|gate| gate.as_str() == SCOPE)
            .map(String::as_str)
            .or_else(|| self.policy.first_gate())?
            .to_string();
        if self.cycle.gate == target {
            return None;
        }
        Some(self.move_to(&target, "mode_rule"))
    }

    pub fn saw_tool_call(&mut self, class: ActionClass, path: Option<&str>) {
        self.cycle.saw_tool_call(class, path);
    }

    pub fn check_write(&self, class: ActionClass) -> Decision {
        if self.unlocked {
            return Decision::Allow;
        }
        check_write(&self.policy, &self.cycle, class)
    }

    pub fn check_completion(&self) -> Decision {
        if self.unlocked {
            return Decision::Allow;
        }
        check_completion(&self.policy, &self.cycle)
    }

    pub fn poll_lock(&mut self) -> Option<LockChange> {
        let now = current_lock(&self.policy, &self.cycle, self.unlocked);
        if now == self.reported_lock {
            return None;
        }
        let change = match (&self.reported_lock, &now) {
            (Some(was), _) => LockChange::Released {
                gate: was.gate.clone(),
                reason: if self.unlocked {
                    OPERATOR_RELEASED
                } else if was.reason == VERIFICATION_REQUIRED {
                    VERIFICATION_PASSED
                } else {
                    DONE_DECLARED
                },
            },
            (None, Some(lock)) => LockChange::Engaged(lock.clone()),
            (None, None) => return None,
        };
        self.reported_lock = match change {
            LockChange::Released { .. } => None,
            _ => now,
        };
        Some(change)
    }

    pub fn unlock(&mut self, session: &str) -> Unlocked {
        self.unlocked = true;
        unlock(&self.cycle, &self.mode, session)
    }

    pub fn payload(transition: &Transition) -> serde_json::Map<String, serde_json::Value> {
        let mut payload = serde_json::Map::new();
        payload.insert("from_gate".into(), transition.from.clone().into());
        payload.insert("to_gate".into(), transition.to.clone().into());
        payload.insert("mode".into(), transition.mode.clone().into());
        payload.insert("trigger".into(), transition.trigger.into());
        payload
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deep_reasoning() -> Policy {
        Policy {
            gates: vec![SCOPE.into(), INTEL.into(), ATTACK.into(), VERIFY.into()],
            enforce_gates: vec![SCOPE.into(), VERIFY.into()],
            nudge_gates: vec![INTEL.into(), ATTACK.into()],
        }
    }

    fn mode_pkg(
        name: &str,
        layer: &str,
        enforce: &[&str],
        nudge: &[&str],
    ) -> super::super::package::ModePackage {
        let text = format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"s\"\n\
             license = \"AGPL-3.0\"\n[layers]\nfull = \"{layer}\"\n\
             [policy]\nenforce_gates = [{}]\nnudge_gates = [{}]\n",
            enforce
                .iter()
                .map(|g| format!("\"{g}\""))
                .collect::<Vec<_>>()
                .join(", "),
            nudge
                .iter()
                .map(|g| format!("\"{g}\""))
                .collect::<Vec<_>>()
                .join(", "),
        );
        super::super::package::load(name, &text)
            .expect("mode loads")
            .0
    }

    #[test]
    fn enforcement_unions_across_the_active_stack() {
        let first = mode_pkg(
            "first",
            "SCOPE -> INTEL -> ATTACK -> VERIFY",
            &[SCOPE],
            &[VERIFY],
        );
        let second = mode_pkg("second", "SCOPE -> VERIFY", &[VERIFY], &[]);
        let installed = vec![first, second];
        let state = GateState::for_modes(&installed, &["first".to_string(), "second".to_string()]);
        let policy = state.policy;
        assert!(
            policy.enforce_gates.contains(&SCOPE.to_string()),
            "{policy:?}"
        );
        assert!(
            policy.enforce_gates.contains(&VERIFY.to_string()),
            "the second mode's enforcement must survive: {policy:?}"
        );
    }

    #[test]
    fn one_modes_nudge_cannot_soften_anothers_enforcement() {
        let strict = mode_pkg("strict", "SCOPE -> VERIFY", &[VERIFY], &[]);
        let loose = mode_pkg("loose", "SCOPE -> VERIFY", &[], &[VERIFY]);
        let installed = vec![strict, loose];
        let state = GateState::for_modes(&installed, &["strict".to_string(), "loose".to_string()]);
        let policy = state.policy;
        assert!(policy.enforce_gates.contains(&VERIFY.to_string()));
        assert!(
            !policy.nudge_gates.contains(&VERIFY.to_string()),
            "a gate that any mode enforces must not also be listed as a nudge"
        );
    }

    #[test]
    fn the_gate_order_comes_from_the_first_mode_that_draws_one() {
        let no_chain = mode_pkg("nochain", "no arrows here", &[VERIFY], &[]);
        let chained = mode_pkg("chained", "SCOPE -> INTEL -> VERIFY", &[SCOPE], &[]);
        let installed = vec![no_chain, chained];
        let state =
            GateState::for_modes(&installed, &["nochain".to_string(), "chained".to_string()]);
        assert_eq!(
            state.policy.gates,
            vec![SCOPE.to_string(), INTEL.to_string(), VERIFY.to_string()]
        );
        assert!(state.policy.enforce_gates.contains(&VERIFY.to_string()));
    }

    #[test]
    fn a_single_gate_mode_that_draws_no_arrow_chain_still_enforces_it() {
        let strict = mode_pkg(
            "strict",
            "You are always at exactly one gate: SCOPE.",
            &[SCOPE],
            &[],
        );
        let installed = vec![strict];
        let state = GateState::for_modes(&installed, &["strict".to_string()]);
        assert_eq!(state.policy.gates, vec![SCOPE.to_string()]);
        assert_eq!(state.mode, "strict");
        assert_eq!(state.cycle.gate, SCOPE, "the machine starts at that gate");
        assert_eq!(state.policy.enforcement(SCOPE), Enforcement::Enforced);
    }

    #[test]
    fn a_gate_the_manifest_declares_and_the_chain_omits_is_appended() {
        let mode = mode_pkg("part", "SCOPE -> INTEL", &[SCOPE, VERIFY], &[ATTACK]);
        let installed = vec![mode];
        let state = GateState::for_modes(&installed, &["part".to_string()]);
        assert_eq!(
            state.policy.gates,
            vec![
                SCOPE.to_string(),
                INTEL.to_string(),
                VERIFY.to_string(),
                ATTACK.to_string()
            ],
            "the chain's order is kept and the declared remainder follows it"
        );
        assert_eq!(state.policy.enforcement(VERIFY), Enforcement::Enforced);
    }

    #[test]
    fn a_mode_declaring_no_gates_at_all_stays_ungated() {
        let quiet = mode_pkg("quiet", "no gates, no arrows", &[], &[]);
        let installed = vec![quiet];
        let state = GateState::for_modes(&installed, &["quiet".to_string()]);
        assert!(state.policy.gates.is_empty(), "{:?}", state.policy);
        assert!(state.mode.is_empty());
    }

    fn at(gate: &str) -> GateCycle {
        GateCycle::entering(gate)
    }

    #[test]
    fn a_modeless_session_has_no_gate_enforcement() {
        let policy = Policy::modeless();
        let cycle = at(SCOPE);
        assert_eq!(
            check_write(&policy, &cycle, ActionClass::Write),
            Decision::Allow
        );
        assert_eq!(policy.enforcement(SCOPE), Enforcement::None);
    }

    #[test]
    fn scope_blocks_a_write_with_no_done_in_the_cycle() {
        let blocked = check_write(&deep_reasoning(), &at(SCOPE), ActionClass::Write);
        assert_eq!(
            blocked,
            Decision::Block(Blocked::NoDone { gate: SCOPE.into() })
        );
    }

    #[test]
    fn the_authoring_anchors_and_the_scanned_tokens_differ_only_where_intended() {
        let scans = |token: &str| {
            let mut cycle = at(SCOPE);
            cycle.saw_model_turn(&format!("some prose {token} more prose"));
            cycle.has_token(token)
        };
        let authored = |token: &str| crate::context::fragments::TOKEN_ANCHORS.contains(&token);

        for token in [DONE, KNOWN, VERIFIED, MISS] {
            assert!(scans(token), "the runtime stopped scanning for {token}");
            assert!(authored(token), "{token} left the authoring standard");
        }

        for token in ["DECIDE", "ASSUMED"] {
            assert!(authored(token), "{token} left the authoring set");
            assert!(
                !scans(token),
                "{token} is now scanned by the runtime but no mode teaches it as \
                 a gate token - decide which list is wrong"
            );
        }

        assert!(scans(REPORT), "the runtime stopped scanning for {REPORT}");
        assert!(
            !authored(REPORT),
            "{REPORT} joined the authoring standard. It closes the last gate, so \
             the runtime scans for it, but no mode teaches it as a token an agent \
             writes - decide which list is wrong"
        );
    }

    #[test]
    fn a_done_token_anywhere_in_the_cycle_unlocks_writes() {
        let mut cycle = at(SCOPE);
        cycle.saw_model_turn("DONE = the config loads and `resolute config show` proves it");
        assert_eq!(
            check_write(&deep_reasoning(), &cycle, ActionClass::Write),
            Decision::Allow
        );
    }

    #[test]
    fn the_lock_checks_existence_not_quality() {
        let mut cycle = at(SCOPE);
        cycle.saw_model_turn("DONE");
        assert_eq!(
            check_write(&deep_reasoning(), &cycle, ActionClass::Write),
            Decision::Allow
        );
    }

    #[test]
    fn only_write_class_calls_are_gated_at_scope() {
        let cycle = at(SCOPE);
        for class in [
            ActionClass::Evidence,
            ActionClass::Verification,
            ActionClass::Neutral,
        ] {
            assert_eq!(
                check_write(&deep_reasoning(), &cycle, class),
                Decision::Allow,
                "{class:?}"
            );
        }
    }

    #[test]
    fn a_block_fires_the_fragment_as_well() {
        let Decision::Block(blocked) =
            check_write(&deep_reasoning(), &at(SCOPE), ActionClass::Write)
        else {
            panic!("should block");
        };
        assert_eq!(
            blocked.fragment_trigger(),
            crate::context::fragments::Trigger::NoDoneDeclaration
        );
        assert!(blocked.to_string().contains("DONE"), "{blocked}");
    }

    #[test]
    fn the_same_condition_nudges_at_a_nudged_gate_and_blocks_at_an_enforced_one() {
        let policy = deep_reasoning();
        assert!(matches!(
            check_write(&policy, &at(SCOPE), ActionClass::Write),
            Decision::Block(_)
        ));
        for gate in [INTEL, ATTACK] {
            assert!(
                matches!(
                    check_write(&policy, &at(gate), ActionClass::Write),
                    Decision::Nudge(_)
                ),
                "{gate}"
            );
        }
    }

    #[test]
    fn the_agent_can_proceed_at_a_nudged_gate() {
        let decision = check_write(&deep_reasoning(), &at(INTEL), ActionClass::Write);
        assert!(!matches!(decision, Decision::Block(_)));
    }

    #[test]
    fn verify_blocks_completion_when_the_last_write_is_unverified() {
        let mut cycle = at(VERIFY);
        cycle.saw_tool_call(ActionClass::Write, Some("src/main.rs"));
        assert_eq!(
            check_completion(&deep_reasoning(), &cycle),
            Decision::Block(Blocked::Unverified {
                gate: VERIFY.into()
            })
        );
    }

    #[test]
    fn a_verification_after_the_write_releases_completion() {
        let mut cycle = at(VERIFY);
        cycle.saw_tool_call(ActionClass::Write, Some("src/main.rs"));
        cycle.saw_tool_call(ActionClass::Verification, Some("src/main.rs"));
        assert_eq!(check_completion(&deep_reasoning(), &cycle), Decision::Allow);
    }

    #[test]
    fn a_later_write_re_arms_the_lock() {
        let mut cycle = at(VERIFY);
        cycle.saw_tool_call(ActionClass::Write, Some("a.rs"));
        cycle.saw_tool_call(ActionClass::Verification, Some("a.rs"));
        cycle.saw_tool_call(ActionClass::Write, Some("b.rs"));
        assert!(matches!(
            check_completion(&deep_reasoning(), &cycle),
            Decision::Block(_)
        ));
    }

    #[test]
    fn pure_question_and_answer_is_never_blocked() {
        let mut cycle = at(VERIFY);
        cycle.saw_tool_call(ActionClass::Evidence, Some("src/main.rs"));
        assert_eq!(check_completion(&deep_reasoning(), &cycle), Decision::Allow);
    }

    #[test]
    fn the_daemon_walks_the_modes_gate_list_and_hardcodes_nothing() {
        let policy = deep_reasoning();
        assert_eq!(policy.first_gate(), Some(SCOPE));
        assert_eq!(policy.next_gate(SCOPE), Some(INTEL));
        assert_eq!(policy.next_gate(VERIFY), None);

        let odd = Policy {
            gates: vec!["PLAN".into(), "SHIP".into()],
            enforce_gates: vec!["PLAN".into()],
            nudge_gates: vec![],
        };
        assert_eq!(odd.first_gate(), Some("PLAN"));
        assert_eq!(odd.next_gate("PLAN"), Some("SHIP"));
    }

    #[test]
    fn a_new_cycle_forgets_the_previous_ones_tokens() {
        let mut cycle = at(SCOPE);
        cycle.saw_model_turn("DONE");
        assert!(cycle.has_token(DONE));

        let fresh = GateCycle::entering(SCOPE);
        assert!(!fresh.has_token(DONE));
        assert!(matches!(
            check_write(&deep_reasoning(), &fresh, ActionClass::Write),
            Decision::Block(_)
        ));
    }

    #[test]
    fn unlock_releases_the_lock_without_advancing_the_gate() {
        let cycle = at(SCOPE);
        let unlocked = unlock(&cycle, "deep-reasoning", "s-1");
        assert_eq!(unlocked.gate, SCOPE, "same gate");
        assert_eq!(
            unlocked.log.confirmation(),
            "Gate SCOPE lock released. Mode: deep-reasoning."
        );
        assert_eq!(UNLOCK_EVENT, "unlock_override");
    }

    #[test]
    fn the_override_log_records_what_an_eval_needs() {
        let log = unlock(&at(ATTACK), "deep-reasoning", "s-42").log;
        assert_eq!(log.gate, ATTACK);
        assert_eq!(log.mode, "deep-reasoning");
        assert_eq!(log.session, "s-42");
    }

    const DEEP_REASONING_LAYER: &str = "You are always at exactly one gate: SCOPE \u{2192} INTEL \u{2192} ATTACK \u{2192} VERIFY \u{2192} REPORT. Announce every gate change in one line: Gate: INTEL.";

    fn deep_reasoning_state() -> GateState {
        GateState {
            policy: Policy {
                gates: gate_list(DEEP_REASONING_LAYER),
                enforce_gates: vec![SCOPE.into(), VERIFY.into()],
                nudge_gates: vec![INTEL.into(), ATTACK.into()],
            },
            cycle: GateCycle::entering(SCOPE),
            mode: "deep-reasoning".into(),
            complete: false,
            unlocked: false,
            reported_lock: None,
            plan_hold: false,
        }
    }

    #[test]
    fn the_gate_order_comes_out_of_the_modes_own_layer_text() {
        assert_eq!(
            gate_list(DEEP_REASONING_LAYER),
            vec!["SCOPE", "INTEL", "ATTACK", "VERIFY", "REPORT"]
        );
    }

    #[test]
    fn an_ascii_arrow_reads_the_same_as_a_typographic_one() {
        assert_eq!(
            gate_list("Gates: SCOPE -> INTEL -> DONE_X"),
            vec!["SCOPE", "INTEL", "DONE_X"]
        );
    }

    #[test]
    fn prose_with_a_stray_arrow_is_not_a_gate_list() {
        assert!(gate_list("if x -> then y").is_empty());
        assert!(gate_list("no arrows here at all").is_empty());
        assert!(gate_list("").is_empty());
    }

    #[test]
    fn a_mode_with_no_progression_leaves_the_session_modeless() {
        let state = GateState::default();
        assert!(!state.active());
        assert_eq!(state.check_write(ActionClass::Write), Decision::Allow);
        assert_eq!(state.check_completion(), Decision::Allow);
    }

    #[test]
    fn a_modeless_session_never_transitions_however_many_anchors_appear() {
        let mut state = GateState::default();
        for anchor in ANCHORS {
            assert_eq!(state.saw_model_turn(anchor), None, "{anchor}");
        }
        assert_eq!(state.saw_user_message(), None);
        assert_eq!(state.roll_back(), None);
    }

    #[test]
    fn each_anchor_closes_its_own_gate_and_advances_exactly_one() {
        let mut state = deep_reasoning_state();
        assert_eq!(state.gate(), SCOPE);
        let t = state
            .saw_model_turn("DONE: rewrite the parser")
            .expect("DONE closes SCOPE");
        assert_eq!((t.from.as_str(), t.to.as_str()), (SCOPE, INTEL));
        assert_eq!(t.trigger, "mode_rule");
        assert_eq!(t.mode, "deep-reasoning");
        let t = state
            .saw_model_turn("KNOWN: it uses a recursive descent")
            .unwrap();
        assert_eq!((t.from.as_str(), t.to.as_str()), (INTEL, ATTACK));
        let t = state
            .saw_model_turn("VERIFIED against the test suite")
            .unwrap();
        assert_eq!((t.from.as_str(), t.to.as_str()), (ATTACK, VERIFY));
        let t = state.saw_model_turn("REPORT: it is done").unwrap();
        assert_eq!((t.from.as_str(), t.to.as_str()), (VERIFY, "REPORT"));
    }

    #[test]
    fn the_wrong_anchor_does_not_move_the_gate() {
        let mut state = deep_reasoning_state();
        assert_eq!(state.saw_model_turn("VERIFIED and KNOWN already"), None);
        assert_eq!(state.gate(), SCOPE);
    }

    #[test]
    fn verify_holds_completion_for_a_write_made_in_attack() {
        let mut state = deep_reasoning_state();
        state.saw_model_turn("DONE = the fix lands in a.rs").unwrap();
        state.saw_model_turn("KNOWN: a.rs holds the parser").unwrap();
        assert_eq!(state.gate(), ATTACK);
        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        state.saw_model_turn("VERIFIED by reading it back").unwrap();
        assert_eq!(state.gate(), VERIFY);
        assert!(
            matches!(state.check_completion(), Decision::Block(_)),
            "VERIFY let the cycle complete with the ATTACK write never verified"
        );
        state.saw_tool_call(ActionClass::Verification, Some("a.rs"));
        assert_eq!(state.check_completion(), Decision::Allow, "verifying the write did not release completion");
    }

    #[test]
    fn a_cycle_runs_from_scope_and_only_a_return_to_scope_starts_another() {
        let mut state = deep_reasoning_state();
        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        state.saw_model_turn("DONE").unwrap();
        assert!(state.cycle.wrote_anything(), "a write earlier in the cycle was forgotten at the next gate");
        assert!(state.cycle.has_token(DONE), "the cycle's DONE was forgotten at the next gate");
        state.roll_back().expect("a rollback to the first gate");
        assert_eq!(state.gate(), SCOPE);
        assert!(!state.cycle.wrote_anything(), "a new cycle began with the old cycle's writes");
        assert!(!state.cycle.has_token(DONE), "a new cycle began with the old cycle's DONE");
    }

    #[test]
    fn a_starting_gate_is_entered_without_being_completed() {
        let mut state = deep_reasoning_state();
        let gates = state.declared_gates();
        let last = gates.last().expect("the fixture mode has gates").clone();

        assert!(state.start_at(&last), "the mode declares {last}");
        assert_eq!(state.gate(), last);
        assert_eq!(
            state.saw_user_message(),
            None,
            "the first message after entering a starting gate reset the cycle"
        );
        assert_eq!(state.gate(), last, "the starting gate did not survive");

        assert!(!state.start_at("NOT-A-GATE"));
        assert_eq!(state.gate(), last, "a refused gate still moved the machine");
    }

    #[test]
    fn a_new_user_message_resets_a_completed_cycle_and_only_a_completed_one() {
        let mut state = deep_reasoning_state();
        assert_eq!(
            state.saw_user_message(),
            None,
            "reset a cycle that had not finished"
        );
        for anchor in ["DONE", "KNOWN", "VERIFIED", "REPORT"] {
            state.saw_model_turn(anchor);
        }
        assert_eq!(state.gate(), "REPORT");
        let t = state.saw_user_message().expect("a finished cycle resets");
        assert_eq!((t.from.as_str(), t.to.as_str()), ("REPORT", SCOPE));
        assert_eq!(state.saw_user_message(), None, "it reset twice");
    }

    #[test]
    fn a_failure_rolls_the_gate_back_to_scope() {
        let mut state = deep_reasoning_state();
        state.saw_model_turn("DONE");
        state.saw_model_turn("KNOWN");
        assert_eq!(state.gate(), ATTACK);
        let t = state.roll_back().expect("a rollback from ATTACK");
        assert_eq!((t.from.as_str(), t.to.as_str()), (ATTACK, SCOPE));
        assert!(matches!(
            state.check_write(ActionClass::Write),
            Decision::Block(_)
        ));
    }

    #[test]
    fn a_rollback_goes_to_scope_even_when_the_mode_lists_it_second() {
        let mut state = GateState {
            policy: Policy {
                gates: vec!["TRIAGE".into(), SCOPE.into(), VERIFY.into()],
                enforce_gates: vec![SCOPE.into(), VERIFY.into()],
                nudge_gates: vec!["TRIAGE".into()],
            },
            cycle: GateCycle::entering(VERIFY),
            mode: "custom".into(),
            complete: false,
            unlocked: false,
            reported_lock: None,
            plan_hold: false,
        };
        let t = state.roll_back().expect("a rollback from VERIFY");
        assert_eq!(
            (t.from.as_str(), t.to.as_str()),
            (VERIFY, SCOPE),
            "the rollback went to the mode's first gate rather than to SCOPE"
        );
    }

    #[test]
    fn a_mode_with_no_scope_gate_rolls_back_to_its_first() {
        let mut state = GateState {
            policy: Policy {
                gates: vec!["TRIAGE".into(), VERIFY.into()],
                enforce_gates: vec![VERIFY.into()],
                nudge_gates: vec!["TRIAGE".into()],
            },
            cycle: GateCycle::entering(VERIFY),
            mode: "custom".into(),
            complete: false,
            unlocked: false,
            reported_lock: None,
            plan_hold: false,
        };
        let t = state.roll_back().expect("a rollback from VERIFY");
        assert_eq!((t.from.as_str(), t.to.as_str()), (VERIFY, "TRIAGE"));
    }

    #[test]
    fn a_rollback_at_the_first_gate_logs_nothing() {
        let mut state = deep_reasoning_state();
        assert_eq!(state.roll_back(), None);
    }

    #[test]
    fn the_scope_lock_blocks_a_write_until_done_appears() {
        let mut state = deep_reasoning_state();
        assert!(matches!(
            state.check_write(ActionClass::Write),
            Decision::Block(_)
        ));
        assert_eq!(state.check_write(ActionClass::Evidence), Decision::Allow);
        state.saw_model_turn("DONE: the plan");
        assert_eq!(
            state.check_write(ActionClass::Write),
            Decision::Allow,
            "a write after the cycle's DONE was held back at the next gate"
        );
    }

    #[test]
    fn unlock_lifts_the_lock_without_moving_the_gate() {
        let mut state = deep_reasoning_state();
        assert!(matches!(
            state.check_write(ActionClass::Write),
            Decision::Block(_)
        ));
        let unlocked = state.unlock("s-1");
        assert_eq!(unlocked.gate, SCOPE);
        assert_eq!(state.gate(), SCOPE, "the gate advanced on an unlock");
        assert_eq!(state.check_write(ActionClass::Write), Decision::Allow);
    }

    #[test]
    fn an_unlock_does_not_survive_the_gate_it_was_granted_at() {
        let mut state = deep_reasoning_state();
        state.unlock("s-1");
        state.saw_model_turn("DONE");
        state.saw_model_turn("KNOWN");
        state.saw_model_turn("VERIFIED");
        assert_eq!(state.gate(), VERIFY);
        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        assert!(
            matches!(state.check_completion(), Decision::Block(_)),
            "an unlock at SCOPE was still lifting the VERIFY lock"
        );
    }

    #[test]
    fn the_verify_lock_blocks_completion_after_an_unverified_write() {
        let mut state = deep_reasoning_state();
        for anchor in ["DONE", "KNOWN", "VERIFIED"] {
            state.saw_model_turn(anchor);
        }
        assert_eq!(state.gate(), VERIFY);
        assert_eq!(
            state.check_completion(),
            Decision::Allow,
            "nothing was written"
        );
        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        assert!(matches!(state.check_completion(), Decision::Block(_)));
        state.saw_tool_call(ActionClass::Verification, Some("a.rs"));
        assert_eq!(state.check_completion(), Decision::Allow);
    }

    #[test]
    fn the_payload_carries_every_required_field() {
        let mut state = deep_reasoning_state();
        let t = state.saw_model_turn("DONE").unwrap();
        let payload = GateState::payload(&t);
        for field in ["from_gate", "to_gate", "mode", "trigger"] {
            assert!(payload.contains_key(field), "missing {field}");
        }
        assert_eq!(payload["from_gate"], "SCOPE");
        assert_eq!(payload["to_gate"], "INTEL");
        assert_eq!(payload["trigger"], "mode_rule");
        assert!(
            ["mode_rule", "operator_override", "gate_lock", "unlock"]
                .contains(&payload["trigger"].as_str().unwrap())
        );
    }

    #[test]
    fn a_second_mode_with_its_own_gate_cycle_is_told_it_is_not_used() {
        let installed = crate::modes::builtin::packages();
        let drawing = installed.iter().find(|p| !gate_list(&p.layer_full).is_empty()).expect("a shipped mode draws gates").clone();
        let mut second = drawing.clone();
        second.name = "second-cycle".into();
        let mut plain = drawing.clone();
        plain.name = "no-cycle".into();
        plain.layer_full = "Work carefully.".into();
        let all = vec![drawing.clone(), second.clone(), plain.clone()];
        let active = vec![drawing.name.clone()];
        let said = GateState::cycle_set_aside(&all, &active, "second-cycle");
        assert!(said.as_deref().is_some_and(|s| s.contains("second-cycle") && s.contains(&drawing.name)), "{said:?}");
        assert_eq!(GateState::cycle_set_aside(&all, &active, "no-cycle"), None, "the control: a mode with no cycle loses nothing");
        assert_eq!(GateState::cycle_set_aside(&all, &[], "second-cycle"), None, "the control: alone, its cycle runs");
    }

    #[test]
    fn a_mode_change_that_leaves_the_gate_list_alone_keeps_the_cycle_where_it_was() {
        let mut state = deep_reasoning_state();
        state.saw_model_turn("Scope: DONE.").expect("the control: SCOPE closes");
        let at = state.cycle.gate.clone();
        let carried = state.clone().carried_into(deep_reasoning_state());
        assert_eq!(carried.cycle.gate, at, "an unrelated mode change sent the cycle back to its first gate");
        let other = GateState {
            policy: Policy { gates: vec!["A".into(), "B".into()], enforce_gates: Vec::new(), nudge_gates: Vec::new() },
            cycle: GateCycle::entering("A"),
            mode: "other".into(),
            ..GateState::default()
        };
        assert_eq!(state.carried_into(other).cycle.gate, "A", "the control: a different gate list starts fresh");
    }

    #[test]
    fn abandoned_is_not_a_done_declaration_that_unlocks_writes() {
        let mut cycle = GateCycle::entering(SCOPE);
        cycle.saw_model_turn("The approach was ABANDONED and the cause is UNKNOWN.");
        assert!(!cycle.has_token(DONE) && !cycle.has_token(KNOWN), "a word holding DONE or KNOWN was taken as one");
        cycle.saw_model_turn("DONE: scope is the parser.");
        assert!(cycle.has_token(DONE), "the control: DONE as a word is a declaration");
    }

    #[test]
    fn a_word_that_contains_an_anchor_does_not_close_the_gate() {
        let mut state = deep_reasoning_state();
        assert!(state.saw_model_turn("The cause is UNKNOWN and the plan ABANDONED.").is_none());
        assert!(state.saw_model_turn("SCOPE_DONE_LATER").is_none());
        assert!(state.saw_model_turn("Scope: DONE.").is_some(), "the control: the anchor as a word closes the gate");
    }

    #[test]
    fn a_layer_with_more_gates_than_anchors_still_reaches_its_last_gate() {
        let gates: Vec<Gate> = ["A", "B", "C", "D", "E", "F", "G"].iter().map(|g| g.to_string()).collect();
        let mut state = GateState {
            policy: Policy { gates: gates.clone(), enforce_gates: Vec::new(), nudge_gates: Vec::new() },
            cycle: GateCycle::entering("A"),
            mode: "long".into(),
            complete: false,
            unlocked: false,
            reported_lock: None,
            plan_hold: false,
        };
        let words = [DONE, KNOWN, VERIFIED, REPORT, REPORT, REPORT];
        for (step, word) in words.iter().enumerate() {
            let moved = state.saw_model_turn(word);
            assert_eq!(
                moved.map(|t| t.to),
                Some(gates[step + 1].clone()),
                "gate {} did not close on {word}, so the session is held there",
                gates[step]
            );
        }
        assert!(state.complete, "the last gate was reached and the cycle is not complete");
    }

    #[test]
    fn there_is_an_anchor_for_every_declared_gate() {
        assert_eq!(ANCHORS.len(), 4);
        assert_eq!(ANCHORS, &[DONE, KNOWN, VERIFIED, REPORT]);
    }

    fn locked_state() -> GateState {
        GateState::new(deep_reasoning(), "deep-reasoning")
    }

    #[test]
    fn an_enforced_gate_with_no_done_is_reported_locked_once() {
        let mut state = locked_state();
        let first = state.poll_lock().expect("SCOPE with no DONE is locked");
        match first {
            LockChange::Engaged(lock) => {
                assert_eq!(lock.gate, SCOPE);
                assert_eq!(lock.reason, NO_DONE_DECLARATION);
                assert_eq!(lock.held_by, "system");
            }
            other => panic!("expected an engage, got {other:?}"),
        }
        assert_eq!(
            state.poll_lock(),
            None,
            "the same lock was reported twice, so every refused call would write an event"
        );
    }

    #[test]
    fn a_done_declaration_releases_the_scope_lock() {
        let mut state = locked_state();
        assert!(state.poll_lock().is_some());
        state.saw_model_turn("DONE = the parser accepts an empty file.");
        assert_eq!(
            state.poll_lock(),
            Some(LockChange::Released {
                gate: SCOPE.to_string(),
                reason: DONE_DECLARED,
            })
        );
    }

    #[test]
    fn unlock_releases_it_as_the_operators_doing() {
        let mut state = locked_state();
        assert!(state.poll_lock().is_some());
        let _ = state.unlock("s_test");
        assert_eq!(
            state.poll_lock(),
            Some(LockChange::Released {
                gate: SCOPE.to_string(),
                reason: OPERATOR_RELEASED,
            })
        );
    }

    #[test]
    fn a_modeless_session_never_locks() {
        let mut state = GateState::default();
        assert_eq!(state.poll_lock(), None);
        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        assert_eq!(state.poll_lock(), None);
    }

    #[test]
    fn a_nudged_gate_never_locks_either() {
        let mut state = locked_state();
        state.saw_model_turn("DONE = something.");
        while state.poll_lock().is_some() {}
        assert_eq!(state.gate(), INTEL);
        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        assert_eq!(
            state.poll_lock(),
            None,
            "a nudged gate reported a lock it does not have"
        );
    }

    #[test]
    fn an_unverified_write_locks_verify_and_verifying_releases_it() {
        let mut state = locked_state();
        for token in [
            "DONE = ship it.",
            "KNOWN: it builds.",
            "VERIFIED: tests pass.",
        ] {
            state.saw_model_turn(token);
            while state.poll_lock().is_some() {}
        }
        assert_eq!(state.gate(), VERIFY);
        state.saw_model_turn("DONE = the fix is verified.");
        while state.poll_lock().is_some() {}

        state.saw_tool_call(ActionClass::Write, Some("a.rs"));
        assert_eq!(
            state.poll_lock(),
            Some(LockChange::Engaged(Lock {
                gate: VERIFY.to_string(),
                reason: VERIFICATION_REQUIRED,
                held_by: "system",
            }))
        );
        state.saw_tool_call(ActionClass::Verification, None);
        assert_eq!(
            state.poll_lock(),
            Some(LockChange::Released {
                gate: VERIFY.to_string(),
                reason: VERIFICATION_PASSED,
            })
        );
    }

    #[test]
    fn the_payloads_carry_what_the_schema_requires() {
        let engaged = LockChange::Engaged(Lock {
            gate: SCOPE.to_string(),
            reason: NO_DONE_DECLARATION,
            held_by: "system",
        });
        let payload = engaged.payload();
        for field in ["gate", "reason", "held_by"] {
            assert!(payload.contains_key(field), "lock_engaged needs `{field}`");
        }
        let released = LockChange::Released {
            gate: SCOPE.to_string(),
            reason: DONE_DECLARED,
        };
        let payload = released.payload();
        assert!(payload.contains_key("gate") && payload.contains_key("reason"));
        assert!(
            !payload.contains_key("held_by"),
            "held_by does not belong on lock_released, and an unknown field is refused"
        );
    }
}
