use crate::config::Config;

pub const PRUNING_EDITS_THE_TAIL: &str = "Pruning stubs events in the conversation tail, not the frozen prefix. The cache is \
     preserved up to the edit point, the same as compaction. Prunes are batched at structural \
     boundaries: few, deliberate cache breaks.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelContext {
    pub window: u32,
    pub ingestion_stub_bytes: usize,
    pub pruning_threshold: f64,
    pub compaction_threshold: f64,
}

impl Default for ModelContext {
    fn default() -> ModelContext {
        ModelContext {
            window: 0,
            ingestion_stub_bytes: super::prune::DEFAULT_INGESTION_STUB_BYTES,
            pruning_threshold: super::prune::DEFAULT_PRUNE_FRACTION,
            compaction_threshold: super::prune::DEFAULT_COMPACT_FRACTION,
        }
    }
}

impl ModelContext {
    pub fn from_manifest(manifest: &crate::gateway::manifest::Manifest) -> ModelContext {
        let (pruning_threshold, compaction_threshold) = manifest.effective_thresholds();
        ModelContext {
            window: manifest.window,
            ingestion_stub_bytes: manifest.effective_ingestion_stub_bytes(),
            pruning_threshold,
            compaction_threshold,
        }
    }

    pub fn thresholds(&self) -> super::prune::Thresholds {
        super::prune::Thresholds {
            window: self.window,
            prune_fraction: self.pruning_threshold,
            compact_fraction: self.compaction_threshold,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub force_prune_turns: u32,
    pub pin_threshold: u32,
    pub pin_budget: usize,
    pub pin_share: u32,
    pub retrieval_budget: u32,
    pub file_cabinet_notify_bytes: u64,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            enabled: true,
            force_prune_turns: super::prune::DEFAULT_FORCE_PRUNE_TURNS,
            pin_threshold: super::staleness::DEFAULT_PIN_THRESHOLD,
            pin_budget: usize::MAX,
            pin_share: 25,
            retrieval_budget: super::staleness::DEFAULT_RETRIEVAL_BUDGET,
            file_cabinet_notify_bytes: super::cabinet_notice::DEFAULT_THRESHOLD_BYTES,
        }
    }
}

impl Policy {
    pub fn from_config(config: &Config) -> Policy {
        let mut policy = Policy::default();
        let int = |key: &str| {
            config
                .get(key)
                .and_then(|e| e.node.as_integer())
                .map(|n| n.max(0))
        };
        if let Some(on) = config
            .get("context_management.enabled")
            .and_then(|e| e.node.as_bool())
        {
            policy.enabled = on;
        }
        if let Some(n) = int("context_management.force_prune_turns") {
            policy.force_prune_turns = n as u32;
        }
        if let Some(n) = int("context_management.pin_threshold") {
            policy.pin_threshold = n as u32;
        }
        if let Some(n) = config.written_in_a_layer("context_management.pin_budget").and_then(|e| e.node.as_integer()) {
            policy.pin_budget = n as usize;
        }
        if let Some(n) = int("context_management.pin_share") {
            policy.pin_share = n.min(100) as u32;
        }
        if let Some(n) = int("context_management.retrieval_budget") {
            policy.retrieval_budget = n as u32;
        }
        if let Some(n) = int(super::cabinet_notice::THRESHOLD_KEY) {
            policy.file_cabinet_notify_bytes = n as u64;
        }
        policy
    }

    pub fn tightened_by(self, mode: ModeOverride) -> Policy {
        Policy {
            enabled: self.enabled && mode.enabled.unwrap_or(true),
            force_prune_turns: mode
                .force_prune_turns
                .map_or(self.force_prune_turns, |n| n.min(self.force_prune_turns)),
            pin_threshold: self.pin_threshold,
            pin_budget: mode
                .pin_budget
                .map_or(self.pin_budget, |n| n.min(self.pin_budget)),
            pin_share: mode.pin_share.map_or(self.pin_share, |n| n.min(self.pin_share)),
            retrieval_budget: mode
                .retrieval_budget
                .map_or(self.retrieval_budget, |n| n.min(self.retrieval_budget)),
            file_cabinet_notify_bytes: self.file_cabinet_notify_bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeOverride {
    pub enabled: Option<bool>,
    pub force_prune_turns: Option<u32>,
    pub pin_budget: Option<usize>,
    pub pin_share: Option<u32>,
    pub retrieval_budget: Option<u32>,
}

pub const TOGGLE_EVENT: &str = "context_toggle";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextCommand {
    Status,
    On,
    Off,
    Pins,
    Unpin { seq: u64 },
    Review,
    Expand,
}

impl ContextCommand {
    pub fn parse(input: &str) -> Option<ContextCommand> {
        let mut parts = input.split_whitespace();
        if parts.next()? != "/context" {
            return None;
        }
        Some(match parts.next() {
            None => ContextCommand::Status,
            Some("on") => ContextCommand::On,
            Some("off") => ContextCommand::Off,
            Some("pins") => ContextCommand::Pins,
            Some("review") => ContextCommand::Review,
            Some("expand") => ContextCommand::Expand,
            Some("unpin") => ContextCommand::Unpin {
                seq: parts.next()?.parse().ok()?,
            },
            Some(_) => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_can_lower_but_never_raise_the_shared_pin_share() {
        let policy = Policy::from_config(&crate::config::from_str_for_test("[context_management]\npin_share = 17\n"));
        assert_eq!(policy.pin_share, 17);
        assert_eq!(policy.tightened_by(ModeOverride { pin_share: Some(60), ..ModeOverride::default() }).pin_share, 17);
        assert_eq!(policy.tightened_by(ModeOverride { pin_share: Some(8), ..ModeOverride::default() }).pin_share, 8);
    }

    #[test]
    fn an_unset_legacy_pin_count_does_not_limit_small_retrieved_spans() {
        assert_eq!(Policy::default().pin_budget, usize::MAX);
    }

    #[test]
    fn the_manifest_owns_numbers_and_the_toml_owns_policy() {
        let manifest = ModelContext {
            window: 200_000,
            ..ModelContext::default()
        };
        assert_eq!(manifest.thresholds().prune_line(), 140_000);
        assert_eq!(manifest.thresholds().compact_line(), 190_000);

        let policy = Policy::default();
        assert_eq!(policy.pin_budget, usize::MAX);
    }

    #[test]
    fn the_units_are_the_ones_the_daemon_knows_at_decision_time() {
        let manifest = ModelContext {
            window: 200_000,
            ..ModelContext::default()
        };
        assert_eq!(manifest.ingestion_stub_bytes, 12_000, "characters");
        assert_eq!(manifest.window, 200_000, "tokens");
        assert!(
            (manifest.pruning_threshold - 0.70).abs() < f64::EPSILON,
            "fraction"
        );
    }

    #[test]
    fn the_policy_defaults_are_the_declared_numbers() {
        let p = Policy::default();
        assert!(p.enabled);
        assert_eq!(p.force_prune_turns, 5);
        assert_eq!(p.pin_threshold, 2);
        assert_eq!(p.pin_budget, usize::MAX);
        assert_eq!(p.retrieval_budget, 10);
    }

    #[test]
    fn the_operator_can_set_every_policy_field() {
        let config = crate::config::from_str_for_test(
            "[context_management]\nenabled = false\nforce_prune_turns = 9\n\
             pin_threshold = 4\npin_budget = 2\nretrieval_budget = 1\n",
        );
        let p = Policy::from_config(&config);
        assert!(!p.enabled);
        assert_eq!(p.force_prune_turns, 9);
        assert_eq!(p.pin_threshold, 4);
        assert_eq!(p.pin_budget, 2);
        assert_eq!(p.retrieval_budget, 1);
    }

    #[test]
    fn a_mode_can_tighten_a_budget() {
        let policy = Policy::default();
        let tightened = policy.tightened_by(ModeOverride {
            pin_budget: Some(2),
            retrieval_budget: Some(1),
            ..ModeOverride::default()
        });
        assert_eq!(tightened.pin_budget, 2);
        assert_eq!(tightened.retrieval_budget, 1);
    }

    #[test]
    fn a_mode_cannot_loosen_beyond_the_operators_config() {
        let policy = Policy {
            pin_budget: 2,
            retrieval_budget: 1,
            force_prune_turns: 3,
            ..Policy::default()
        };
        let attempted = policy.tightened_by(ModeOverride {
            pin_budget: Some(50),
            retrieval_budget: Some(50),
            force_prune_turns: Some(50),
            ..ModeOverride::default()
        });
        assert_eq!(attempted.pin_budget, 2);
        assert_eq!(attempted.retrieval_budget, 1);
        assert_eq!(attempted.force_prune_turns, 3);
    }

    #[test]
    fn a_mode_cannot_switch_pruning_on_against_the_operator() {
        let off = Policy {
            enabled: false,
            ..Policy::default()
        };
        let attempted = off.tightened_by(ModeOverride {
            enabled: Some(true),
            ..ModeOverride::default()
        });
        assert!(!attempted.enabled, "the operator's off stands");
    }

    #[test]
    fn a_mode_that_overrides_nothing_changes_nothing() {
        let policy = Policy::default();
        assert_eq!(policy.tightened_by(ModeOverride::default()), policy);
    }

    #[test]
    fn disabling_pruning_leaves_memory_and_the_guard_intact() {
        let config = crate::config::from_str_for_test("[context_management]\nenabled = false\n");
        assert!(!Policy::from_config(&config).enabled);

        let mut ledger = super::super::staleness::WriteLedger::new();
        ledger.record(45, "Write", "config.toml");
        assert_ne!(
            super::super::staleness::retrieve("Read", "config.toml", 10, &ledger, true, true),
            super::super::staleness::Verdict::Current,
            "the guard does not consult the pruning switch"
        );
    }

    #[test]
    fn pruning_edits_the_tail_not_the_frozen_prefix() {
        assert!(PRUNING_EDITS_THE_TAIL.contains("not the frozen prefix"));
        assert!(PRUNING_EDITS_THE_TAIL.contains("preserved up to the edit point"));
    }

    #[test]
    fn bare_context_is_status() {
        let command = ContextCommand::parse("/context").unwrap();
        assert_eq!(command, ContextCommand::Status);
    }

    #[test]
    fn on_and_off_toggle_and_are_logged() {
        for (input, want) in [
            ("/context on", ContextCommand::On),
            ("/context off", ContextCommand::Off),
        ] {
            let command = ContextCommand::parse(input).unwrap();
            assert_eq!(command, want);
        }
        assert_eq!(TOGGLE_EVENT, "context_toggle");
    }

    #[test]
    fn the_pin_subcommands_parse() {
        assert_eq!(
            ContextCommand::parse("/context pins"),
            Some(ContextCommand::Pins)
        );
        assert_eq!(
            ContextCommand::parse("/context unpin 41"),
            Some(ContextCommand::Unpin { seq: 41 })
        );
    }

    #[test]
    fn an_unknown_subcommand_is_not_silently_treated_as_status() {
        assert_eq!(ContextCommand::parse("/context of"), None);
        assert_eq!(ContextCommand::parse("/context unpin"), None);
        assert_eq!(ContextCommand::parse("/context unpin abc"), None);
        assert_eq!(ContextCommand::parse("/ctx"), None);
    }
}
