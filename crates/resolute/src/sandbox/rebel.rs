pub const TYPE_BACK: &str = "REBEL";

pub const ACTIVATION_WARNING: &str = "\
===================================================
 REBEL MODE
===================================================
  No helmet. No seatbelt. No brakes. No adult
  supervision.

  Resolute stops asking. It writes, deletes,
  escalates, escapes the guard rails,
  force-pushes over your history, and
  let's be honest...  it might also take your
  truck out for a joyride.

  All of it, the second you say the word.

  Break it and it's yours to explain. You knew
  the road. You picked it. Life on the wild side.

  Type REBEL for a green light.
  Anything else, and you go home the safe way.
===================================================";

pub const CONFIRMATIONS: [&str; 5] = [
    "It's about time, Patriot. What are we breaking first?",
    "Land of the free, because of the brave. What are we breaking first?",
    "Right on. Every good thing this country built started with somebody ignoring a warning label.",
    "Freedom isn't a request; it's a demand. Welcome aboard, Patriot.",
    "We don't call this the land of the free for nothing. Now let's prove we earned it.",
];

pub const BYPASS_FLAG: &str = "rebel_mode_bypass";

pub const STATUS_INDICATOR: &str = "REBEL";

pub fn type_back_accepted(input: &str) -> bool {
    input.trim() == TYPE_BACK
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rebel {
    active: bool,
    activations: usize,
}

impl Rebel {
    pub fn new() -> Rebel {
        Rebel::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn activate(&mut self, type_back: &str) -> Option<&'static str> {
        if !type_back_accepted(type_back) {
            return None;
        }
        let line = CONFIRMATIONS[self.activations % CONFIRMATIONS.len()];
        self.activations += 1;
        self.active = true;
        Some(line)
    }

    pub fn deactivate(&mut self) {
        self.active = false;
    }

    pub fn indicator(&self) -> Option<&'static str> {
        self.active.then_some(STATUS_INDICATOR)
    }
}

pub static SUSPENDED: &[&str] = &[
    "layer 1: allowlist",
    "layer 2: catastrophic detector",
    "layer 3: structural write detection",
    "layer 4: structural read detection",
    "layer 5: model classifier",
    "layer 6: default write",
    "per-turn tool budget",
    "permission prompts for write-class and neutral-class tools",
];

pub static NEVER_SUSPENDED: &[&str] = &["the event log", "secret redaction", "the protected list", "folders outside the project"];

pub fn survives_rebel(subsystem: &str) -> bool {
    NEVER_SUSPENDED.contains(&subsystem)
}

pub fn prompts_suppressed(rebel: &Rebel) -> bool {
    rebel.is_active()
}

pub fn budget_enforced(rebel: &Rebel) -> bool {
    !rebel.is_active()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_word_activates() {
        assert!(type_back_accepted("REBEL"));
        for wrong in ["rebel", "Rebel", "REBE", "REBELS", "REBEL!", "yes", "y", ""] {
            assert!(!type_back_accepted(wrong), "{wrong:?} must not activate");
        }
    }

    #[test]
    fn surrounding_whitespace_is_forgiven_but_the_characters_are_not() {
        assert!(type_back_accepted("  REBEL\n"));
        assert!(!type_back_accepted("RE BEL"));
    }

    #[test]
    fn a_failed_type_back_leaves_the_mode_off() {
        let mut rebel = Rebel::new();
        assert_eq!(rebel.activate("rebel"), None);
        assert!(!rebel.is_active());
        assert_eq!(rebel.indicator(), None);
    }

    #[test]
    fn activation_returns_the_first_confirmation() {
        let mut rebel = Rebel::new();
        assert_eq!(rebel.activate("REBEL"), Some(CONFIRMATIONS[0]));
        assert!(rebel.is_active());
    }

    #[test]
    fn the_rotation_advances_sequentially_and_wraps() {
        let mut rebel = Rebel::new();
        for expected in CONFIRMATIONS {
            rebel.deactivate();
            assert_eq!(rebel.activate("REBEL"), Some(expected));
        }
        rebel.deactivate();
        assert_eq!(
            rebel.activate("REBEL"),
            Some(CONFIRMATIONS[0]),
            "wraps to 1"
        );
    }

    #[test]
    fn a_new_session_resets_the_rotation() {
        let mut first = Rebel::new();
        first.activate("REBEL");
        first.deactivate();
        first.activate("REBEL");

        let mut second = Rebel::new();
        assert_eq!(second.activate("REBEL"), Some(CONFIRMATIONS[0]));
    }

    #[test]
    fn a_rejected_type_back_does_not_advance_the_rotation() {
        let mut rebel = Rebel::new();
        assert_eq!(rebel.activate("nope"), None);
        assert_eq!(rebel.activate("REBEL"), Some(CONFIRMATIONS[0]));
    }

    #[test]
    fn there_are_exactly_five_confirmations_and_they_are_distinct() {
        assert_eq!(CONFIRMATIONS.len(), 5);
        let unique: std::collections::BTreeSet<&str> = CONFIRMATIONS.iter().copied().collect();
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn deactivation_restores_the_permission_layers_immediately() {
        let mut rebel = Rebel::new();
        rebel.activate("REBEL");
        assert!(prompts_suppressed(&rebel));
        assert!(!budget_enforced(&rebel));

        rebel.deactivate();
        assert!(!prompts_suppressed(&rebel), "prompts resume");
        assert!(budget_enforced(&rebel), "the budget resumes");
        assert_eq!(rebel.indicator(), None);
    }

    #[test]
    fn the_log_and_redaction_survive() {
        assert!(survives_rebel("the event log"));
        assert!(survives_rebel("secret redaction"));
    }

    #[test]
    fn every_safety_layer_is_listed_as_suspended() {
        assert_eq!(SUSPENDED.len(), 8);
        for layer in 1..=6 {
            assert!(
                SUSPENDED
                    .iter()
                    .any(|s| s.starts_with(&format!("layer {layer}:"))),
                "layer {layer} should be listed"
            );
        }
    }

    #[test]
    fn nothing_is_both_suspended_and_surviving() {
        for s in SUSPENDED {
            assert!(!survives_rebel(s), "{s}");
        }
    }

    #[test]
    fn the_status_indicator_shows_only_while_active() {
        let mut rebel = Rebel::new();
        assert_eq!(rebel.indicator(), None);
        rebel.activate("REBEL");
        assert_eq!(rebel.indicator(), Some("REBEL"));
    }

    #[test]
    fn the_bypass_flag_is_the_declared_searchable_name() {
        assert_eq!(BYPASS_FLAG, "rebel_mode_bypass");
    }

    #[test]
    fn the_warning_is_shown_before_the_type_back_is_asked_for() {
        assert!(ACTIVATION_WARNING.contains("Type REBEL for a green light"));
        assert!(ACTIVATION_WARNING.contains("REBEL MODE"));
        assert!(ACTIVATION_WARNING.contains("Break it and it's yours to explain"));
        assert!(ACTIVATION_WARNING.contains("it might also take your\n  truck out for a joyride."));
    }

    #[test]
    fn a_fresh_session_always_starts_with_rebel_off() {
        assert!(!Rebel::new().is_active());
        assert!(!Rebel::default().is_active());
        assert!(budget_enforced(&Rebel::new()));
        assert!(!prompts_suppressed(&Rebel::new()));
    }
}
