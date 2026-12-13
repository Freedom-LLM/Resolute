pub const COMPACTED_EVENT: &str = "context_compacted";

pub fn footer(from_seq: u64, to_seq: u64) -> String {
    format!("[compacted from seqs {from_seq}-{to_seq}, retrievable via Retrieve tool]")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub from_seq: u64,
    pub to_seq: u64,
    pub text: String,
}

impl Summary {
    pub fn new(from_seq: u64, to_seq: u64, text: impl Into<String>) -> Summary {
        Summary {
            from_seq,
            to_seq,
            text: text.into(),
        }
    }

    pub fn render(&self) -> String {
        format!("{}\n{}", self.text, footer(self.from_seq, self.to_seq))
    }
}

pub fn compactable(is_stub: bool, is_pinned: bool) -> bool {
    !is_stub && !is_pinned
}

pub const THRASH_REFILL_TURNS: u32 = 5;
pub const THRASH_OCCURRENCES: u32 = 3;

pub fn thrashing_warning(occurrences: u32, turns: u32) -> String {
    format!(
        "Context compaction has fired {occurrences} times within {turns} turns. The context is \
         refilling as fast as it is being compacted; consider a smaller pin budget with context_management.pin_share, a tighter \
         retrieval budget, or a larger model window. The manual explains the procedure under \"Pinning\"."
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThrashDetector {
    fired_on: Vec<u32>,
}

impl ThrashDetector {
    pub fn new() -> ThrashDetector {
        ThrashDetector::default()
    }

    pub fn compacted(&mut self, turn: u32) -> Option<String> {
        self.fired_on.push(turn);
        self.fired_on
            .retain(|t| turn.saturating_sub(*t) <= THRASH_REFILL_TURNS);
        if self.fired_on.len() as u32 >= THRASH_OCCURRENCES {
            return Some(thrashing_warning(
                self.fired_on.len() as u32,
                THRASH_REFILL_TURNS,
            ));
        }
        None
    }

    pub fn recent(&self) -> usize {
        self.fired_on.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thrash_advice_names_the_active_pin_share_setting() {
        assert!(thrashing_warning(3, 5).contains("context_management.pin_share"));
    }

    #[test]
    fn a_summary_always_carries_its_footer() {
        let summary = Summary::new(30, 44, "The agent read the config and fixed the parser.");
        let rendered = summary.render();
        assert!(rendered.starts_with("The agent read"));
        assert!(rendered.ends_with("[compacted from seqs 30-44, retrievable via Retrieve tool]"));
    }

    #[test]
    fn the_footer_matches_the_event_payload_range() {
        assert_eq!(
            footer(30, 44),
            "[compacted from seqs 30-44, retrievable via Retrieve tool]"
        );
        assert_eq!(COMPACTED_EVENT, "context_compacted");
    }

    #[test]
    fn stubs_and_pins_are_kept_out_of_the_summarizer() {
        assert!(compactable(false, false), "ordinary prose");
        assert!(!compactable(true, false), "a stub");
        assert!(!compactable(false, true), "a pin");
        assert!(!compactable(true, true));
    }

    #[test]
    fn repeated_compaction_in_a_few_turns_warns_the_operator() {
        let mut detector = ThrashDetector::new();
        assert_eq!(detector.compacted(10), None);
        assert_eq!(detector.compacted(12), None);
        let warning = detector.compacted(14).expect("thrashing");
        assert!(warning.contains("3 times"), "{warning}");
        assert!(warning.contains("refilling"), "{warning}");
    }

    #[test]
    fn compactions_spread_out_over_time_are_not_thrashing() {
        let mut detector = ThrashDetector::new();
        for turn in [1, 20, 40, 60] {
            assert_eq!(detector.compacted(turn), None, "turn {turn}");
        }
        assert_eq!(detector.recent(), 1, "only the latest is in the window");
    }

    #[test]
    fn the_warning_suggests_what_to_change() {
        let warning = thrashing_warning(3, 5);
        assert!(warning.contains("pin budget"), "{warning}");
        assert!(warning.contains("retrieval budget"), "{warning}");
        assert!(warning.contains("window"), "{warning}");
    }

    #[test]
    fn compaction_replaces_tail_content_and_leaves_the_prefix_alone() {
        let mut assembly = super::super::Assembly::new();
        assembly.set(super::super::Slot::System, "daemon");
        assembly.set(super::super::Slot::Memory, "index");
        assembly.set(super::super::Slot::Conversation, "turn 1\nturn 2\nturn 3");
        let prefix = assembly.prefix();

        let summary = Summary::new(1, 2, "turns 1 and 2 summarized");
        assembly.set(
            super::super::Slot::Conversation,
            format!("{}\nturn 3", summary.render()),
        );

        assert_eq!(assembly.prefix(), prefix, "the cached prefix did not move");
        assert!(
            assembly
                .get(super::super::Slot::Conversation)
                .unwrap()
                .contains("retrievable via Retrieve tool"),
            "the agent can see what was compacted"
        );
    }
}
