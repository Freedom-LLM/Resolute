use super::contextbar;
use super::cost;
use super::layout;
use super::palette::{DIM_LINEN, LINEN, PATRIOT_RED, Paint, YANKEES_BLUE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Mode,
    Model,
    Agent,
}

pub static SLOTS: &[Slot] = &[Slot::Mode, Slot::Model, Slot::Agent];

impl Slot {
    pub fn label(self) -> &'static str {
        match self {
            Slot::Mode => "Mode",
            Slot::Model => "Model",
            Slot::Agent => "Agent",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeEntry {
    pub name: String,
    pub conflicts: Vec<String>,
}

impl ModeEntry {
    pub fn new(name: &str, conflicts: &[&str]) -> ModeEntry {
        ModeEntry {
            name: name.to_string(),
            conflicts: conflicts.iter().map(|c| (*c).to_string()).collect(),
        }
    }
}

impl From<&crate::modes::package::ModePackage> for ModeEntry {
    fn from(package: &crate::modes::package::ModePackage) -> ModeEntry {
        ModeEntry {
            name: package.name.clone(),
            conflicts: package.conflicts.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentEntry {
    pub name: String,
    pub role: String,
    pub persona: String,
}

impl AgentEntry {
    #[cfg(test)]
    pub fn new(name: &str) -> AgentEntry {
        AgentEntry {
            name: name.to_string(),
            role: String::new(),
            persona: String::new(),
        }
    }
}

impl From<&crate::agents::identity::Agent> for AgentEntry {
    fn from(agent: &crate::agents::identity::Agent) -> AgentEntry {
        AgentEntry {
            name: agent.name.clone(),
            role: agent.role.clone(),
            persona: agent.persona.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub modes: Vec<ModeEntry>,
    pub models: Vec<String>,
    pub agents: Vec<AgentEntry>,
    pub active_modes: Vec<String>,
    pub modes_from_default: bool,
    pub model: usize,
    pub agent: usize,
    pub focused: bool,
    pub slot: usize,
    pub cursor: usize,
}

impl Menu {
    pub fn new(modes: Vec<ModeEntry>, models: Vec<String>, agents: Vec<AgentEntry>) -> Menu {
        Menu {
            modes,
            models,
            agents,
            active_modes: Vec::new(),
            modes_from_default: false,
            model: 0,
            agent: 0,
            focused: false,
            slot: 0,
            cursor: 0,
        }
    }

    pub fn slot(&self) -> Slot {
        SLOTS[self.slot % SLOTS.len()]
    }

    pub fn agent_switch(&self) -> Option<String> {
        if !self.focused || self.slot() != Slot::Agent {
            return None;
        }
        let chosen = self.cursor.min(self.agents.len().saturating_sub(1));
        if chosen == self.agent {
            return None;
        }
        self.agents.get(chosen).map(|entry| entry.name.clone())
    }

    pub fn agent_showing(&self) -> Option<&AgentEntry> {
        self.agents.get(self.showing(Slot::Agent))
    }

    fn rows(&self) -> usize {
        match self.slot() {
            Slot::Mode => self.modes.len(),
            Slot::Model => self.models.len(),
            Slot::Agent => self.agents.len(),
        }
    }

    fn cursor_home(&self) -> usize {
        match self.slot() {
            Slot::Mode => 0,
            Slot::Model => self.model,
            Slot::Agent => self.agent,
        }
    }

    pub fn showing(&self, slot: Slot) -> usize {
        let focused = self.focused && self.slot() == slot;
        match slot {
            Slot::Mode => 0,
            Slot::Model if focused => self.cursor,
            Slot::Model => self.model,
            Slot::Agent if focused => self.cursor,
            Slot::Agent => self.agent,
        }
    }

    pub fn is_active(&self, mode: &str) -> bool {
        self.active_modes.iter().any(|m| m == mode)
    }

    pub fn conflicts(&self, mode: &str) -> Option<String> {
        if self.is_active(mode) {
            return None;
        }
        let declared: Vec<crate::modes::package::Declared<'_>> = self
            .modes
            .iter()
            .map(|m| crate::modes::package::Declared {
                name: &m.name,
                conflicts: &m.conflicts,
            })
            .collect();
        crate::modes::package::conflicting_active_mode(mode, &declared, &self.active_modes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEffect {
    NotMine,
    Redraw,
    Asks(String),
    Refused { conflicting: String },
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Toggle,
    Left,
    Right,
    Up,
    Down,
    Enter,
    Escape,
}

impl Menu {
    pub fn key(&mut self, key: MenuKey) -> MenuEffect {
        if key == MenuKey::Toggle {
            self.focused = !self.focused;
            if self.focused {
                self.slot = 0;
                self.cursor = self.cursor_home();
                return MenuEffect::Redraw;
            }
            return MenuEffect::Closed;
        }
        if !self.focused {
            return MenuEffect::NotMine;
        }
        match key {
            MenuKey::Left => {
                self.slot = (self.slot + SLOTS.len() - 1) % SLOTS.len();
                self.cursor = self.cursor_home();
                MenuEffect::Redraw
            }
            MenuKey::Right => {
                self.slot = (self.slot + 1) % SLOTS.len();
                self.cursor = self.cursor_home();
                MenuEffect::Redraw
            }
            MenuKey::Up => {
                let rows = self.rows().max(1);
                self.cursor = (self.cursor + rows - 1) % rows;
                MenuEffect::Redraw
            }
            MenuKey::Down => {
                let rows = self.rows().max(1);
                self.cursor = (self.cursor + 1) % rows;
                MenuEffect::Redraw
            }
            MenuKey::Escape => {
                self.focused = false;
                MenuEffect::Closed
            }
            MenuKey::Enter => self.enter(),
            MenuKey::Toggle => unreachable!("handled above"),
        }
    }

    fn enter(&mut self) -> MenuEffect {
        match self.slot() {
            Slot::Mode => {
                let Some(entry) = self.modes.get(self.cursor) else {
                    return MenuEffect::Redraw;
                };
                let name = entry.name.clone();
                if let Some(conflicting) = self.conflicts(&name) {
                    return MenuEffect::Refused { conflicting };
                }
                MenuEffect::Asks(match self.is_active(&name) {
                    true => format!("/mode off {name}"),
                    false => format!("/mode {name}"),
                })
            }
            Slot::Model => {
                self.model = self.cursor.min(self.models.len().saturating_sub(1));
                self.focused = false;
                MenuEffect::Closed
            }
            Slot::Agent => {
                self.agent = self.cursor.min(self.agents.len().saturating_sub(1));
                self.focused = false;
                MenuEffect::Closed
            }
        }
    }
}

pub const MODE_LABEL_CAP: usize = 20;

pub const REBEL: &str = "Rebel";

pub fn mode_label(active: &[String]) -> String {
    if active.is_empty() {
        return "none".to_string();
    }
    let joined = active.join("+");
    if joined.chars().count() > MODE_LABEL_CAP {
        return format!("{} active", active.len());
    }
    joined
}

#[derive(Clone, Debug, Default)]
pub struct Readouts {
    pub context_used: u64,
    pub context_estimated: bool,
    pub context_total: u64,
    pub adapter: String,
    pub provider: String,
    pub self_hosted: bool,
    pub reported_cost: Option<f64>,
    pub cost_before_this_run: Option<f64>,
    pub cost_missed: bool,
    pub token_rate: Option<TokenRate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counted {
    Reported,
    Estimated,
}

impl Counted {
    pub fn count_kind(self) -> &'static str {
        match self {
            Counted::Reported => "reported",
            Counted::Estimated => "estimated",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TokenRate {
    pub tokens: u64,
    pub seconds: f64,
    pub counted: Counted,
    pub streaming: bool,
}

impl TokenRate {
    pub fn per_second(&self) -> f64 {
        (self.tokens as f64 / self.seconds * 10.0).round() / 10.0
    }

    pub fn rate_label(&self) -> String {
        let over_the_reply = if self.streaming { "" } else { " avg" };
        match self.counted {
            Counted::Reported => format!("{:.1} tok/s{over_the_reply}", self.per_second()),
            Counted::Estimated => format!("about {:.0} tok/s{over_the_reply}", self.per_second()),
        }
    }

    pub fn rate_readout(&self) -> serde_json::Value {
        serde_json::json!({
            "per_second": self.per_second(),
            "tokens": self.tokens,
            "seconds": (self.seconds * 100.0).round() / 100.0,
            "counted": self.counted.count_kind(),
            "streaming": self.streaming,
        })
    }
}

pub const RATE_REFRESH: std::time::Duration = std::time::Duration::from_millis(500);

pub const SHOWN_TEXT_PER_COUNTED_TOKEN: u64 = 2;

pub const SHORTEST_WINDOW_MEASURED: std::time::Duration = std::time::Duration::from_millis(250);

pub const FEWEST_GAPS_MEASURED: u32 = 2;

pub const LIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

const THINKING_COUNT_TOLERANCE_DIVISOR: u64 = 4;

pub const SHORTEST_LIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Clone, Debug, Default)]
pub struct DecodeMeter {
    first: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
    first_bytes: u64,
    bytes: u64,
    reasoned_bytes: u64,
    gaps: u32,
    told: Option<std::time::Instant>,
    resumed_at: Option<std::time::Instant>,
    recent: std::collections::VecDeque<(std::time::Instant, u64)>,
}

impl DecodeMeter {
    pub fn streamed(&mut self, text: &str, at: std::time::Instant) {
        if text.is_empty() {
            return;
        }
        match self.first {
            None => {
                self.first = Some(at);
                self.first_bytes = text.len() as u64;
            }
            Some(_) => self.gaps = self.gaps.saturating_add(1),
        }
        if self.last.is_some_and(|last| at.saturating_duration_since(last) > SHORTEST_LIVE_WINDOW) {
            self.resumed_at = Some(at);
            self.recent.clear();
        }
        self.last = Some(at);
        self.bytes = self.bytes.saturating_add(text.len() as u64);
        self.recent.push_back((at, text.len() as u64));
        while self.recent.front().is_some_and(|(then, _)| at.saturating_duration_since(*then) > LIVE_WINDOW) {
            self.recent.pop_front();
        }
    }

    pub fn reasoned(&mut self, thought: &str, at: std::time::Instant) {
        self.streamed(thought, at);
        self.reasoned_bytes = self.reasoned_bytes.saturating_add(thought.len() as u64);
    }

    fn lately(&self) -> Option<TokenRate> {
        let (oldest, _) = *self.recent.front()?;
        if self.resumed_at.is_some_and(|resumed| oldest.saturating_duration_since(resumed) < SHORTEST_LIVE_WINDOW) {
            return None;
        }
        let (newest, _) = *self.recent.back()?;
        let window = newest.saturating_duration_since(oldest);
        let after_the_oldest: u64 = self.recent.iter().skip(1).map(|(_, bytes)| bytes).sum();
        let tokens = Self::estimate(after_the_oldest);
        (tokens > 0 && window >= SHORTEST_LIVE_WINDOW && self.recent.len() > FEWEST_GAPS_MEASURED as usize)
            .then_some(TokenRate { tokens, seconds: window.as_secs_f64(), counted: Counted::Estimated, streaming: true })
    }

    fn rate(&self, tokens: u64, counted: Counted, streaming: bool) -> Option<TokenRate> {
        let window = self.last?.saturating_duration_since(self.first?);
        let tokens = tokens.saturating_sub(Self::estimate(self.first_bytes));
        (tokens > 0 && window >= SHORTEST_WINDOW_MEASURED && self.gaps >= FEWEST_GAPS_MEASURED)
            .then_some(TokenRate { tokens, seconds: window.as_secs_f64(), counted, streaming })
    }

    fn estimate(bytes: u64) -> u64 {
        bytes.div_ceil(crate::context::fit::BYTES_PER_TOKEN_TYPICAL)
    }

    pub fn rate_while_streaming(&mut self, now: std::time::Instant) -> Option<TokenRate> {
        if self.told.is_some_and(|told| now.saturating_duration_since(told) < RATE_REFRESH) {
            return None;
        }
        let rate = self.lately()?;
        self.told = Some(now);
        Some(rate)
    }

    pub fn finished(&self, usage: Option<&crate::gateway::Usage>, streamed: WhatStreamed) -> Option<TokenRate> {
        let estimated = Self::estimate(self.bytes);
        let thinking_streamed = self.reasoned_bytes > 0;
        let thinking_count_holds = |usage: &crate::gateway::Usage| {
            let streamed = Self::estimate(self.reasoned_bytes);
            let tolerance = streamed / THINKING_COUNT_TOLERANCE_DIVISOR;
            usage.reasoning_tokens.is_some_and(|counted| counted > 0 && counted.abs_diff(streamed) <= tolerance)
        };
        let reported = usage
            .filter(|usage| if thinking_streamed { thinking_count_holds(usage) } else { streamed.every_counted_token })
            .and_then(|usage| usage.tokens_out.map(|out| match (thinking_streamed, streamed.output_count_holds_the_reasoning) {
                (true, true) => out,
                (true, false) => out.saturating_add(usage.reasoning_tokens.unwrap_or(0)),
                (false, true) => out.saturating_sub(usage.reasoning_tokens.unwrap_or(0)),
                (false, false) => out,
            }))
            .filter(|tokens| *tokens > 0 && *tokens <= estimated.saturating_mul(SHOWN_TEXT_PER_COUNTED_TOKEN));
        match reported {
            Some(tokens) => self.rate(tokens, Counted::Reported, false),
            None => self.rate(estimated, Counted::Estimated, false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WhatStreamed {
    every_counted_token: bool,
    output_count_holds_the_reasoning: bool,
}

pub fn every_counted_token_streamed(response: &crate::gateway::CompletionResponse) -> WhatStreamed {
    WhatStreamed {
        every_counted_token: only_streamed_tokens_were_counted(response),
        output_count_holds_the_reasoning: !matches!(response.provider_content, Some(crate::gateway::ProviderContent::Gemini(_))),
    }
}

fn only_streamed_tokens_were_counted(response: &crate::gateway::CompletionResponse) -> bool {
    if response.usage.is_some_and(|usage| usage.reasoning_tokens.is_some()) {
        return true;
    }
    match &response.provider_content {
        Some(crate::gateway::ProviderContent::Anthropic(blocks)) => !blocks
            .iter()
            .any(|block| matches!(block.get("type").and_then(serde_json::Value::as_str), Some("thinking" | "redacted_thinking"))),
        Some(crate::gateway::ProviderContent::Gemini(parts)) => !parts
            .iter()
            .any(|part| part.get("thought").and_then(serde_json::Value::as_bool) == Some(true)),
        None => false,
    }
}

impl Readouts {
    pub fn session_cost_shown(&self) -> Option<f64> {
        if self.cost_missed {
            return None;
        }
        Some(self.cost_before_this_run.unwrap_or(0.0) + self.reported_cost.unwrap_or(0.0))
    }
}

#[derive(Clone, Debug)]
pub struct Bar {
    pub lines: Vec<String>,
    pub panel: Vec<String>,
    pub visible_len: usize,
}

pub fn render(menu: &Menu, readouts: &Readouts, width: usize, paint: Paint) -> Bar {
    let rule = paint.wrap(PATRIOT_RED, &layout::rule('\u{2500}', width));
    let mut content = String::new();
    let mut visible = 0usize;

    let push = |color, text: &str, content: &mut String, visible: &mut usize| {
        content.push_str(&paint.wrap(color, text));
        *visible += text.chars().count();
    };

    for (index, slot) in SLOTS.iter().enumerate() {
        if index > 0 {
            push(DIM_LINEN, " | ", &mut content, &mut visible);
        }
        let focused = menu.focused && menu.slot() == *slot;
        let label_color = if focused { PATRIOT_RED } else { YANKEES_BLUE };
        let value_color = if focused { PATRIOT_RED } else { LINEN };
        push(label_color, slot.label(), &mut content, &mut visible);
        let value = match slot {
            Slot::Mode => mode_label(&menu.active_modes),
            Slot::Model => menu
                .models
                .get(menu.showing(Slot::Model))
                .cloned()
                .unwrap_or_else(|| "none".to_string()),
            Slot::Agent => menu
                .agent_showing()
                .map(|entry| entry.name.clone())
                .unwrap_or_else(|| "none".to_string()),
        };
        push(
            value_color,
            &format!(" {}", super::sanitize::strip_control(&value)),
            &mut content,
            &mut visible,
        );
    }

    if menu.is_active(REBEL) {
        push(DIM_LINEN, " | ", &mut content, &mut visible);
        push(PATRIOT_RED, "REBEL", &mut content, &mut visible);
    }

    push(DIM_LINEN, " | ", &mut content, &mut visible);
    let context = contextbar::render(
        readouts.context_used,
        readouts.context_total,
        readouts.context_estimated,
        paint,
    );
    content.push_str(&context);
    visible += super::palette::visible_width(&context);

    if let Some(text) = cost::Display::from_reported(readouts.session_cost_shown(), readouts.self_hosted).text() {
        push(DIM_LINEN, " | ", &mut content, &mut visible);
        push(YANKEES_BLUE, "Cost", &mut content, &mut visible);
        push(LINEN, &format!(" {text}"), &mut content, &mut visible);
    }

    if let Some(rate) = &readouts.token_rate {
        push(DIM_LINEN, " | ", &mut content, &mut visible);
        push(YANKEES_BLUE, "Speed", &mut content, &mut visible);
        push(LINEN, &format!(" {}", rate.rate_label()), &mut content, &mut visible);
    }

    Bar {
        lines: vec![rule.clone(), content, rule],
        panel: panel(menu, paint),
        visible_len: visible,
    }
}

pub fn panel(menu: &Menu, paint: Paint) -> Vec<String> {
    crate::cli::display_redaction::fitted_display_lines(|| panel_display(menu, paint), PROFILE_WIDTH)
}

fn panel_display(menu: &Menu, paint: Paint) -> Vec<String> {
    if !menu.focused {
        return Vec::new();
    }
    match menu.slot() {
        Slot::Mode => mode_panel(menu, paint),
        Slot::Agent => agent_panel(menu, paint),
        Slot::Model => Vec::new(),
    }
}

pub const PROFILE_WIDTH: usize = 56;

fn agent_panel(menu: &Menu, paint: Paint) -> Vec<String> {
    if menu.agents.is_empty() {
        return Vec::new();
    }
    let mut body: Vec<(super::palette::Color, String)> = Vec::new();
    for (index, entry) in menu.agents.iter().enumerate() {
        let marker = if index == menu.cursor { ">" } else { " " };
        let current = if index == menu.agent {
            "  (current)"
        } else {
            ""
        };
        body.push((LINEN, format!("{marker} {}{current}", entry.name)));
        if index != menu.cursor {
            continue;
        }
        for (label, value) in [("role", &entry.role), ("persona", &entry.persona)] {
            let value = profile_text(value);
            body.push((DIM_LINEN, format!("     {label:<9}{value}")));
        }
    }
    let inner_width = body
        .iter()
        .map(|(_, text)| text.chars().count())
        .max()
        .unwrap_or(20);
    let rule = paint.wrap(DIM_LINEN, &layout::rule('\u{2500}', inner_width));
    let mut rows = vec![rule.clone()];
    rows.extend(
        body.into_iter()
            .map(|(color, text)| paint.wrap(color, &text)),
    );
    rows.push(rule);
    rows
}

fn profile_text(value: &str) -> String {
    let clean = crate::cli::display_redaction::redact_display_text(value);
    let value = clean.as_str();
    let flattened: String = value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let collapsed = flattened.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "not declared".to_string();
    }
    layout::truncate(&super::sanitize::fold_lookalikes(&collapsed), PROFILE_WIDTH)
}

fn mode_panel(menu: &Menu, paint: Paint) -> Vec<String> {
    let inner_width = menu
        .modes
        .iter()
        .map(|m| m.name.chars().count() + " (conflict)".len() + 6)
        .max()
        .unwrap_or(20);
    let rule = paint.wrap(DIM_LINEN, &layout::rule('\u{2500}', inner_width));
    let mut rows = vec![rule.clone()];
    for (index, entry) in menu.modes.iter().enumerate() {
        let marker = if index == menu.cursor { ">" } else { " " };
        let checkbox = if menu.is_active(&entry.name) {
            "[x]"
        } else {
            "[ ]"
        };
        match menu.conflicts(&entry.name) {
            Some(_) => rows.push(paint.wrap(
                PATRIOT_RED,
                &format!("{marker}{checkbox} {} (conflict)", entry.name),
            )),
            None => rows.push(paint.wrap(LINEN, &format!("{marker}{checkbox} {}", entry.name))),
        }
    }
    rows.push(rule);
    rows
}

#[cfg(test)]
mod tests {
    use super::super::palette::{strip_ansi, visible_width};
    use super::*;

    fn menu() -> Menu {
        Menu::new(
            vec![
                ModeEntry::new("Deep Reasoning", &[]),
                ModeEntry::new("Code", &[]),
                ModeEntry::new("Research", &[]),
                ModeEntry::new("Sentinel", &[]),
                ModeEntry::new("Stealth", &["Rebel"]),
                ModeEntry::new("Rebel", &["Stealth"]),
            ],
            vec!["GPT-OSS-120B".into(), "Claude Sonnet 4".into()],
            vec![AgentEntry::new("Minuteman"), AgentEntry::new("Pathfinder")],
        )
    }

    fn readouts() -> Readouts {
        Readouts {
            context_used: 14_200,
            context_estimated: false,
            context_total: 128_000,
            adapter: "openai_compat".into(),
            provider: String::new(),
            self_hosted: false,
            reported_cost: Some(0.0427),
            cost_before_this_run: None,
            cost_missed: false,
            token_rate: None,
        }
    }

    #[test]
    fn focusing_a_slot_changes_color_without_changing_the_line_width() {
        let mut m = menu();
        let unfocused = render(&m, &readouts(), 100, Paint::On);
        m.key(MenuKey::Toggle);
        let focused = render(&m, &readouts(), 100, Paint::On);
        assert_eq!(unfocused.visible_len, focused.visible_len);
        assert_eq!(
            strip_ansi(&unfocused.lines[1]),
            strip_ansi(&focused.lines[1])
        );
        assert_ne!(unfocused.lines[1], focused.lines[1], "color must change");
    }

    #[test]
    fn moving_between_slots_never_changes_the_line_width() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        let first = render(&m, &readouts(), 100, Paint::On).visible_len;
        for _ in 0..SLOTS.len() {
            m.key(MenuKey::Right);
            assert_eq!(render(&m, &readouts(), 100, Paint::On).visible_len, first);
        }
    }

    #[test]
    fn no_slot_is_ever_drawn_with_brackets() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        let bar = render(&m, &readouts(), 100, Paint::Off);
        assert!(!bar.lines[1].contains("[Mode]"));
        assert!(!bar.lines[1].contains("[Model]"));
        assert!(!bar.lines[1].contains("[Agent]"));
    }

    #[test]
    fn the_rules_span_the_terminal_width() {
        let bar = render(&menu(), &readouts(), 72, Paint::On);
        assert_eq!(visible_width(&bar.lines[0]), 72);
        assert_eq!(visible_width(&bar.lines[2]), 72);
        assert_eq!(bar.lines[0], bar.lines[2]);
    }

    #[test]
    fn alt_m_toggles_focus_on_and_off() {
        let mut m = menu();
        assert!(!m.focused);
        assert_eq!(m.key(MenuKey::Toggle), MenuEffect::Redraw);
        assert!(m.focused);
        assert_eq!(m.key(MenuKey::Toggle), MenuEffect::Closed);
        assert!(!m.focused);
    }

    #[test]
    fn focusing_always_lands_on_the_first_slot() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Toggle);
        assert_eq!(m.slot(), Slot::Mode);
        assert_eq!(m.cursor, 0);
    }

    #[test]
    fn keys_are_ignored_while_the_menu_has_no_focus() {
        let mut m = menu();
        assert_eq!(m.key(MenuKey::Left), MenuEffect::NotMine);
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::NotMine);
        assert_eq!(m.key(MenuKey::Up), MenuEffect::NotMine);
    }

    #[test]
    fn left_and_right_cycle_the_slots_and_wrap() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        assert_eq!(m.slot(), Slot::Mode);
        m.key(MenuKey::Right);
        assert_eq!(m.slot(), Slot::Model);
        m.key(MenuKey::Right);
        assert_eq!(m.slot(), Slot::Agent);
        m.key(MenuKey::Right);
        assert_eq!(m.slot(), Slot::Mode, "must wrap");
        m.key(MenuKey::Left);
        assert_eq!(m.slot(), Slot::Agent, "must wrap backwards");
    }

    #[test]
    fn changing_slot_resets_the_row_cursor() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Down);
        m.key(MenuKey::Down);
        assert_eq!(m.cursor, 2);
        m.key(MenuKey::Right);
        assert_eq!(m.cursor, 0);
    }

    #[test]
    fn up_and_down_cycle_the_rows_and_wrap() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Up);
        assert_eq!(m.cursor, m.modes.len() - 1);
        m.key(MenuKey::Down);
        assert_eq!(m.cursor, 0);
    }

    #[test]
    fn escape_closes_without_changing_the_selection() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Down);
        assert_eq!(m.key(MenuKey::Escape), MenuEffect::Closed);
        assert_eq!(m.model, 0, "selection must not have moved");
    }

    #[test]
    fn tab_is_not_a_menu_key_at_all() {
        let all = [
            MenuKey::Toggle,
            MenuKey::Left,
            MenuKey::Right,
            MenuKey::Up,
            MenuKey::Down,
            MenuKey::Enter,
            MenuKey::Escape,
        ];
        assert_eq!(all.len(), 7);
    }

    #[test]
    fn enter_asks_for_a_mode_and_leaves_the_panel_open() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::Asks("/mode Deep Reasoning".into()));
        assert!(!m.is_active("Deep Reasoning"), "the drawer turned the mode on before `/mode` ruled on it");
        assert!(m.focused, "the panel must stay open");
        m.active_modes.push("Deep Reasoning".into());
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::Asks("/mode off Deep Reasoning".into()), "a second Enter asks to turn it off");
        assert!(m.focused);
    }

    #[test]
    fn several_modes_can_be_asked_for_while_the_panel_stays_open() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::Asks("/mode Deep Reasoning".into()));
        m.active_modes.push("Deep Reasoning".into());
        m.key(MenuKey::Down);
        m.key(MenuKey::Down);
        m.key(MenuKey::Down);
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::Asks("/mode Sentinel".into()));
        assert!(m.focused);
    }

    #[test]
    fn a_conflicting_mode_is_refused_and_nothing_changes() {
        let mut m = menu();
        m.active_modes = vec!["Stealth".into()];
        m.key(MenuKey::Toggle);
        m.cursor = 5;
        assert_eq!(
            m.key(MenuKey::Enter),
            MenuEffect::Refused {
                conflicting: "Stealth".into()
            }
        );
        assert!(!m.is_active("Rebel"));
        assert!(m.focused);
    }

    #[test]
    fn conflict_detection_is_bidirectional() {
        let mut m = Menu::new(
            vec![
                ModeEntry::new("Loud", &["Quiet"]),
                ModeEntry::new("Quiet", &[]),
            ],
            vec![],
            vec![],
        );
        m.active_modes = vec!["Quiet".into()];
        assert_eq!(m.conflicts("Loud"), Some("Quiet".into()));

        m.active_modes = vec!["Loud".into()];
        assert_eq!(
            m.conflicts("Quiet"),
            Some("Loud".into()),
            "the other direction must also refuse"
        );
    }

    #[test]
    fn an_active_mode_can_always_be_turned_off() {
        let mut m = menu();
        m.active_modes = vec!["Stealth".into(), "Deep Reasoning".into()];
        assert_eq!(m.conflicts("Stealth"), None);
        m.key(MenuKey::Toggle);
        m.cursor = 4;
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::Asks("/mode off Stealth".into()));
    }

    #[test]
    fn the_slim_conflict_check_agrees_with_the_mode_package_rule() {
        use crate::modes::package::{ModePackage, ModePolicy, Sampling, check_activation};
        let package = |name: &str, conflicts: Vec<String>| ModePackage {
            name: name.to_string(),
            version: "1.0.0".into(),
            summary: String::new(),
            license: "AGPL-3.0-only".into(),
            layer_full: String::new(),
            layer_compact: None,
            sampling: Sampling::default(),
            policy: ModePolicy::default(),
            conflicts,
            fragments: Vec::new(),
            touched_fields: Vec::new(),
            classifier: Default::default(),
            context_management: Default::default(),
            fallback: crate::gateway::fallback::ModeOverride::None,
        };
        let stealth = package("Stealth", vec!["Rebel".into()]);
        let rebel = package("Rebel", Vec::new());

        let mut m = Menu::new(
            vec![ModeEntry::from(&stealth), ModeEntry::from(&rebel)],
            vec![],
            vec![],
        );
        m.active_modes = vec!["Stealth".into()];

        let package_says = check_activation(&rebel, std::slice::from_ref(&stealth)).is_err();
        let menu_says = m.conflicts("Rebel").is_some();
        assert_eq!(package_says, menu_says);
        assert!(menu_says);
    }

    #[test]
    fn enter_on_model_selects_and_closes() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Down);
        assert_eq!(m.key(MenuKey::Enter), MenuEffect::Closed);
        assert_eq!(m.model, 1);
        assert!(!m.focused);
    }

    fn model_text(m: &Menu) -> String {
        let line = strip_ansi(&render(m, &readouts(), 200, Paint::On).lines[1]);
        let after = line.split("Model ").nth(1).expect("Model slot is drawn");
        after.split(" | ").next().unwrap().to_string()
    }

    #[test]
    fn down_in_the_model_slot_changes_what_the_bar_shows() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        let before = model_text(&m);
        m.key(MenuKey::Down);
        let after = model_text(&m);
        assert_ne!(before, after, "Down must cycle the choice on screen");
        assert_eq!(after, "Claude Sonnet 4");
        assert_eq!(m.model, 0, "but nothing is committed until Enter");
    }

    #[test]
    fn up_and_down_wrap_through_every_model() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        assert_eq!(model_text(&m), "GPT-OSS-120B");
        m.key(MenuKey::Down);
        assert_eq!(model_text(&m), "Claude Sonnet 4");
        m.key(MenuKey::Down);
        assert_eq!(model_text(&m), "GPT-OSS-120B", "Down wraps");
        m.key(MenuKey::Up);
        assert_eq!(model_text(&m), "Claude Sonnet 4", "Up wraps back");
    }

    #[test]
    fn arrowing_into_the_model_slot_starts_on_the_committed_choice() {
        let mut m = menu();
        m.model = 1;
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        assert_eq!(model_text(&m), "Claude Sonnet 4");
        assert_eq!(m.cursor, 1);
    }

    #[test]
    fn escape_puts_the_previewed_choice_back() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Down);
        assert_eq!(model_text(&m), "Claude Sonnet 4");
        m.key(MenuKey::Escape);
        assert_eq!(model_text(&m), "GPT-OSS-120B");
        assert_eq!(m.model, 0);
    }

    #[test]
    fn enter_commits_exactly_what_the_bar_was_showing() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Down);
        let previewed = model_text(&m);
        m.key(MenuKey::Enter);
        assert_eq!(
            model_text(&m),
            previewed,
            "the bar must not change on commit"
        );
        assert_eq!(m.models[m.model], previewed);
    }

    #[test]
    fn leaving_the_model_slot_stops_previewing_it() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Down);
        m.key(MenuKey::Right);
        assert_eq!(model_text(&m), "GPT-OSS-120B");
    }

    #[test]
    fn enter_on_agent_selects_and_closes() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Left);
        m.key(MenuKey::Down);
        m.key(MenuKey::Enter);
        assert_eq!(m.agent, 1);
        assert!(!m.focused);
    }

    #[test]
    fn the_mode_label_follows_the_four_declared_cases() {
        assert_eq!(mode_label(&[]), "none");
        assert_eq!(mode_label(&["deep-reasoning".into()]), "deep-reasoning");
        assert_eq!(
            mode_label(&["Sentinel".into(), "Stealth".into()]),
            "Sentinel+Stealth"
        );
        assert_eq!(
            mode_label(&["deep-reasoning".into(), "Sentinel".into()]),
            "2 active",
            "the built-in mode's name and one more are past the cap, so the label \
             is the count and the panel is where both names are read"
        );
        let many: Vec<String> = vec!["Research".into(), "Sentinel".into(), "Stealth".into()];
        assert_eq!(mode_label(&many), "3 active");
    }

    #[test]
    fn mode_names_are_shown_in_activation_order_not_sorted() {
        assert_eq!(
            mode_label(&["Sentinel".into(), "Code".into()]),
            "Sentinel+Code"
        );
    }

    #[test]
    fn rebel_shows_between_the_agent_slot_and_the_context_bar() {
        let mut m = menu();
        let without = strip_ansi(&render(&m, &readouts(), 120, Paint::On).lines[1]);
        assert!(!without.contains("REBEL"));

        m.active_modes = vec![REBEL.into()];
        let with = strip_ansi(&render(&m, &readouts(), 120, Paint::On).lines[1]);
        let rebel_at = with.find("REBEL").expect("REBEL missing");
        let agent_at = with.find("Agent").unwrap();
        let context_at = with.find("14.2K/128K").unwrap();
        assert!(agent_at < rebel_at && rebel_at < context_at);
    }

    #[test]
    fn rebel_is_drawn_in_patriot_red() {
        let mut m = menu();
        m.active_modes = vec![REBEL.into()];
        let line = &render(&m, &readouts(), 120, Paint::On).lines[1];
        let rebel_run = format!(
            "{}REBEL{}",
            PATRIOT_RED.escape(),
            super::super::palette::RESET
        );
        assert!(line.contains(&rebel_run));
    }

    #[test]
    fn the_bar_carries_the_context_and_cost_fields() {
        let line = strip_ansi(&render(&menu(), &readouts(), 120, Paint::On).lines[1]);
        assert!(line.contains("14.2K/128K"));
        assert!(line.contains("11%"));
        assert!(line.contains("Cost $0.04"));
    }

    #[test]
    fn an_unpriced_cost_keeps_the_zero_total_visible() {
        let mut r = readouts();
        r.reported_cost = None;
        let line = strip_ansi(&render(&menu(), &r, 120, Paint::On).lines[1]);
        assert!(line.contains("Cost $0.00"), "{line:?}");
        assert!(!line.ends_with(" | "), "{line:?}");
    }

    #[test]
    fn a_local_backend_reads_free() {
        let mut r = readouts();
        r.adapter = "llama_cpp".into();
        r.self_hosted = crate::gateway::usage::self_hosted_at("llama_cpp", "llamacpp", "http://localhost:8080");
        r.reported_cost = None;
        let line = strip_ansi(&render(&menu(), &r, 120, Paint::On).lines[1]);
        assert!(line.contains("Cost FREE"));
    }

    #[test]
    fn the_panel_is_closed_unless_the_mode_drawer_has_focus() {
        let mut m = menu();
        assert!(render(&m, &readouts(), 100, Paint::Off).panel.is_empty());
        m.key(MenuKey::Toggle);
        assert!(!render(&m, &readouts(), 100, Paint::Off).panel.is_empty());
        m.key(MenuKey::Right);
        assert!(render(&m, &readouts(), 100, Paint::Off).panel.is_empty());
    }

    #[test]
    fn the_panel_shows_a_checkbox_per_mode_and_a_cursor_marker() {
        let mut m = menu();
        m.active_modes = vec!["Deep Reasoning".into()];
        m.key(MenuKey::Toggle);
        let rows: Vec<String> = panel(&m, Paint::Off);
        assert!(rows[1].starts_with(">[x] Deep Reasoning"));
        assert!(rows[2].starts_with(" [ ] Code"));
        assert_eq!(rows.len(), m.modes.len() + 2);
    }

    #[test]
    fn the_cursor_marker_follows_the_row_cursor() {
        let mut m = menu();
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Down);
        let rows = panel(&m, Paint::Off);
        assert!(rows[1].starts_with(' '));
        assert!(rows[2].starts_with('>'));
    }

    #[test]
    fn a_conflicting_row_is_labeled_and_drawn_in_red() {
        let mut m = menu();
        m.active_modes = vec!["Stealth".into()];
        m.key(MenuKey::Toggle);
        let rows = panel(&m, Paint::On);
        let rebel_row = rows.iter().find(|r| r.contains("Rebel")).unwrap();
        assert!(rebel_row.contains("(conflict)"));
        assert!(rebel_row.contains(&PATRIOT_RED.escape()));

        let code_row = rows.iter().find(|r| r.contains("Code")).unwrap();
        assert!(!code_row.contains("(conflict)"));
        assert!(code_row.contains(&LINEN.escape()));
    }

    #[test]
    fn an_empty_mode_list_renders_without_panicking() {
        let mut m = Menu::new(vec![], vec![], vec![]);
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Down);
        m.key(MenuKey::Enter);
        let bar = render(&m, &readouts(), 80, Paint::On);
        assert!(strip_ansi(&bar.lines[1]).contains("Mode none"));
    }

    #[test]
    fn the_whole_bar_draws_only_in_courier_new_safe_characters() {
        let bar = render(&menu(), &readouts(), 100, Paint::On);
        for line in bar.lines.iter().chain(bar.panel.iter()) {
            assert!(
                super::super::term::is_putty_safe(&strip_ansi(line)),
                "{line:?}"
            );
        }
    }

    fn agents() -> Vec<AgentEntry> {
        vec![
            AgentEntry {
                name: "scout".into(),
                role: "Reconnaissance".into(),
                persona: "Reads before it writes.".into(),
            },
            AgentEntry {
                name: "writer".into(),
                role: "Drafting".into(),
                persona: "Keeps sentences short.".into(),
            },
        ]
    }

    fn agent_menu() -> Menu {
        let mut m = Menu::new(
            vec![ModeEntry::new("Deep Reasoning", &[])],
            vec!["GPT-OSS-120B".into()],
            agents(),
        );
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Right);
        m
    }

    #[test]
    fn the_agent_drawer_lists_every_name() {
        let rows = panel(&agent_menu(), Paint::Off);
        for name in ["scout", "writer"] {
            assert!(
                rows.iter().any(|row| row.contains(name)),
                "`{name}` is installed and the drawer did not list it: {rows:?}"
            );
        }
    }

    #[test]
    fn the_profile_belongs_to_the_highlighted_name_and_to_no_other() {
        let rows = panel(&agent_menu(), Paint::Off);
        let joined = rows.join("\n");
        assert!(joined.contains("Reconnaissance"), "{joined}");
        assert!(joined.contains("Reads before it writes."), "{joined}");
        assert!(!joined.contains("Drafting"), "{joined}");
        assert!(!joined.contains("Keeps sentences short."), "{joined}");
    }

    #[test]
    fn the_profile_follows_the_cursor() {
        let mut m = agent_menu();
        m.key(MenuKey::Down);
        let joined = panel(&m, Paint::Off).join("\n");
        assert!(joined.contains("Drafting"), "{joined}");
        assert!(!joined.contains("Reconnaissance"), "{joined}");
    }

    #[test]
    fn the_running_agent_is_marked_so_a_no_op_enter_is_explained() {
        let mut m = agent_menu();
        let rows = panel(&m, Paint::Off);
        let scout = rows.iter().find(|r| r.contains("scout")).unwrap();
        assert!(scout.contains("(current)"), "{rows:?}");
        assert!(m.agent_switch().is_none());

        m.key(MenuKey::Down);
        let rows = panel(&m, Paint::Off);
        let writer = rows.iter().find(|r| r.contains("writer")).unwrap();
        assert!(!writer.contains("(current)"), "{rows:?}");
        assert_eq!(m.agent_switch().as_deref(), Some("writer"));
    }

    #[test]
    fn a_drawer_with_no_agents_draws_nothing_rather_than_an_empty_frame() {
        let mut m = Menu::new(vec![ModeEntry::new("Deep Reasoning", &[])], vec![], vec![]);
        m.key(MenuKey::Toggle);
        m.key(MenuKey::Right);
        m.key(MenuKey::Right);
        assert!(panel(&m, Paint::Off).is_empty());
    }

    #[test]
    fn the_model_slot_still_has_no_panel() {
        let mut m = agent_menu();
        m.key(MenuKey::Left);
        assert_eq!(m.slot(), Slot::Model);
        assert!(panel(&m, Paint::Off).is_empty());
    }

    #[test]
    fn a_profile_field_the_manifest_left_empty_says_so() {
        let mut m = agent_menu();
        m.agents[0].role = String::new();
        let joined = panel(&m, Paint::Off).join("\n");
        assert!(joined.contains("role     not declared"), "{joined}");
    }

    #[test]
    fn a_profile_cannot_repaint_the_screen_or_take_rows_the_redraw_did_not_count() {
        let dangerous = "first\nsecond\x1b[2Jcleared\ttab";
        let text = profile_text(dangerous);
        assert!(!text.contains('\n'), "{text:?}");
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(!text.contains('\t'), "{text:?}");
        assert_eq!(text, "first second [2Jcleared tab");
    }

    #[test]
    fn a_long_persona_is_cut_rather_than_wrapping_the_dropdown() {
        let text = profile_text(&"x".repeat(PROFILE_WIDTH * 2));
        assert_eq!(text.chars().count(), PROFILE_WIDTH);
        assert!(text.ends_with("..."));
    }

    #[test]
    fn a_persona_written_with_smart_quotes_is_sanitized_for_putty() {
        let text = profile_text("it\u{2019}s \u{2014} terse");
        assert_eq!(text, "it's - terse");
        assert!(super::super::term::is_putty_safe(&text));
    }

    #[test]
    fn the_agent_panel_draws_only_in_courier_new_safe_characters() {
        let rows = panel(&agent_menu(), Paint::On);
        assert!(!rows.is_empty());
        for line in &rows {
            assert!(
                super::super::term::is_putty_safe(&strip_ansi(line)),
                "{line:?}"
            );
        }
    }
}

#[cfg(test)]
mod partial_cost_tests {
    #[test]
    fn an_unpriced_part_takes_the_total_off_the_bar_rather_than_showing_a_sum_that_leaves_it_out() {
        let readouts = super::Readouts { cost_before_this_run: Some(1.25), reported_cost: Some(0.5), cost_missed: true, ..Default::default() };
        assert_eq!(readouts.session_cost_shown(), None);
        assert_eq!(super::Readouts { cost_before_this_run: Some(1.25), reported_cost: Some(0.5), ..Default::default() }.session_cost_shown(), Some(1.75));
    }
}

#[cfg(test)]
mod token_rate_tests {
    use super::{Counted, DecodeMeter, Readouts, WhatStreamed, TokenRate};
    use std::time::{Duration, Instant};

    fn paced(chunks: &[&str], gap: Duration) -> DecodeMeter {
        let start = Instant::now();
        let mut meter = DecodeMeter::default();
        for (at, chunk) in chunks.iter().enumerate() {
            meter.streamed(chunk, start + gap * at as u32);
        }
        meter
    }

    const ALL_STREAMED: WhatStreamed = WhatStreamed { every_counted_token: true, output_count_holds_the_reasoning: true };

    const NOT_ALL_STREAMED: WhatStreamed = WhatStreamed { every_counted_token: false, output_count_holds_the_reasoning: true };

    fn usage(out: u64, reasoning: Option<u64>) -> crate::gateway::Usage {
        crate::gateway::Usage { tokens_out: Some(out), reasoning_tokens: reasoning, ..Default::default() }
    }

    fn bar(rate: Option<TokenRate>) -> String {
        let readouts = Readouts { token_rate: rate, ..Default::default() };
        super::render(&super::Menu::new(vec![], vec![], vec![]), &readouts, 160, super::Paint::Off).lines[1].clone()
    }

    const EIGHTY: &str = "eighty bytes of streamed answer text, written out to be exactly that long here..";

    #[test]
    fn a_reported_count_after_the_first_chunk_is_divided_by_the_time_from_the_first_streamed_token_to_the_last() {
        assert_eq!(EIGHTY.len(), 80);
        let meter = paced(&[EIGHTY, EIGHTY, EIGHTY], Duration::from_secs(1));
        let rate = meter.finished(Some(&usage(120, None)), ALL_STREAMED).expect("a streamed request with a count has a rate");
        assert_eq!((rate.tokens, rate.seconds, rate.counted, rate.streaming), (100, 2.0, Counted::Reported, false), "the first chunk's 20 tokens arrived at the clock's start and are not in the window");
        assert_eq!(rate.per_second(), 50.0);
        assert_eq!(rate.rate_label(), "50.0 tok/s avg");
        assert_eq!(rate.rate_readout(), serde_json::json!({"per_second": 50.0, "tokens": 100, "seconds": 2.0, "counted": "reported", "streaming": false}));
        assert!(bar(Some(rate)).contains("Speed 50.0 tok/s avg"), "{}", bar(Some(rate)));
    }

    #[test]
    fn each_provider_s_reported_count_is_the_text_it_streamed_whether_its_output_count_holds_the_reasoning_or_not() {
        let texts = [EIGHTY, EIGHTY, EIGHTY];
        let gemini = {
            let mut mapper = crate::gateway::gemini::Mapper::new();
            for (at, text) in texts.iter().enumerate() {
                let mut frame = serde_json::json!({"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}}]});
                if at + 1 == texts.len() {
                    frame["candidates"][0]["finishReason"] = "STOP".into();
                    frame["usageMetadata"] = serde_json::json!({"promptTokenCount": 11, "candidatesTokenCount": 120, "thoughtsTokenCount": 30});
                }
                mapper.chunk(&frame.to_string()).unwrap();
            }
            mapper.finish(1).unwrap()
        };
        let openai = {
            let mut mapper = crate::gateway::openai::Mapper::new();
            for text in texts {
                mapper.frame(&serde_json::json!({"choices": [{"delta": {"content": text}}]}).to_string()).unwrap();
            }
            mapper.frame(&serde_json::json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}).to_string()).unwrap();
            mapper.frame(&serde_json::json!({"choices": [], "usage": {"prompt_tokens": 11, "completion_tokens": 150, "completion_tokens_details": {"reasoning_tokens": 30}}}).to_string()).unwrap();
            mapper.finish(1).unwrap()
        };
        let anthropic = {
            let mut mapper = crate::gateway::anthropic::Mapper::new();
            mapper.frame(None, r#"{"type":"message_start","message":{"usage":{"input_tokens":11}}}"#).unwrap();
            mapper.frame(None, r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#).unwrap();
            for text in texts {
                mapper.frame(None, &serde_json::json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}).to_string()).unwrap();
            }
            mapper.frame(None, r#"{"type":"content_block_stop","index":0}"#).unwrap();
            mapper.frame(None, r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":120}}"#).unwrap();
            mapper.frame(None, r#"{"type":"message_stop"}"#).unwrap();
            mapper.finish(1).unwrap()
        };
        let counted: Vec<(&str, Option<(u64, Counted)>)> = [
            ("Gemini, whose candidates count leaves its 30 thoughts out", gemini),
            ("OpenAI, whose completion count holds its 30 reasoning tokens", openai),
            ("Anthropic, with no thinking", anthropic),
        ]
        .into_iter()
        .map(|(provider, response)| {
            let rate = paced(&texts, Duration::from_secs(1)).finished(response.usage.as_ref(), super::every_counted_token_streamed(&response));
            (provider, rate.map(|rate| (rate.tokens, rate.counted)))
        })
        .collect();
        let wrong: Vec<_> = counted.iter().filter(|(_, rate)| *rate != Some((100, Counted::Reported))).collect();
        assert!(wrong.is_empty(), "these providers' reported rates did not count the 100 tokens that streamed after the first chunk: {wrong:?}");
    }

    #[test]
    fn each_provider_s_streamed_thinking_reaches_the_meter_as_thinking_and_never_as_answer_text() {
        let kinds = |chunks: Vec<crate::gateway::StreamChunk>| -> Vec<(&'static str, String)> {
            chunks.into_iter().filter_map(|chunk| match chunk {
                crate::gateway::StreamChunk::ReasoningDelta(text) => Some(("thinking", text)),
                crate::gateway::StreamChunk::TextDelta(text) => Some(("answer", text)),
                _ => None,
            }).collect()
        };
        let mut openai = crate::gateway::openai::Mapper::new();
        let mut said = kinds(openai.frame(&serde_json::json!({"choices": [{"delta": {"reasoning_content": "weighing it up"}}]}).to_string()).unwrap());
        said.extend(kinds(openai.frame(&serde_json::json!({"choices": [{"delta": {"reasoning": "still weighing"}}]}).to_string()).unwrap()));
        said.extend(kinds(openai.frame(&serde_json::json!({"choices": [{"delta": {"content": "Done."}}]}).to_string()).unwrap()));
        assert_eq!(said, vec![("thinking", "weighing it up".to_string()), ("thinking", "still weighing".to_string()), ("answer", "Done.".to_string())], "OpenAI-style reasoning");

        let mut anthropic = crate::gateway::anthropic::Mapper::new();
        anthropic.frame(None, r#"{"type":"message_start","message":{"usage":{"input_tokens":11}}}"#).unwrap();
        anthropic.frame(None, r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#).unwrap();
        let mut said = kinds(anthropic.frame(None, r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"weighing it up"}}"#).unwrap());
        said.extend(kinds(anthropic.frame(None, r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"c2lnbmVk"}}"#).unwrap()));
        anthropic.frame(None, r#"{"type":"content_block_stop","index":0}"#).unwrap();
        anthropic.frame(None, r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#).unwrap();
        said.extend(kinds(anthropic.frame(None, r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done."}}"#).unwrap()));
        assert_eq!(said, vec![("thinking", "weighing it up".to_string()), ("answer", "Done.".to_string())], "Anthropic thinking, with its signature kept out of the meter");

        let mut gemini = crate::gateway::gemini::Mapper::new();
        let said = kinds(gemini.chunk(&serde_json::json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "weighing it up", "thought": true}, {"text": "Done."}]}}]}).to_string()).unwrap());
        assert_eq!(said, vec![("thinking", "weighing it up".to_string()), ("answer", "Done.".to_string())], "Gemini thought parts");
    }

    #[test]
    fn a_live_rate_is_the_last_two_seconds_and_the_finished_rate_counts_the_thinking_that_streamed() {
        let start = std::time::Instant::now();
        let mut meter = DecodeMeter::default();
        for at in 0..10u64 {
            meter.reasoned(EIGHTY, start + Duration::from_millis(at * 1000));
        }
        for at in 10..20u64 {
            meter.streamed(EIGHTY, start + Duration::from_millis(9000 + (at - 9) * 100));
        }
        let live = meter.rate_while_streaming(start + Duration::from_secs(11)).expect("a live rate");
        assert!(live.streaming && live.counted == Counted::Estimated, "{live:?}");
        let whole = meter.rate(DecodeMeter::estimate(meter.bytes), Counted::Estimated, true).expect("the control failed: no running rate");
        assert!(live.seconds <= super::LIVE_WINDOW.as_secs_f64() + 0.001 && (live.per_second() - whole.per_second()).abs() > 1.0, "the live rate was the running average since the first token, not the last two seconds: live {live:?}, whole {whole:?}");
        let out = DecodeMeter::estimate(meter.bytes);
        let rate = meter.finished(Some(&usage(out, Some(DecodeMeter::estimate(10 * 80)))), NOT_ALL_STREAMED).expect("a finished rate");
        assert_eq!(rate.counted, Counted::Reported, "a count whose thinking streamed was not reported: {rate:?}");
        assert_eq!(rate.tokens, out - 20, "the reported count did not hold the thinking that streamed: {rate:?}");
        assert!(rate.rate_label().ends_with(" tok/s avg"), "{}", rate.rate_label());
    }

    #[test]
    fn a_count_whose_thinking_cannot_be_checked_against_the_thinking_that_streamed_is_an_estimate() {
        let start = std::time::Instant::now();
        let mut meter = DecodeMeter::default();
        for at in 0..10u64 {
            meter.reasoned(EIGHTY, start + Duration::from_millis(at * 200));
        }
        for at in 10..15u64 {
            meter.streamed(EIGHTY, start + Duration::from_millis(at * 200));
        }
        let streamed_thinking = DecodeMeter::estimate(10 * 80);
        let out = DecodeMeter::estimate(meter.bytes);
        let checked = meter.finished(Some(&usage(out, Some(streamed_thinking))), NOT_ALL_STREAMED).expect("a rate");
        assert_eq!(checked.counted, Counted::Reported, "the control failed: a thinking count matching the thinking that streamed was not reported: {checked:?}");
        let answer = out - streamed_thinking;
        for (what, counted) in [
            ("a count that names no thinking, as a provider that streams a summary of it gives", usage(out + streamed_thinking / 2, None)),
            ("a thinking count over twice the thinking that streamed", usage(answer + 5 * streamed_thinking / 2, Some(5 * streamed_thinking / 2))),
        ] {
            assert!(counted.tokens_out.unwrap() <= DecodeMeter::estimate(meter.bytes) * super::SHOWN_TEXT_PER_COUNTED_TOKEN, "the control failed: {what} is caught by the older cap on the whole count, so this row cannot see the thinking check");
            let rate = meter.finished(Some(&counted), NOT_ALL_STREAMED).expect("a rate");
            assert_eq!(rate.counted, Counted::Estimated, "{what} was shown as a reported average: {rate:?}");
            assert!(rate.rate_label().starts_with("about ") && rate.rate_label().ends_with(" avg"), "{}", rate.rate_label());
        }
    }

    #[test]
    fn a_live_rate_needs_a_second_of_the_last_two_and_a_burst_after_a_stall_shows_none() {
        let start = std::time::Instant::now();
        let mut meter = DecodeMeter::default();
        for at in 0..15u64 {
            meter.streamed(EIGHTY, start + Duration::from_millis(at * 200));
        }
        let steady = meter.rate_while_streaming(start + Duration::from_millis(2800)).expect("the control failed: a steady stream told no live rate");
        assert!((steady.per_second() - 100.0).abs() < 1.0, "the control failed: a steady 20 tokens every 200 ms was not about 100 a second: {steady:?}");
        for at in 0..20u64 {
            meter.streamed(EIGHTY, start + Duration::from_millis(8000 + at * 25));
        }
        assert_eq!(meter.rate_while_streaming(start + Duration::from_millis(8500)), None, "a burst of buffered chunks after a stall, half a second long, was told as a live rate");
        let mut slow = DecodeMeter::default();
        for at in 0..3u64 {
            slow.streamed(EIGHTY, start + Duration::from_millis(at * 1500));
        }
        assert_eq!(slow.rate_while_streaming(start + Duration::from_millis(3000)), None, "a stream with too few chunks in the last two seconds was told as live from its running average");
    }

    #[test]
    fn thinking_counts_match_the_stream_within_one_quarter_in_both_directions() {
        let start = Instant::now();
        let mut meter = DecodeMeter::default();
        for at in 0..10u64 {
            meter.reasoned(EIGHTY, start + Duration::from_millis(at * 200));
        }
        for at in 10..15u64 {
            meter.streamed(EIGHTY, start + Duration::from_millis(at * 200));
        }
        for separate in [false, true] {
            for (thinking, expected) in [(200, Counted::Reported), (150, Counted::Reported), (250, Counted::Reported), (300, Counted::Estimated), (149, Counted::Estimated), (251, Counted::Estimated), (400, Counted::Estimated), (100, Counted::Estimated)] {
                let output = if separate { 100 } else { 100 + thinking };
                let rate = meter.finished(Some(&usage(output, Some(thinking))), super::WhatStreamed { every_counted_token: true, output_count_holds_the_reasoning: !separate }).unwrap();
                assert_eq!(rate.counted, expected, "thinking={thinking}, separate={separate}: {rate:?}");
            }
        }
    }

    #[test]
    fn a_buffered_head_after_a_stall_does_not_raise_the_live_rate() {
        for resumed_at in [4000, 8000] {
            let start = Instant::now();
            let mut meter = DecodeMeter::default();
            for at in 0..15u64 {
                meter.streamed(EIGHTY, start + Duration::from_millis(at * 200));
            }
            let steady = meter.rate_while_streaming(start + Duration::from_millis(2800)).unwrap();
            for at in 0..20u64 {
                meter.streamed(EIGHTY, start + Duration::from_millis(resumed_at + at * 25));
            }
            for at in 1..=20u64 {
                let now = start + Duration::from_millis(resumed_at + 475 + at * 200);
                meter.streamed(EIGHTY, now);
                if let Some(rate) = meter.rate_while_streaming(now) {
                    assert!(rate.per_second() <= steady.per_second() + 1.0, "a stalled burst raised the rate: {rate:?}, steady={steady:?}, resumed_at={resumed_at}");
                }
            }
            let recovered = meter.rate_while_streaming(start + Duration::from_millis(resumed_at + 5075)).unwrap();
            assert!((recovered.per_second() - steady.per_second()).abs() < 1.0, "{recovered:?}");
            let finished = meter.finished(Some(&usage(1100, None)), ALL_STREAMED).unwrap();
            assert_eq!((finished.tokens, finished.counted), (1080, Counted::Reported), "the live window lost tokens from the whole reply: {finished:?}");
        }
    }

    #[test]
    fn reasoning_the_provider_counts_apart_is_taken_out_of_a_reported_count() {
        let meter = paced(&[EIGHTY, EIGHTY, EIGHTY], Duration::from_secs(1));
        let rate = meter.finished(Some(&usage(150, Some(30))), ALL_STREAMED).expect("a rate");
        assert_eq!((rate.tokens, rate.counted), (100, Counted::Reported));
    }

    #[test]
    fn a_count_that_holds_reasoning_the_stream_never_showed_is_not_called_reported() {
        let visible = "abcd".repeat(200);
        let chunks: Vec<&str> = visible.as_bytes().chunks(4).map(|chunk| std::str::from_utf8(chunk).unwrap()).collect();
        let meter = paced(&chunks, Duration::from_millis(20));
        let rate = meter.finished(Some(&usage(2_200, None)), ALL_STREAMED).expect("visible text has a rate");
        assert_eq!(rate.counted, Counted::Estimated, "2,000 hidden reasoning tokens over 200 visible ones were shown as a reported rate: {rate:?}");
        assert_eq!(rate.tokens, 199);
        assert!((rate.per_second() - 50.0).abs() < 0.1, "{rate:?}");
        assert!(rate.rate_label().starts_with("about "), "{}", rate.rate_label());
        let control = meter.finished(Some(&usage(200, None)), ALL_STREAMED).expect("a rate");
        assert_eq!(control.counted, Counted::Reported, "the control failed: a count matching the visible stream was not reported: {control:?}");
    }

    #[test]
    fn without_a_reported_count_the_rate_is_an_estimate_and_says_so() {
        let meter = paced(&["abcdefghij", "abcdefghij", "abcdefghij", "abcdefghij"], Duration::from_millis(500));
        for usage in [None, Some(crate::gateway::Usage::default()), Some(usage(0, None))] {
            let rate = meter.finished(usage.as_ref(), ALL_STREAMED).expect("streamed text has an estimated rate");
            assert_eq!((rate.tokens, rate.counted), (7, Counted::Estimated), "{usage:?}");
            assert_eq!(rate.per_second(), 4.7);
            assert_eq!(rate.rate_label(), "about 5 tok/s avg");
            assert_eq!(rate.rate_readout()["counted"], "estimated");
            assert!(bar(Some(rate)).contains("Speed about 5 tok/s avg"), "{}", bar(Some(rate)));
        }
    }

    #[test]
    fn a_request_with_no_tokens_shows_no_rate() {
        assert_eq!(DecodeMeter::default().finished(Some(&usage(40, None)), ALL_STREAMED), None, "a request that streamed nothing showed a rate");
        assert_eq!(paced(&["", ""], Duration::from_secs(1)).finished(Some(&usage(40, None)), ALL_STREAMED), None, "empty deltas started the clock");
        assert_eq!(paced(&["only"], Duration::from_secs(1)).finished(Some(&usage(1, None)), ALL_STREAMED), None, "one chunk has no time to divide by");
        assert!(!bar(None).contains("tok/s"), "{}", bar(None));
        assert!(bar(None).contains("Model"), "the control failed: the bar was not drawn: {}", bar(None));
    }

    #[test]
    fn the_live_rate_is_an_estimate_told_at_most_twice_a_second() {
        let start = Instant::now();
        let mut meter = DecodeMeter::default();
        meter.streamed("abcd", start);
        assert_eq!(meter.rate_while_streaming(start), None, "one chunk has no rate");
        meter.streamed("abcd", start + Duration::from_secs(1));
        assert_eq!(meter.rate_while_streaming(start + Duration::from_secs(1)), None, "one gap was measured as a rate");
        meter.streamed("abcd", start + Duration::from_millis(1200));
        let told = meter.rate_while_streaming(start + Duration::from_millis(1200)).expect("two gaps over 1.2 s have a rate");
        assert_eq!((told.tokens, told.counted, told.streaming), (2, Counted::Estimated, true));
        meter.streamed("abcd", start + Duration::from_millis(1400));
        assert_eq!(meter.rate_while_streaming(start + Duration::from_millis(1400)), None, "the rate was told again within half a second");
        meter.streamed("abcd", start + Duration::from_millis(1800));
        assert_eq!(meter.rate_while_streaming(start + Duration::from_millis(1800)).map(|rate| rate.tokens), Some(4));
    }

    #[test]
    fn chunks_parsed_from_one_provider_event_have_no_rate() {
        let at_once = paced(&[EIGHTY, EIGHTY, EIGHTY], Duration::ZERO);
        assert_eq!(at_once.finished(Some(&usage(120, None)), ALL_STREAMED), None, "chunks that arrived together were divided by no time at all");
        let microseconds = paced(&[EIGHTY, EIGHTY, EIGHTY, EIGHTY], Duration::from_micros(20));
        assert_eq!(microseconds.finished(Some(&usage(160, None)), ALL_STREAMED), None, "a burst parsed from one event showed a rate of millions of tokens a second");
        let two_chunks = paced(&[EIGHTY, EIGHTY], Duration::from_secs(1));
        assert_eq!(two_chunks.finished(Some(&usage(80, None)), ALL_STREAMED), None, "a single gap was shown as a rate");
        let paced_out = paced(&[EIGHTY, EIGHTY, EIGHTY], Duration::from_millis(150));
        let rate = paced_out.finished(Some(&usage(120, None)), ALL_STREAMED).expect("the control failed: chunks 150 ms apart have no rate");
        assert_eq!((rate.tokens, rate.counted), (100, Counted::Reported));
    }

    #[test]
    fn a_count_that_may_hold_thinking_the_stream_never_showed_is_an_estimate() {
        let visible = "abcd".repeat(200);
        let chunks: Vec<&str> = visible.as_bytes().chunks(4).map(|chunk| std::str::from_utf8(chunk).unwrap()).collect();
        let meter = paced(&chunks, Duration::from_millis(20));
        let unshown = meter.finished(Some(&usage(350, None)), NOT_ALL_STREAMED).expect("visible text has a rate");
        assert_eq!(unshown.counted, Counted::Estimated, "a count holding 150 thinking tokens the stream never showed was called reported: {unshown:?}");
        assert!((unshown.per_second() - 50.0).abs() < 0.1, "{unshown:?}");
        let control = meter.finished(Some(&usage(350, None)), ALL_STREAMED).expect("a rate");
        assert_eq!(control.counted, Counted::Reported, "the control failed: a count known to hold only streamed tokens was not reported: {control:?}");
    }

    #[test]
    fn only_a_reply_that_says_what_it_did_not_stream_has_its_count_believed() {
        let reply = |usage: Option<crate::gateway::Usage>, content: Option<crate::gateway::ProviderContent>| crate::gateway::CompletionResponse {
            provider_content: content,
            content: Some("Done.".into()),
            tool_calls: Vec::new(),
            finish_reason: crate::gateway::FinishReason::Stop,
            usage,
            served_model: None,
            served_by: None,
            latency_ms: 1,
            usage_object: None,
            usage_not_asked: false,
        };
        let block = |kind: &str| serde_json::json!({"type": kind});
        let cases = [
            ("reasoning reported apart", reply(Some(usage(90, Some(0))), None), true),
            ("a count with nothing said about reasoning", reply(Some(usage(90, None)), None), false),
            ("no usage", reply(None, None), false),
            ("Anthropic text only", reply(Some(usage(90, None)), Some(crate::gateway::ProviderContent::Anthropic(vec![block("text")]))), true),
            ("Anthropic thinking", reply(Some(usage(90, None)), Some(crate::gateway::ProviderContent::Anthropic(vec![block("thinking"), block("text")]))), false),
            ("Anthropic redacted thinking", reply(Some(usage(90, None)), Some(crate::gateway::ProviderContent::Anthropic(vec![block("redacted_thinking"), block("text")]))), false),
            ("Gemini text only", reply(Some(usage(90, None)), Some(crate::gateway::ProviderContent::Gemini(vec![serde_json::json!({"text": "Done."})]))), true),
            ("Gemini thought", reply(Some(usage(90, None)), Some(crate::gateway::ProviderContent::Gemini(vec![serde_json::json!({"text": "hm", "thought": true})]))), false),
        ];
        let wrong: Vec<&str> = cases.iter().filter(|(_, response, expected)| super::every_counted_token_streamed(response).every_counted_token != *expected).map(|(name, _, _)| *name).collect();
        assert!(wrong.is_empty(), "these replies were judged wrongly for whether their count holds only what streamed: {wrong:?}");
    }
}
