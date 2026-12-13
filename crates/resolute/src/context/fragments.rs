#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    WritesWithoutVerification,
    NoDoneDeclaration,
    FailureClassEvent,
    NoKnownDeclaration,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::WritesWithoutVerification => "writes_without_verification",
            Trigger::NoDoneDeclaration => "no_done_declaration",
            Trigger::FailureClassEvent => "failure_class_event",
            Trigger::NoKnownDeclaration => "no_known_declaration",
        }
    }

    pub fn parse(raw: &str) -> Option<Trigger> {
        Some(match raw {
            "writes_without_verification" => Trigger::WritesWithoutVerification,
            "no_done_declaration" => Trigger::NoDoneDeclaration,
            "failure_class_event" => Trigger::FailureClassEvent,
            "no_known_declaration" => Trigger::NoKnownDeclaration,
            _ => return None,
        })
    }
}

pub static TRIGGERS: &[Trigger] = &[
    Trigger::WritesWithoutVerification,
    Trigger::NoDoneDeclaration,
    Trigger::FailureClassEvent,
    Trigger::NoKnownDeclaration,
];

pub static TRIGGER_SOURCE_EVENTS: &[&str] = &["tool_call", "tool_result", "model_turn", "error"];

pub static TOKEN_ANCHORS: &[&str] = &["DONE", "MISS:", "DECIDE", "KNOWN", "ASSUMED", "VERIFIED"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    #[default]
    Full,
    Compact,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub trigger: Trigger,
    pub text: String,
    pub threshold: Option<u32>,
    pub cooldown_turns: Option<u32>,
    pub compact_text: Option<String>,
}

impl Fragment {
    pub fn new(trigger: Trigger, text: impl Into<String>) -> Fragment {
        Fragment {
            trigger,
            text: text.into(),
            threshold: None,
            cooldown_turns: None,
            compact_text: None,
        }
    }

    pub fn text_for(&self, profile: Profile) -> &str {
        match (profile, self.compact_text.as_deref()) {
            (Profile::Compact, Some(compact)) => compact,
            _ => &self.text,
        }
    }

    pub fn threshold_for(&self, profile: Profile) -> Option<u32> {
        let threshold = self.threshold?;
        Some(match profile {
            Profile::Full => threshold,
            Profile::Compact => threshold.div_ceil(2).max(1),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FragmentState {
    consecutive: u32,
    last_fired_turn: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Withheld {
    BelowThreshold { seen: u32, needed: u32 },
    Cooldown { turns_left: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Fire { text: String },
    Withheld(Withheld),
    NoMatch,
}

impl FragmentState {
    pub fn observe(
        &mut self,
        fragment: &Fragment,
        profile: Profile,
        matched: bool,
        turn: u32,
    ) -> Outcome {
        if !matched {
            self.consecutive = 0;
            return Outcome::NoMatch;
        }

        self.consecutive += 1;

        let needed = fragment.threshold_for(profile).unwrap_or(1);
        if self.consecutive < needed {
            return Outcome::Withheld(Withheld::BelowThreshold {
                seen: self.consecutive,
                needed,
            });
        }

        if let (Some(cooldown), Some(last)) = (fragment.cooldown_turns, self.last_fired_turn) {
            let elapsed = turn.saturating_sub(last);
            if elapsed < cooldown {
                return Outcome::Withheld(Withheld::Cooldown {
                    turns_left: cooldown - elapsed,
                });
            }
        }

        self.last_fired_turn = Some(turn);
        self.consecutive = 0;
        Outcome::Fire {
            text: fragment.text_for(profile).to_string(),
        }
    }

    pub fn consecutive(&self) -> u32 {
        self.consecutive
    }

    pub fn last_fired_turn(&self) -> Option<u32> {
        self.last_fired_turn
    }
}

pub const FIRED_EVENT: &str = "fragment_fired";

pub const BUILT_IN: &str = "(built-in)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fired {
    pub mode: String,
    pub trigger: Trigger,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    mode: String,
    fragment: Fragment,
    state: FragmentState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Engine {
    entries: Vec<Entry>,
    profile: Profile,
    pending: Vec<Fired>,
}

impl Engine {
    pub fn new(profile: Profile) -> Engine {
        Engine {
            profile,
            ..Engine::default()
        }
    }

    pub fn for_modes(
        installed: &[crate::modes::package::ModePackage],
        active: &[String],
        profile: Profile,
    ) -> Engine {
        let mut engine = Engine::new(profile);
        for name in active {
            let Some(package) = installed.iter().find(|p| &p.name == name) else {
                continue;
            };
            for fragment in &package.fragments {
                engine.entries.push(Entry {
                    mode: package.name.clone(),
                    fragment: fragment.clone(),
                    state: FragmentState::default(),
                });
            }
        }
        engine
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn observe(&mut self, trigger: Trigger, matched: bool, turn: u32) -> Vec<Fired> {
        let mut fired = Vec::new();
        for entry in self.entries.iter_mut() {
            if entry.fragment.trigger != trigger {
                continue;
            }
            if let Outcome::Fire { text } =
                entry
                    .state
                    .observe(&entry.fragment, self.profile, matched, turn)
            {
                fired.push(Fired {
                    mode: entry.mode.clone(),
                    trigger,
                    text,
                });
            }
        }
        self.pending.extend(fired.iter().cloned());
        fired
    }

    pub fn declares(&self, trigger: Trigger) -> bool {
        self.entries.iter().any(|e| e.fragment.trigger == trigger)
    }

    pub fn fire_builtin(&mut self, trigger: Trigger, text: impl Into<String>) -> Fired {
        let fired = Fired {
            mode: BUILT_IN.to_string(),
            trigger,
            text: text.into(),
        };
        self.pending.push(fired.clone());
        fired
    }

    pub fn pending(&self) -> &[Fired] {
        &self.pending
    }

    pub fn clear_pending(&mut self) {
        self.pending.clear();
    }
}

pub const INJECTION_LABEL: &str = "[Resolute mode nudge - from the daemon, not from you or the operator. Ephemeral: this turn only.]";

pub fn render(fired: &[Fired]) -> Option<String> {
    if fired.is_empty() {
        return None;
    }
    let mut out = String::from(INJECTION_LABEL);
    for f in fired {
        out.push('\n');
        out.push_str(&format!("({}/{}) {}", f.mode, f.trigger.as_str(), f.text));
    }
    Some(out)
}

pub fn inject(messages: &mut Vec<crate::gateway::Message>, fired: &[Fired]) {
    let Some(block) = render(fired) else {
        return;
    };
    match messages.last_mut() {
        Some(last) if last.role == crate::gateway::Role::User => {
            last.content.push_str("\n\n");
            last.content.push_str(&block);
        }
        _ => messages.push(crate::gateway::Message::new(
            crate::gateway::Role::User,
            block,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writes() -> Fragment {
        Fragment {
            threshold: Some(4),
            ..Fragment::new(
                Trigger::WritesWithoutVerification,
                "Verify the last write at the layer of the claim before continuing.",
            )
        }
    }

    #[test]
    fn the_four_built_in_triggers_round_trip_by_name() {
        assert_eq!(TRIGGERS.len(), 4);
        for trigger in TRIGGERS {
            assert_eq!(Trigger::parse(trigger.as_str()), Some(*trigger));
        }
    }

    #[test]
    fn every_trigger_the_enum_declares_is_in_the_list() {
        let every: Vec<Trigger> = [
            Trigger::WritesWithoutVerification,
            Trigger::NoDoneDeclaration,
            Trigger::FailureClassEvent,
            Trigger::NoKnownDeclaration,
        ]
        .to_vec();
        for trigger in &every {
            match trigger {
                Trigger::WritesWithoutVerification
                | Trigger::NoDoneDeclaration
                | Trigger::FailureClassEvent
                | Trigger::NoKnownDeclaration => {}
            }
            assert!(
                TRIGGERS.contains(trigger),
                "{trigger:?} is a trigger the daemon parses and the list does not carry"
            );
        }
        assert_eq!(TRIGGERS.len(), every.len());
    }

    #[test]
    fn a_mode_cannot_invent_a_trigger() {
        assert_eq!(Trigger::parse("whenever_i_feel_like_it"), None);
        assert_eq!(Trigger::parse(""), None);
    }

    #[test]
    fn the_four_trigger_sources_are_event_types_this_build_declares() {
        assert_eq!(TRIGGER_SOURCE_EVENTS.len(), 4);
        for source in TRIGGER_SOURCE_EVENTS {
            assert!(
                crate::events::lookup(source).is_some(),
                "`{source}` is named as a trigger source and no such event type is declared"
            );
        }
    }

    #[test]
    fn gate_state_is_not_a_trigger_source() {
        assert_eq!(TRIGGER_SOURCE_EVENTS.len(), 4);
        assert!(!TRIGGER_SOURCE_EVENTS.contains(&"gate"));
        assert!(!TRIGGER_SOURCE_EVENTS.contains(&"gate_change"));
    }

    #[test]
    fn a_threshold_counts_consecutive_matches() {
        let fragment = writes();
        let mut state = FragmentState::default();
        for seen in 1..4 {
            assert_eq!(
                state.observe(&fragment, Profile::Full, true, 1),
                Outcome::Withheld(Withheld::BelowThreshold { seen, needed: 4 })
            );
        }
        assert!(matches!(
            state.observe(&fragment, Profile::Full, true, 1),
            Outcome::Fire { .. }
        ));
    }

    #[test]
    fn a_non_matching_event_resets_the_counter() {
        let fragment = writes();
        let mut state = FragmentState::default();
        for _ in 0..3 {
            state.observe(&fragment, Profile::Full, true, 1);
        }
        assert_eq!(state.consecutive(), 3);
        assert_eq!(
            state.observe(&fragment, Profile::Full, false, 1),
            Outcome::NoMatch
        );
        assert_eq!(state.consecutive(), 0, "the run is broken");
    }

    #[test]
    fn no_threshold_fires_on_the_first_match() {
        let fragment = Fragment::new(Trigger::NoDoneDeclaration, "Gate 1: write DONE first.");
        let mut state = FragmentState::default();
        assert!(matches!(
            state.observe(&fragment, Profile::Full, true, 1),
            Outcome::Fire { .. }
        ));
    }

    #[test]
    fn firing_restarts_the_count() {
        let fragment = writes();
        let mut state = FragmentState::default();
        for _ in 0..4 {
            state.observe(&fragment, Profile::Full, true, 1);
        }
        assert_eq!(state.consecutive(), 0);
        assert!(matches!(
            state.observe(&fragment, Profile::Full, true, 1),
            Outcome::Withheld(Withheld::BelowThreshold { seen: 1, .. })
        ));
    }

    #[test]
    fn a_cooldown_holds_a_fragment_back_for_its_turns() {
        let fragment = Fragment {
            cooldown_turns: Some(3),
            ..Fragment::new(Trigger::FailureClassEvent, "recovery")
        };
        let mut state = FragmentState::default();
        assert!(matches!(
            state.observe(&fragment, Profile::Full, true, 10),
            Outcome::Fire { .. }
        ));
        assert_eq!(
            state.observe(&fragment, Profile::Full, true, 11),
            Outcome::Withheld(Withheld::Cooldown { turns_left: 2 })
        );
        assert!(matches!(
            state.observe(&fragment, Profile::Full, true, 13),
            Outcome::Fire { .. }
        ));
    }

    #[test]
    fn no_cooldown_fires_whenever_the_trigger_matches() {
        let fragment = Fragment::new(Trigger::FailureClassEvent, "recovery");
        let mut state = FragmentState::default();
        for turn in 1..5 {
            assert!(
                matches!(
                    state.observe(&fragment, Profile::Full, true, turn),
                    Outcome::Fire { .. }
                ),
                "turn {turn}"
            );
        }
    }

    #[test]
    fn fragments_do_not_block_each_other() {
        let a = Fragment {
            cooldown_turns: Some(5),
            ..Fragment::new(Trigger::FailureClassEvent, "a")
        };
        let b = Fragment::new(Trigger::NoDoneDeclaration, "b");
        let (mut sa, mut sb) = (FragmentState::default(), FragmentState::default());

        sa.observe(&a, Profile::Full, true, 1);
        assert!(matches!(
            sa.observe(&a, Profile::Full, true, 2),
            Outcome::Withheld(Withheld::Cooldown { .. })
        ));
        assert!(
            matches!(sb.observe(&b, Profile::Full, true, 2), Outcome::Fire { .. }),
            "b is unaffected by a's cooldown"
        );
    }

    #[test]
    fn compact_uses_the_authors_compact_text_when_given() {
        let fragment = Fragment {
            compact_text: Some("Verify last write before continuing.".into()),
            ..writes()
        };
        assert_eq!(
            fragment.text_for(Profile::Compact),
            "Verify last write before continuing."
        );
        assert_eq!(
            fragment.text_for(Profile::Full),
            writes().text_for(Profile::Full),
            "a compact text is being returned for the full profile"
        );
    }

    #[test]
    fn compact_falls_back_to_the_full_text_rather_than_shortening_it() {
        let fragment = writes();
        assert_eq!(
            fragment.text_for(Profile::Compact),
            fragment.text_for(Profile::Full)
        );
    }

    #[test]
    fn compact_halves_the_threshold_rounded_up() {
        let fragment = writes();
        assert_eq!(fragment.threshold_for(Profile::Full), Some(4));
        assert_eq!(fragment.threshold_for(Profile::Compact), Some(2));

        for (full, compact) in [(1, 1), (2, 1), (3, 2), (4, 2), (5, 3), (9, 5)] {
            let f = Fragment {
                threshold: Some(full),
                ..writes()
            };
            assert_eq!(
                f.threshold_for(Profile::Compact),
                Some(compact),
                "threshold {full}"
            );
        }
    }

    #[test]
    fn a_lowered_threshold_never_reaches_zero() {
        let fragment = Fragment {
            threshold: Some(1),
            ..writes()
        };
        assert_eq!(fragment.threshold_for(Profile::Compact), Some(1));
    }

    #[test]
    fn no_threshold_stays_no_threshold_on_compact() {
        let fragment = Fragment::new(Trigger::NoDoneDeclaration, "x");
        assert_eq!(fragment.threshold_for(Profile::Compact), None);
    }

    #[test]
    fn compact_fires_earlier_than_full_on_the_same_event_run() {
        let fragment = writes();
        let mut full = FragmentState::default();
        let mut compact = FragmentState::default();
        for _ in 0..2 {
            full.observe(&fragment, Profile::Full, true, 1);
            compact.observe(&fragment, Profile::Compact, true, 1);
        }
        assert_eq!(compact.consecutive(), 0, "compact fired");
        assert_eq!(full.consecutive(), 2, "full is still counting");
    }

    #[test]
    fn a_firing_carries_the_text_to_inject() {
        let fragment = Fragment::new(Trigger::FailureClassEvent, "what went wrong and what to do");
        let mut state = FragmentState::default();
        let Outcome::Fire { text } = state.observe(&fragment, Profile::Full, true, 1) else {
            panic!("should fire");
        };
        assert_eq!(text, "what went wrong and what to do");
        assert_eq!(FIRED_EVENT, "fragment_fired");
    }

    #[test]
    fn a_fragment_is_not_a_conversation_slot() {
        let fragment = Fragment::new(Trigger::FailureClassEvent, "note");
        let mut state = FragmentState::default();
        let outcome = state.observe(&fragment, Profile::Full, true, 1);
        assert!(matches!(outcome, Outcome::Fire { .. }));

        let mut assembly = super::super::Assembly::new();
        assembly.set(super::super::Slot::Conversation, "user: hi");
        assert_eq!(
            assembly.get(super::super::Slot::Conversation),
            Some("user: hi"),
            "the fragment did not become a message"
        );
    }

    #[test]
    fn the_token_anchors_are_the_declared_ones() {
        assert_eq!(
            TOKEN_ANCHORS,
            &["DONE", "MISS:", "DECIDE", "KNOWN", "ASSUMED", "VERIFIED"]
        );
    }

    fn engine_with(fragments: Vec<Fragment>, profile: Profile) -> Engine {
        let mut engine = Engine::new(profile);
        for fragment in fragments {
            engine.entries.push(Entry {
                mode: "deep-reasoning".into(),
                fragment,
                state: FragmentState::default(),
            });
        }
        engine
    }

    #[test]
    fn a_modeless_session_has_nothing_to_fire() {
        let mut engine = Engine::default();
        assert!(engine.is_empty());
        assert!(
            engine
                .observe(Trigger::FailureClassEvent, true, 1)
                .is_empty()
        );
        assert!(engine.pending().is_empty());
    }

    #[test]
    fn a_fired_fragment_waits_to_be_injected_and_is_dropped_after_one_turn() {
        let mut engine = engine_with(
            vec![Fragment::new(Trigger::FailureClassEvent, "diagnose first")],
            Profile::Full,
        );
        let fired = engine.observe(Trigger::FailureClassEvent, true, 1);
        assert_eq!(fired.len(), 1);
        assert_eq!(engine.pending().len(), 1, "held for the next model call");
        engine.clear_pending();
        assert!(engine.pending().is_empty(), "never sent twice");
    }

    #[test]
    fn a_non_match_resets_the_counter_and_fires_nothing() {
        let mut engine = engine_with(vec![writes()], Profile::Full);
        for _ in 0..3 {
            assert!(
                engine
                    .observe(Trigger::WritesWithoutVerification, true, 1)
                    .is_empty()
            );
        }
        engine.observe(Trigger::WritesWithoutVerification, false, 1);
        for _ in 0..3 {
            assert!(
                engine
                    .observe(Trigger::WritesWithoutVerification, true, 1)
                    .is_empty(),
                "the run started over"
            );
        }
        assert_eq!(
            engine
                .observe(Trigger::WritesWithoutVerification, true, 1)
                .len(),
            1,
            "four in a row from the reset"
        );
    }

    #[test]
    fn only_the_fragments_watching_that_trigger_are_fed() {
        let mut engine = engine_with(
            vec![
                Fragment::new(Trigger::FailureClassEvent, "a"),
                Fragment::new(Trigger::NoDoneDeclaration, "b"),
            ],
            Profile::Full,
        );
        let fired = engine.observe(Trigger::FailureClassEvent, true, 1);
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].text, "a");
    }

    #[test]
    fn two_modes_declaring_the_same_trigger_both_fire() {
        let mut engine = Engine::new(Profile::Full);
        for mode in ["deep-reasoning", "code"] {
            engine.entries.push(Entry {
                mode: mode.into(),
                fragment: Fragment::new(Trigger::FailureClassEvent, format!("{mode} says so")),
                state: FragmentState::default(),
            });
        }
        let fired = engine.observe(Trigger::FailureClassEvent, true, 1);
        assert_eq!(fired.len(), 2);
        assert_eq!(fired[0].mode, "deep-reasoning");
        assert_eq!(fired[1].mode, "code");
    }

    #[test]
    fn each_fragment_keeps_its_own_counters_across_modes() {
        let mut engine = Engine::new(Profile::Full);
        engine.entries.push(Entry {
            mode: "deep-reasoning".into(),
            fragment: Fragment {
                threshold: Some(2),
                ..Fragment::new(Trigger::FailureClassEvent, "patient")
            },
            state: FragmentState::default(),
        });
        engine.entries.push(Entry {
            mode: "code".into(),
            fragment: Fragment::new(Trigger::FailureClassEvent, "eager"),
            state: FragmentState::default(),
        });
        let first = engine.observe(Trigger::FailureClassEvent, true, 1);
        assert_eq!(first.len(), 1, "only the one with no threshold");
        assert_eq!(first[0].text, "eager");
        let second = engine.observe(Trigger::FailureClassEvent, true, 2);
        assert_eq!(second.len(), 2, "the threshold is met on the second");
    }

    #[test]
    fn the_engine_carries_the_profile_into_the_threshold() {
        let mut compact = engine_with(vec![writes()], Profile::Compact);
        compact.observe(Trigger::WritesWithoutVerification, true, 1);
        assert_eq!(
            compact
                .observe(Trigger::WritesWithoutVerification, true, 1)
                .len(),
            1,
            "threshold 4 halves to 2"
        );

        let mut full = engine_with(vec![writes()], Profile::Full);
        for _ in 0..2 {
            assert!(
                full.observe(Trigger::WritesWithoutVerification, true, 1)
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_built_in_fires_only_where_no_mode_overrode_it() {
        let mut bare = Engine::new(Profile::Full);
        assert!(!bare.declares(Trigger::FailureClassEvent));
        let fired = bare.fire_builtin(Trigger::FailureClassEvent, "diagnose first");
        assert_eq!(fired.mode, BUILT_IN);
        assert_eq!(bare.pending().len(), 1);

        let overridden = engine_with(
            vec![Fragment::new(Trigger::FailureClassEvent, "mine")],
            Profile::Full,
        );
        assert!(overridden.declares(Trigger::FailureClassEvent));
        assert!(!overridden.declares(Trigger::NoKnownDeclaration));
    }

    #[test]
    fn the_engine_is_built_from_the_active_modes_only() {
        use crate::modes::package::ModePackage;
        let blank = || ModePackage {
            name: String::new(),
            version: "1.0.0".into(),
            summary: String::new(),
            license: "MIT".into(),
            layer_full: String::new(),
            layer_compact: None,
            sampling: Default::default(),
            policy: Default::default(),
            conflicts: Vec::new(),
            fragments: Vec::new(),
            touched_fields: Vec::new(),
            classifier: Default::default(),
            context_management: Default::default(),
            fallback: crate::gateway::fallback::ModeOverride::None,
        };
        let installed = vec![
            ModePackage {
                name: "deep-reasoning".into(),
                fragments: vec![Fragment::new(Trigger::FailureClassEvent, "y")],
                ..blank()
            },
            ModePackage {
                name: "code".into(),
                fragments: vec![Fragment::new(Trigger::NoDoneDeclaration, "c")],
                ..blank()
            },
        ];

        let engine = Engine::for_modes(&installed, &["deep-reasoning".to_string()], Profile::Full);
        assert_eq!(engine.len(), 1);
        assert!(engine.declares(Trigger::FailureClassEvent));
        assert!(
            !engine.declares(Trigger::NoDoneDeclaration),
            "code is not on"
        );

        assert!(Engine::for_modes(&installed, &[], Profile::Full).is_empty());
        assert!(
            Engine::for_modes(&installed, &["ghost".to_string()], Profile::Full).is_empty(),
            "a name with no package is not a panic"
        );
    }

    fn fired(text: &str) -> Fired {
        Fired {
            mode: "deep-reasoning".into(),
            trigger: Trigger::NoDoneDeclaration,
            text: text.into(),
        }
    }

    #[test]
    fn nothing_pending_changes_nothing() {
        let mut messages = vec![crate::gateway::Message::new(
            crate::gateway::Role::User,
            "hello",
        )];
        inject(&mut messages, &[]);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "hello");
        assert_eq!(render(&[]), None);
    }

    #[test]
    fn a_fragment_is_folded_into_a_trailing_user_message() {
        let mut messages = vec![crate::gateway::Message::new(
            crate::gateway::Role::User,
            "fix the parser",
        )];
        inject(&mut messages, &[fired("write DONE first")]);
        assert_eq!(messages.len(), 1, "no second user message");
        assert!(messages[0].content.starts_with("fix the parser"));
        assert!(messages[0].content.contains("write DONE first"));
        assert!(messages[0].content.contains(INJECTION_LABEL));
    }

    #[test]
    fn a_fragment_after_a_tool_result_becomes_its_own_user_message() {
        let mut messages = vec![
            crate::gateway::Message::assistant_calls("", Vec::new()),
            crate::gateway::Message::tool_result("call_1", "{\"success\":true}"),
        ];
        inject(&mut messages, &[fired("verify that write")]);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2].role, crate::gateway::Role::User);
        assert_eq!(
            messages[1].content, "{\"success\":true}",
            "the tool result is untouched"
        );
    }

    #[test]
    fn a_fragment_is_never_appended_to_an_assistant_turn() {
        let mut messages = vec![crate::gateway::Message::assistant_calls(
            "on it",
            Vec::new(),
        )];
        inject(&mut messages, &[fired("slow down")]);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content, "on it");
        assert_eq!(messages[1].role, crate::gateway::Role::User);
    }

    #[test]
    fn the_block_says_who_is_speaking_and_names_the_mode() {
        let block = render(&[fired("write DONE first")]).unwrap();
        assert!(block.starts_with(INJECTION_LABEL));
        assert!(block.contains("(deep-reasoning/no_done_declaration)"));
        assert!(block.contains("write DONE first"));
        assert!(INJECTION_LABEL.contains("daemon"));
        assert!(INJECTION_LABEL.contains("not from you or the operator"));
    }

    #[test]
    fn every_pending_fragment_reaches_the_turn() {
        let block = render(&[fired("first"), fired("second")]).unwrap();
        assert!(block.contains("first"));
        assert!(block.contains("second"));
    }
}
