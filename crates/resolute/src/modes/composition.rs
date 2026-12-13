use super::package::ModePackage;

pub const WAITING_MODE_RESOLUTION: &str = "waiting_mode_resolution";

pub const CONFLICT_PROMPT_EVENT: &str = "mode_conflict_prompt";
pub const RESOLUTION_EVENT: &str = "mode_resolution";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlap {
    pub field: String,
    pub target_value: String,
    pub active_value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictPrompt {
    pub target_mode: String,
    pub conflicting_mode: String,
    pub overlapping_fields: Vec<Overlap>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub field: String,
    pub chosen_mode: String,
    pub target_value: String,
    pub active_value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ruling {
    pub field: String,
    pub between: (String, String),
    pub chosen_mode: String,
}

impl Ruling {
    pub fn new(field: &str, a: &str, b: &str, chosen_mode: &str) -> Ruling {
        let between = if a <= b {
            (a.to_string(), b.to_string())
        } else {
            (b.to_string(), a.to_string())
        };
        Ruling {
            field: field.to_string(),
            between,
            chosen_mode: chosen_mode.to_string(),
        }
    }

    pub fn covers(&self, field: &str, a: &str, b: &str) -> bool {
        self.field == field
            && ((self.between.0 == a && self.between.1 == b)
                || (self.between.0 == b && self.between.1 == a))
    }

    pub fn still_applies(&self, active: &[String]) -> bool {
        active.iter().any(|m| m == &self.between.0) && active.iter().any(|m| m == &self.between.1)
    }
}

pub fn prune_rulings(rulings: &mut Vec<Ruling>, active: &[String]) {
    rulings.retain(|ruling| ruling.still_applies(active));
}

pub fn unattended_refusal(prompt: &ConflictPrompt) -> String {
    let fields: Vec<&str> = prompt
        .overlapping_fields
        .iter()
        .map(|o| o.field.as_str())
        .collect();
    format!(
        "Mode `{}` was not activated: it and the active mode `{}` both set {}, and this \
         session has no operator to decide between them. Nothing was changed and no value \
         was guessed. Activate one of the two, or run the session at a terminal where the \
         conflict can be resolved.",
        prompt.target_mode,
        prompt.conflicting_mode,
        fields.join(", ")
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    Activate,
    HardReject {
        conflicting: String,
        message: String,
    },
    NeedsResolution(ConflictPrompt),
}

fn value_of(package: &ModePackage, field: &str) -> Option<String> {
    match field {
        "temperature" => package.sampling.temperature.map(|t| t.to_string()),
        "reasoning_effort" => package.sampling.reasoning_effort.map(str::to_string),
        "per_turn_budget" => package.policy.per_turn_budget.map(|b| b.to_string()),
        "max_turns" => package.policy.max_turns.map(|t| t.to_string()),
        _ => None,
    }
}

pub fn activate(target: &ModePackage, active: &[ModePackage]) -> Activation {
    if let Err(conflicting) = super::package::check_activation(target, active) {
        return Activation::HardReject {
            conflicting: conflicting.name.clone(),
            message: super::package::conflict_message(&target.name, &conflicting.name),
        };
    }

    for other in active {
        let overlapping_fields: Vec<Overlap> = target
            .touched_fields
            .iter()
            .filter(|f| other.touched_fields.contains(f))
            .map(|field| Overlap {
                field: field.clone(),
                target_value: value_of(target, field).unwrap_or_default(),
                active_value: value_of(other, field).unwrap_or_default(),
            })
            .collect();
        if !overlapping_fields.is_empty() {
            return Activation::NeedsResolution(ConflictPrompt {
                target_mode: target.name.clone(),
                conflicting_mode: other.name.clone(),
                overlapping_fields,
            });
        }
    }

    Activation::Activate
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Composed {
    pub enforce_gates: Vec<String>,
    pub nudge_gates: Vec<String>,
    pub failure_recovery: bool,
    pub plan_approval: bool,
    pub sampling: super::package::Sampling,
    pub per_turn_budget: Option<u32>,
    pub max_turns: Option<u32>,
}

fn union_into(out: &mut Vec<String>, items: &[String]) {
    for item in items {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
}

pub fn compose(active: &[ModePackage]) -> Composed {
    decide(active, &[])
}

pub fn decide(active: &[ModePackage], rulings: &[Ruling]) -> Composed {
    let mut composed = Composed::default();
    let mut holder: Vec<(String, String)> = Vec::new();

    for package in active {
        union_into(&mut composed.enforce_gates, &package.policy.enforce_gates);
        union_into(&mut composed.nudge_gates, &package.policy.nudge_gates);
        composed.failure_recovery |= package.policy.failure_recovery;
        composed.plan_approval |= package.policy.plan_approval;

        if let Some(temperature) = package.sampling.temperature
            && takes_the_field(rulings, "temperature", &holder, &package.name) {
                composed.sampling.temperature = Some(temperature);
                claim(&mut holder, "temperature", &package.name);
            }
        if let Some(effort) = package.sampling.reasoning_effort
            && takes_the_field(rulings, "reasoning_effort", &holder, &package.name) {
                composed.sampling.reasoning_effort = Some(effort);
                claim(&mut holder, "reasoning_effort", &package.name);
            }
        if let Some(budget) = package.policy.per_turn_budget {
            composed.per_turn_budget =
                tighter_unless_ruled(composed.per_turn_budget, budget, "per_turn_budget", rulings, &mut holder, &package.name);
        }
        if let Some(turns) = package.policy.max_turns {
            composed.max_turns =
                tighter_unless_ruled(composed.max_turns, turns, "max_turns", rulings, &mut holder, &package.name);
        }
    }
    composed
}

fn tighter_unless_ruled(
    standing: Option<u32>,
    offered: u32,
    field: &str,
    rulings: &[Ruling],
    holder: &mut Vec<(String, String)>,
    challenger: &str,
) -> Option<u32> {
    let ruled = held(holder, field).and_then(|other| ruling_for(rulings, field, other, challenger));
    let takes = match (standing, ruled) {
        (Some(_), Some(chosen)) => chosen == challenger,
        (Some(current), None) => offered < current,
        (None, _) => true,
    };
    if !takes {
        return standing;
    }
    claim(holder, field, challenger);
    Some(offered)
}

fn ruling_for<'r>(
    rulings: &'r [Ruling],
    field: &str,
    holder: &str,
    challenger: &str,
) -> Option<&'r str> {
    rulings
        .iter()
        .find(|r| r.covers(field, holder, challenger))
        .map(|r| r.chosen_mode.as_str())
}

fn held<'h>(holder: &'h [(String, String)], field: &str) -> Option<&'h str> {
    holder
        .iter()
        .find(|(f, _)| f == field)
        .map(|(_, mode)| mode.as_str())
}

fn claim(holder: &mut Vec<(String, String)>, field: &str, mode: &str) {
    match holder.iter_mut().find(|(f, _)| f == field) {
        Some(entry) => entry.1 = mode.to_string(),
        None => holder.push((field.to_string(), mode.to_string())),
    }
}

fn takes_the_field(
    rulings: &[Ruling],
    field: &str,
    holder: &[(String, String)],
    challenger: &str,
) -> bool {
    match held(holder, field) {
        None => true,
        Some(holder) => ruling_for(rulings, field, holder, challenger) == Some(challenger),
    }
}

impl Composed {
    pub fn gate_policy(&self, gates: Vec<String>) -> super::gates::Policy {
        let mut gates = gates;
        for declared in self.enforce_gates.iter().chain(self.nudge_gates.iter()) {
            if !gates.iter().any(|g| g == declared) {
                gates.push(declared.clone());
            }
        }
        super::gates::Policy {
            gates,
            enforce_gates: self.enforce_gates.clone(),
            nudge_gates: self
                .nudge_gates
                .iter()
                .filter(|g| !self.enforce_gates.contains(g))
                .cloned()
                .collect(),
        }
    }
}

pub fn incomplete_declaration_warning(name: &str) -> String {
    format!(
        "Mode `{name}` may have an incomplete touched_fields declaration. Conflict detection \
         may miss overlaps."
    )
}

pub fn declaration_warning(package: &ModePackage) -> Option<String> {
    match package.check_touched_fields(false) {
        Err(super::package::PackageError::IncompleteTouchedFields { .. }) => {
            Some(incomplete_declaration_warning(&package.name))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(name: &str, body: &str) -> ModePackage {
        let text = format!(
            "[mode]\nname=\"{name}\"\nversion=\"1\"\nsummary=\"s\"\nlicense=\"AGPL-3.0\"\n{body}\n\
             [layers]\nfull=\"full.md\"\n"
        );
        super::super::package::load(name, &text).expect("loads").0
    }

    fn gated(name: &str, enforce: &str, nudge: &str) -> ModePackage {
        mode(
            name,
            &format!("[policy]\nenforce_gates={enforce}\nnudge_gates={nudge}"),
        )
    }

    #[test]
    fn a_hard_conflict_refuses_before_any_field_question() {
        let deep_reasoning = gated("deep-reasoning", "[]", "[]");
        let sentinel = mode(
            "sentinel",
            "[policy]\nenforce_gates=[]\n[conflicts]\ndeep-reasoning=[]",
        );
        let Activation::HardReject {
            conflicting,
            message,
        } = activate(&sentinel, std::slice::from_ref(&deep_reasoning))
        else {
            panic!("should hard reject");
        };
        assert_eq!(conflicting, "deep-reasoning");
        assert!(message.contains("/mode off deep-reasoning"), "{message}");
    }

    #[test]
    fn composing_carries_the_sampling_a_mode_declares() {
        let deep_reasoning = mode(
            "deep-reasoning",
            "[policy]\nenforce_gates=[]\n[sampling]\ntemperature=0.2\nreasoning_effort=\"high\"",
        );
        let composed = compose(std::slice::from_ref(&deep_reasoning));
        assert_eq!(composed.sampling.temperature, Some(0.2));
        assert_eq!(composed.sampling.reasoning_effort, Some("high"));
    }

    #[test]
    fn a_turn_limit_composes_to_the_tightest() {
        let short = mode("short", "[policy]\nenforce_gates=[]\nmax_turns=5");
        let long = mode("long", "[policy]\nenforce_gates=[]\nmax_turns=40");
        assert_eq!(compose(&[short.clone(), long.clone()]).max_turns, Some(5));
        assert_eq!(compose(&[long, short]).max_turns, Some(5));
        assert_eq!(compose(&[mode("none", "[policy]\nenforce_gates=[]")]).max_turns, None);
    }

    #[test]
    fn a_per_turn_budget_composes_to_the_tightest() {
        let tight = mode("tight", "[policy]\nenforce_gates=[]\nper_turn_budget=5");
        let loose = mode("loose", "[policy]\nenforce_gates=[]\nper_turn_budget=40");
        assert_eq!(
            compose(&[tight.clone(), loose.clone()]).per_turn_budget,
            Some(5)
        );
        assert_eq!(compose(&[loose, tight]).per_turn_budget, Some(5));
    }

    #[test]
    fn a_mode_declaring_nothing_leaves_sampling_alone() {
        let plain = gated("plain", "[]", "[]");
        let composed = compose(std::slice::from_ref(&plain));
        assert_eq!(composed.sampling.temperature, None);
        assert_eq!(composed.per_turn_budget, None);
    }

    #[test]
    fn no_conflict_and_no_overlap_activates() {
        let a = gated("alpha", "[]", "[]");
        let b = gated("bravo", "[]", "[]");
        assert_eq!(activate(&a, std::slice::from_ref(&b)), Activation::Activate);
    }

    #[test]
    fn overlapping_touched_fields_ask_the_operator() {
        let a = mode(
            "alpha",
            "touched_fields=[\"temperature\"]\n[policy]\nenforce_gates=[]\n[sampling]\ntemperature=0.1",
        );
        let b = mode(
            "bravo",
            "touched_fields=[\"temperature\"]\n[policy]\nenforce_gates=[]\n[sampling]\ntemperature=0.9",
        );
        let Activation::NeedsResolution(prompt) = activate(&a, std::slice::from_ref(&b)) else {
            panic!("should ask");
        };
        assert_eq!(prompt.target_mode, "alpha");
        assert_eq!(prompt.conflicting_mode, "bravo");
        assert_eq!(prompt.overlapping_fields.len(), 1);
        let overlap = &prompt.overlapping_fields[0];
        assert_eq!(overlap.field, "temperature");
        assert_eq!(overlap.target_value, "0.1");
        assert_eq!(overlap.active_value, "0.9");
    }

    #[test]
    fn different_fields_do_not_overlap() {
        let a = mode(
            "alpha",
            "touched_fields=[\"temperature\"]\n[policy]\nenforce_gates=[]\n[sampling]\ntemperature=0.1",
        );
        let b = mode(
            "bravo",
            "touched_fields=[\"per_turn_budget\"]\n[policy]\nenforce_gates=[]\nper_turn_budget=40",
        );
        assert_eq!(activate(&a, std::slice::from_ref(&b)), Activation::Activate);
    }

    fn pair() -> (ModePackage, ModePackage) {
        (
            mode(
                "alpha",
                "touched_fields=[\"temperature\"]\n[policy]\nenforce_gates=[]\n\
                 [sampling]\ntemperature=0.1",
            ),
            mode(
                "bravo",
                "touched_fields=[\"temperature\"]\n[policy]\nenforce_gates=[]\n\
                 [sampling]\ntemperature=0.9",
            ),
        )
    }

    #[test]
    fn a_ruling_decides_which_modes_value_is_used() {
        let (alpha, bravo) = pair();
        let stack = vec![alpha, bravo];
        let for_bravo = Ruling::new("temperature", "alpha", "bravo", "bravo");
        assert_eq!(
            decide(&stack, std::slice::from_ref(&for_bravo))
                .sampling
                .temperature,
            Some(0.9)
        );
        let for_alpha = Ruling::new("temperature", "alpha", "bravo", "alpha");
        assert_eq!(
            decide(&stack, std::slice::from_ref(&for_alpha))
                .sampling
                .temperature,
            Some(0.1)
        );
    }

    #[test]
    fn a_ruling_is_the_same_ruling_whichever_order_the_modes_were_activated_in() {
        let (alpha, bravo) = pair();
        let ruling = Ruling::new("temperature", "bravo", "alpha", "alpha");
        assert_eq!(
            decide(
                &[alpha.clone(), bravo.clone()],
                std::slice::from_ref(&ruling)
            )
            .sampling
            .temperature,
            Some(0.1)
        );
        assert_eq!(
            decide(&[bravo, alpha], std::slice::from_ref(&ruling))
                .sampling
                .temperature,
            Some(0.1)
        );
    }

    #[test]
    fn a_ruling_about_another_field_or_another_pair_decides_nothing_here() {
        let (alpha, bravo) = pair();
        let elsewhere = [
            Ruling::new("reasoning_effort", "alpha", "bravo", "bravo"),
            Ruling::new("temperature", "alpha", "charlie", "charlie"),
        ];
        assert_eq!(
            decide(&[alpha, bravo], &elsewhere).sampling.temperature,
            Some(0.1)
        );
    }

    #[test]
    fn a_ruling_dies_with_either_of_its_modes() {
        let mut rulings = vec![Ruling::new("temperature", "alpha", "bravo", "bravo")];
        prune_rulings(&mut rulings, &["alpha".into(), "bravo".into()]);
        assert_eq!(rulings.len(), 1, "both still active");
        prune_rulings(&mut rulings, &["alpha".into()]);
        assert!(rulings.is_empty(), "bravo went off");
    }

    #[test]
    fn deactivating_the_winner_restores_the_other_modes_value_automatically() {
        let (alpha, bravo) = pair();
        let ruling = vec![Ruling::new("temperature", "alpha", "bravo", "bravo")];
        assert_eq!(
            decide(&[alpha.clone(), bravo], &ruling)
                .sampling
                .temperature,
            Some(0.9)
        );
        assert_eq!(
            decide(std::slice::from_ref(&alpha), &[])
                .sampling
                .temperature,
            Some(0.1)
        );
    }

    #[test]
    fn a_ruling_on_per_turn_budget_beats_the_tighter_of_the_two() {
        let tight = mode(
            "tight",
            "touched_fields=[\"per_turn_budget\"]\n[policy]\nenforce_gates=[]\nper_turn_budget=5",
        );
        let loose = mode(
            "loose",
            "touched_fields=[\"per_turn_budget\"]\n[policy]\nenforce_gates=[]\nper_turn_budget=40",
        );
        let stack = vec![tight, loose];
        assert_eq!(decide(&stack, &[]).per_turn_budget, Some(5), "no ruling");
        let ruling = vec![Ruling::new("per_turn_budget", "tight", "loose", "loose")];
        assert_eq!(decide(&stack, &ruling).per_turn_budget, Some(40));
    }

    #[test]
    fn an_unattended_session_is_told_which_modes_and_which_fields() {
        let Activation::NeedsResolution(prompt) = activate(&pair().0, &[pair().1]) else {
            panic!("should need resolution");
        };
        let said = unattended_refusal(&prompt);
        assert!(said.contains("alpha") && said.contains("bravo"), "{said}");
        assert!(said.contains("temperature"), "{said}");
        assert!(said.contains("no operator"), "{said}");
        assert!(!said.contains("best judgment"), "{said}");
    }

    #[test]
    fn a_mode_that_sets_a_field_without_declaring_it_warns_at_activation() {
        let undeclared = mode(
            "local",
            "[policy]\nenforce_gates=[]\n[sampling]\ntemperature=0.4",
        );
        let warning = declaration_warning(&undeclared).expect("warns");
        assert!(warning.contains("local"), "{warning}");
        assert!(warning.contains("may miss overlaps"), "{warning}");

        assert_eq!(declaration_warning(&pair().0), None);
    }

    #[test]
    fn exclusive_fields_covers_every_field_a_mode_can_set() {
        let all = mode(
            "all",
            "touched_fields=[\"temperature\",\"reasoning_effort\",\"per_turn_budget\",\"max_turns\"]\n\
             [policy]\nenforce_gates=[]\nper_turn_budget=7\nmax_turns=9\n\
             [sampling]\ntemperature=0.3\nreasoning_effort=\"high\"",
        );
        let crate::modes::package::Sampling {
            temperature: _,
            reasoning_effort: _,
        } = all.sampling;
        let declared = ["temperature", "reasoning_effort", "per_turn_budget", "max_turns"];
        assert_eq!(
            super::super::package::EXCLUSIVE_FIELDS,
            &declared,
            "a field was added to the parser and not to EXCLUSIVE_FIELDS"
        );
        for field in super::super::package::EXCLUSIVE_FIELDS {
            assert!(
                value_of(&all, field).is_some(),
                "{field} has no value reader"
            );
        }
        assert_eq!(value_of(&all, "invented"), None);
    }

    #[test]
    fn the_event_names_are_the_declared_strings() {
        assert_eq!(CONFLICT_PROMPT_EVENT, "mode_conflict_prompt");
        assert!(
            crate::events::lookup(RESOLUTION_EVENT).is_some(),
            "`{RESOLUTION_EVENT}` is not a declared event type"
        );
        assert_eq!(WAITING_MODE_RESOLUTION, "waiting_mode_resolution");
    }

    #[test]
    fn enforce_gates_union_across_modes() {
        let a = gated("alpha", "[\"SCOPE\"]", "[]");
        let b = gated("bravo", "[\"VERIFY\"]", "[]");
        let composed = compose(&[a, b]);
        assert_eq!(composed.enforce_gates, vec!["SCOPE", "VERIFY"]);
    }

    #[test]
    fn redundant_enforcement_is_harmless() {
        let a = gated("alpha", "[\"SCOPE\"]", "[]");
        let b = gated("bravo", "[\"SCOPE\"]", "[]");
        assert_eq!(compose(&[a, b]).enforce_gates, vec!["SCOPE"]);
    }

    #[test]
    fn no_mode_can_soften_anothers_hard_gate() {
        let strict = gated("strict", "[\"SCOPE\"]", "[]");
        let lax = gated("lax", "[]", "[\"SCOPE\"]");
        let policy = compose(&[strict, lax]).gate_policy(vec!["SCOPE".into()]);
        assert_eq!(
            policy.enforcement("SCOPE"),
            super::super::gates::Enforcement::Enforced
        );
    }

    #[test]
    fn booleans_union_with_true_winning() {
        let on = mode("on", "[policy]\nenforce_gates=[]\nplan_approval=true");
        let off = mode("off", "[policy]\nenforce_gates=[]\nplan_approval=false");
        assert!(compose(&[on.clone(), off.clone()]).plan_approval);
        assert!(compose(&[off, on]).plan_approval, "order does not matter");
    }

    #[test]
    fn failure_recovery_is_on_when_any_mode_leaves_it_on() {
        let default_on = gated("a", "[]", "[]");
        let disabled = mode("b", "[policy]\nenforce_gates=[]\nfailure_recovery=false");
        assert!(compose(&[default_on, disabled]).failure_recovery);
    }

    #[test]
    fn every_mode_disabling_a_boolean_leaves_it_off() {
        let a = mode("a", "[policy]\nenforce_gates=[]\nfailure_recovery=false");
        let b = mode("b", "[policy]\nenforce_gates=[]\nfailure_recovery=false");
        assert!(!compose(&[a, b]).failure_recovery);
    }

    #[test]
    fn composing_nothing_enforces_nothing() {
        let composed = compose(&[]);
        assert!(composed.enforce_gates.is_empty());
        assert!(!composed.plan_approval);
    }

    #[test]
    fn nudge_gates_fire_independently_alongside_enforced_ones() {
        let a = gated("alpha", "[\"SCOPE\"]", "[\"INTEL\"]");
        let b = gated("bravo", "[]", "[\"ATTACK\"]");
        let policy =
            compose(&[a, b]).gate_policy(vec!["SCOPE".into(), "INTEL".into(), "ATTACK".into()]);
        assert_eq!(
            policy.enforcement("INTEL"),
            super::super::gates::Enforcement::Nudged
        );
        assert_eq!(
            policy.enforcement("ATTACK"),
            super::super::gates::Enforcement::Nudged
        );
    }

    #[test]
    fn a_local_mode_with_a_thin_declaration_warns_rather_than_being_refused() {
        let warning = incomplete_declaration_warning("mine");
        assert!(warning.contains("mine"), "{warning}");
        assert!(warning.contains("may miss overlaps"), "{warning}");
    }
}
