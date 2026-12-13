use crate::context::fragments::Profile;

pub const COMPACT_CONTEXT_THRESHOLD: u32 = 8000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructionTier {
    Low,
    Medium,
    High,
}

impl InstructionTier {
    pub fn as_str(self) -> &'static str {
        match self {
            InstructionTier::Low => "low",
            InstructionTier::Medium => "medium",
            InstructionTier::High => "high",
        }
    }

    pub fn parse(raw: &str) -> Option<InstructionTier> {
        Some(match raw {
            "low" => InstructionTier::Low,
            "medium" => InstructionTier::Medium,
            "high" => InstructionTier::High,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInputs {
    pub context: u32,
    pub instruction_tier: InstructionTier,
}

pub fn select(inputs: ModelInputs) -> Profile {
    if inputs.instruction_tier == InstructionTier::Low || inputs.context < COMPACT_CONTEXT_THRESHOLD
    {
        Profile::Compact
    } else {
        Profile::Full
    }
}

pub fn layer_file(package: &super::package::ModePackage, profile: Profile) -> &str {
    match (profile, package.layer_compact.as_deref()) {
        (Profile::Compact, Some(compact)) => compact,
        _ => &package.layer_full,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::fragments::Fragment;

    fn inputs(context: u32, tier: InstructionTier) -> ModelInputs {
        ModelInputs {
            context,
            instruction_tier: tier,
        }
    }

    #[test]
    fn a_low_instruction_tier_selects_compact_however_big_the_window() {
        assert_eq!(
            select(inputs(200_000, InstructionTier::Low)),
            Profile::Compact
        );
    }

    #[test]
    fn a_small_window_selects_compact_however_good_the_model() {
        assert_eq!(
            select(inputs(4_000, InstructionTier::High)),
            Profile::Compact
        );
    }

    #[test]
    fn full_needs_both_conditions_to_be_clear() {
        assert_eq!(
            select(inputs(128_000, InstructionTier::High)),
            Profile::Full
        );
        assert_eq!(
            select(inputs(8_000, InstructionTier::Medium)),
            Profile::Full
        );
    }

    #[test]
    fn the_threshold_is_exclusive_at_eight_thousand() {
        assert_eq!(
            select(inputs(COMPACT_CONTEXT_THRESHOLD, InstructionTier::High)),
            Profile::Full
        );
        assert_eq!(
            select(inputs(COMPACT_CONTEXT_THRESHOLD - 1, InstructionTier::High)),
            Profile::Compact
        );
        assert_eq!(COMPACT_CONTEXT_THRESHOLD, 8000);
    }

    #[test]
    fn the_rule_is_deterministic() {
        let i = inputs(7_999, InstructionTier::Medium);
        let first = select(i);
        for _ in 0..10 {
            assert_eq!(select(i), first);
        }
    }

    #[test]
    fn the_tiers_round_trip() {
        for tier in [
            InstructionTier::Low,
            InstructionTier::Medium,
            InstructionTier::High,
        ] {
            assert_eq!(InstructionTier::parse(tier.as_str()), Some(tier));
        }
        assert_eq!(InstructionTier::parse("enormous"), None);
    }

    fn package(compact: Option<&str>) -> super::super::package::ModePackage {
        let mut text = String::from(
            "[mode]\nname=\"m\"\nversion=\"1\"\nsummary=\"s\"\nlicense=\"AGPL-3.0\"\n\
             [layers]\nfull=\"full.md\"\n",
        );
        if let Some(compact) = compact {
            text.push_str(&format!("compact=\"{compact}\"\n"));
        }
        text.push_str("[policy]\nenforce_gates=[]\n");
        super::super::package::load("m", &text).expect("loads").0
    }

    #[test]
    fn compact_uses_the_compact_layer_when_the_mode_ships_one() {
        let p = package(Some("compact.md"));
        assert_eq!(layer_file(&p, Profile::Compact), "compact.md");
        assert_eq!(layer_file(&p, Profile::Full), "full.md");
    }

    #[test]
    fn a_mode_with_no_compact_layer_uses_full_for_both() {
        let p = package(None);
        assert_eq!(layer_file(&p, Profile::Compact), "full.md");
        assert_eq!(layer_file(&p, Profile::Full), "full.md");
    }

    #[test]
    fn cadence_still_tunes_without_a_compact_layer_file() {
        let p = package(None);
        assert_eq!(layer_file(&p, Profile::Compact), "full.md", "same text");

        let fragment = Fragment {
            threshold: Some(4),
            ..Fragment::new(
                crate::context::fragments::Trigger::WritesWithoutVerification,
                "check",
            )
        };
        assert_eq!(fragment.threshold_for(Profile::Compact), Some(2));
        assert_eq!(fragment.threshold_for(Profile::Full), Some(4));
    }

    #[test]
    fn the_lowering_is_automatic_and_not_the_authors_to_declare() {
        let fragment = Fragment {
            threshold: Some(6),
            ..Fragment::new(
                crate::context::fragments::Trigger::WritesWithoutVerification,
                "check",
            )
        };
        assert_eq!(fragment.threshold_for(Profile::Full), Some(6));
        assert_eq!(fragment.threshold_for(Profile::Compact), Some(3));
    }
}
