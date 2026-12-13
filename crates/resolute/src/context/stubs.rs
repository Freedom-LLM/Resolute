pub const ARG_TRUNCATE_CHARS: usize = 80;

pub const INGESTION_HEAD_LINES: usize = 5;
pub const INGESTION_TAIL_LINES: usize = 5;

pub fn human_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 10.0 {
        format!("{kb:.1}KB")
    } else if kb < 1024.0 {
        format!("{}KB", kb.round() as u64)
    } else {
        format!("{:.1}MB", kb / 1024.0)
    }
}

pub fn truncate_args(args: &str) -> String {
    if args.chars().count() <= ARG_TRUNCATE_CHARS {
        return args.to_string();
    }
    args.chars().take(ARG_TRUNCATE_CHARS).collect()
}

pub fn stub_header(tool: &str, args: &str) -> String {
    if args.is_empty() {
        return tool.to_string();
    }
    format!("{tool} {}", truncate_args(args))
}

pub fn args_summary(args: Option<&serde_json::Value>) -> String {
    let Some(args) = args else {
        return String::new();
    };
    if let Some(path) = args.get("path").and_then(serde_json::Value::as_str) {
        return match args.get("pattern").and_then(serde_json::Value::as_str) {
            Some(pattern) => format!("\"{pattern}\" in {path}"),
            None => path.to_string(),
        };
    }
    for key in ["command", "pattern", "url", "query", "name"] {
        if let Some(value) = args.get(key).and_then(serde_json::Value::as_str) {
            return format!("\"{value}\"");
        }
    }
    String::new()
}

pub fn boundary_stub(seq: u64, tool: &str, args: &str, bytes: usize) -> String {
    format!(
        "[seq {seq}: {} - {} - pruned, retrievable]",
        stub_header(tool, args),
        human_bytes(bytes)
    )
}

const UNSTORED_NOTICE: &str = "NOT STORED: there was not enough room on the disk to file it, so it cannot be retrieved. Free some space - `/context review` goes through your file cabinet - and run the tool again.";

pub fn unstored_stub(seq: u64, tool: &str, bytes: usize) -> String {
    format!("[seq {seq}: {tool} - {} - {UNSTORED_NOTICE}]", human_bytes(bytes))
}

pub fn is_unstored_notice(content: &str, seq: u64, tool: &str) -> bool {
    content.starts_with(&format!("[seq {seq}: {tool} - "))
        && content.ends_with(&format!(" - {UNSTORED_NOTICE}]"))
}

pub const INGESTION_MARKER: &str = "- stubbed at ingestion]";

pub fn ingestion_stub(
    seq: u64,
    tool: &str,
    args: &str,
    bytes: usize,
    content: &str,
    index: &str,
) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let index = if index.is_empty() {
        String::new()
    } else {
        format!("{index}\n")
    };

    if lines.len() <= INGESTION_HEAD_LINES + INGESTION_TAIL_LINES {
        return format!(
            "[seq {seq}: {} - {} {INGESTION_MARKER}\n{index}{}\n\
             [retrievable via Retrieve tool]",
            stub_header(tool, args),
            human_bytes(bytes),
            content.trim_end_matches('\n')
        );
    }

    let head: Vec<&str> = lines.iter().take(INGESTION_HEAD_LINES).copied().collect();
    let tail: Vec<&str> = lines
        .iter()
        .skip(lines.len().saturating_sub(INGESTION_TAIL_LINES))
        .copied()
        .collect();
    let left_out_lines = lines.len() - head.len() - tail.len();
    let shown_bytes: usize = head.iter().chain(tail.iter()).map(|line| line.len() + 1).sum();
    format!(
        "[seq {seq}: {} - {} {INGESTION_MARKER}\n{index}\
         --- head ({} lines) ---\n{}\n\
         [... {left_out_lines} lines, {} bytes omitted ...]\n\
         --- tail ({} lines) ---\n{}\n\
         [retrievable via Retrieve tool]",
        stub_header(tool, args),
        human_bytes(bytes),
        head.len(),
        head.join("\n"),
        content.len().saturating_sub(shown_bytes),
        tail.len(),
        tail.join("\n")
    )
}

pub const STUB_EDGE_BYTES: usize = 2_000;

pub fn ingestion_stub_capped(
    seq: u64,
    tool: &str,
    args: &str,
    bytes: usize,
    content: &str,
    index: &str,
    ceiling: usize,
) -> String {
    let limit = bytes.min(ceiling.max(MIN_CEILING));

    let edge_for = |index: &str| {
        let overhead = ingestion_stub(seq, tool, args, bytes, "", index).len();
        (limit.saturating_sub(overhead + ELISION_BYTES) / 2).min(STUB_EDGE_BYTES)
    };
    let pair = |index: &str| {
        [
            ingestion_stub(seq, tool, args, bytes, content, index),
            ingestion_stub(
                seq,
                tool,
                args,
                bytes,
                &byte_bounded_to(content, edge_for(index)),
                index,
            ),
        ]
    };
    let smallest_that_fits = |set: &[String]| {
        set.iter()
            .filter(|c| c.len() < limit)
            .min_by_key(|c| c.len())
            .cloned()
    };

    let with_card = pair(index);
    if let Some(fits) = smallest_that_fits(&with_card) {
        return fits;
    }
    let without_card = pair("");
    if let Some(fits) = smallest_that_fits(&without_card) {
        return fits;
    }
    with_card
        .into_iter()
        .chain(without_card)
        .min_by_key(String::len)
        .unwrap_or_default()
}

const ELISION_BYTES: usize = 48;

const MIN_CEILING: usize = 256;

pub fn byte_bounded_to(content: &str, edge: usize) -> String {
    if content.len() <= edge * 2 {
        return content.to_string();
    }
    let head_end = crate::cli::ui::sanitize::cluster_start_at_or_before(content, edge);
    let tail_start = crate::cli::ui::sanitize::cluster_start_at_or_after(content, content.len() - edge);
    format!(
        "{}\n[... {} bytes omitted ...]\n{}",
        &content[..head_end],
        content.len() - head_end - (content.len() - tail_start),
        &content[tail_start..]
    )
}

pub fn stale_stub(seq: u64, tool: &str, args: &str, bytes: usize, detail: &str) -> String {
    format!(
        "[seq {seq}: {} - {} - STALE: {detail}]",
        stub_header(tool, args),
        human_bytes(bytes)
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pruned {
    pub seq: u64,
    pub tool: String,
    pub bytes: usize,
}

pub fn collapse(pruned: &[Pruned]) -> Option<String> {
    let first = pruned.first()?;
    if pruned.len() == 1 {
        return Some(boundary_stub(first.seq, &first.tool, "", first.bytes));
    }

    let last = pruned.last().expect("non-empty");
    let total: usize = pruned.iter().map(|p| p.bytes).sum();

    let mut counts: Vec<(String, usize)> = Vec::new();
    for entry in pruned {
        match counts.iter_mut().find(|(tool, _)| *tool == entry.tool) {
            Some((_, n)) => *n += 1,
            None => counts.push((entry.tool.clone(), 1)),
        }
    }
    let breakdown: Vec<String> = counts
        .iter()
        .map(|(tool, n)| format!("{tool} x{n}"))
        .collect();

    Some(format!(
        "[seqs {}-{}: {} results pruned ({}) - {} total - retrievable]",
        first.seq,
        last.seq,
        pruned.len(),
        breakdown.join(", "),
        human_bytes(total)
    ))
}

pub fn restub_seq(original_seq: u64, rerun_seq: Option<u64>) -> u64 {
    rerun_seq.unwrap_or(original_seq)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Receipt {
    pub enabled: bool,
    pub current_tail_tokens: u64,
    pub saved_by_pruning: u64,
    pub saved_by_ingestion_stubbing: u64,
    pub compaction_events: u32,
    pub compaction_spans: Vec<(u64, u64)>,
    pub retrievals_current: u32,
    pub retrievals_fresh_rerun: u32,
    pub retrievals_stale_labeled: u32,
    pub pins: Vec<u64>,
    pub thrashing: bool,
}

impl Receipt {
    pub fn counterfactual_tokens(&self, peak_tokens: u64) -> u64 {
        peak_tokens + self.saved_by_pruning + self.saved_by_ingestion_stubbing
    }

    pub fn tokens_saved(&self) -> u64 {
        self.saved_by_pruning + self.saved_by_ingestion_stubbing
    }

    pub fn reduction_percent(&self, peak_tokens: u64) -> f64 {
        let counterfactual = self.counterfactual_tokens(peak_tokens);
        if counterfactual == 0 {
            return 0.0;
        }
        self.tokens_saved() as f64 / counterfactual as f64 * 100.0
    }

    pub fn render_live_status(&self) -> String {
        format!(
            "Context Management: {}\n\
             Current tail: {} tokens\n\
             Session start: 0 tokens",
            if self.enabled { "ON" } else { "OFF" },
            self.current_tail_tokens,
        )
    }

    pub fn render_detail(&self) -> String {
        let pins = if self.pins.is_empty() {
            "0".to_string()
        } else {
            format!(
                "{} ({})",
                self.pins.len(),
                self.pins
                    .iter()
                    .map(|seq| format!("seq {seq}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let compactions = match self.compaction_spans.is_empty() {
            true => self.compaction_events.to_string(),
            false => format!(
                "{} (seqs {})",
                self.compaction_events.max(self.compaction_spans.len() as u32),
                self.compaction_spans
                    .iter()
                    .map(|(from, to)| format!("{from}-{to}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        format!(
            "Tokens saved (pruning): {} tokens, {BYTES_NOT_TOKENS}\n\
             Tokens saved (ingestion stubbing): {} tokens, {BYTES_NOT_TOKENS}\n\
             Compaction events: {compactions}\n\
             Retrievals: {} ({} current, {} fresh_rerun, {} stale_labeled)\n\
             Pins: {pins}\n\
             Thrashing detected: {}",
            self.saved_by_pruning,
            self.saved_by_ingestion_stubbing,
            self.retrievals_current + self.retrievals_fresh_rerun + self.retrievals_stale_labeled,
            self.retrievals_current,
            self.retrievals_fresh_rerun,
            self.retrievals_stale_labeled,
            if self.thrashing { "yes" } else { "no" }
        )
    }

    pub fn render(&self) -> String {
        format!("{}\n{}", self.render_live_status(), self.render_detail())
    }

    pub fn from_log(events: &[crate::events::Event], pin_budget: usize) -> Receipt {
        let verdicts = |verdict: &str| {
            events
                .iter()
                .filter(|e| {
                    e.event_type == crate::context::staleness::RETRIEVED_EVENT
                        && e.payload.get("verdict").and_then(|v| v.as_str()) == Some(verdict)
                })
                .count() as u32
        };
        Receipt {
            retrievals_current: verdicts("current"),
            retrievals_fresh_rerun: verdicts("fresh_rerun"),
            retrievals_stale_labeled: verdicts("stale_labeled"),
            pins: crate::context::manager::pinned_seqs(events, pin_budget)
                .into_iter()
                .collect(),
            compaction_spans: compacted_seq_spans(events),
            ..Default::default()
        }
    }
}

pub fn compacted_seq_spans(events: &[crate::events::Event]) -> Vec<(u64, u64)> {
    events
        .iter()
        .filter(|e| e.event_type == crate::context::prune::COMPACTED_EVENT)
        .filter_map(|e| {
            let seq = |key: &str| e.payload.get(key).and_then(serde_json::Value::as_u64);
            Some((seq("from_seq")?, seq("to_seq")?))
        })
        .collect()
}

pub const BYTES_NOT_TOKENS: &str = "estimated at four bytes a token, not counted by the provider";

pub fn compaction_backstop_note(compaction_line: u64) -> String {
    format!("(compaction would have triggered at {compaction_line})")
}

pub const TOKEN_COUNT_CAVEAT: &str = "Peak and counterfactual are the provider's reported prompt tokens; \
     the pruning and ingestion-stub savings are counted locally, the same way pruning decides, \
     at four bytes a token. Not API-billed amounts: providers count system prompts, tool \
     definitions and cache hits differently. This is context economics, not cost.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_stub_keeps_its_pattern_beside_its_path() {
        let args = serde_json::json!({"pattern": "fn main", "path": "src"});
        assert_eq!(args_summary(Some(&args)), "\"fn main\" in src");
        let read = serde_json::json!({"path": "config.toml"});
        assert_eq!(args_summary(Some(&read)), "config.toml");
    }

    #[test]
    fn the_boundary_stub_carries_seq_tool_path_size_and_state() {
        assert_eq!(
            boundary_stub(41, "Read", "config.toml", 4300),
            "[seq 41: Read config.toml - 4.2KB - pruned, retrievable]"
        );
    }

    #[test]
    fn a_stub_is_self_describing_from_mechanical_fields_only() {
        let stub = boundary_stub(7, "Grep", "fn main src/", 900);
        assert!(stub.contains("seq 7"));
        assert!(stub.contains("Grep"));
        assert!(stub.contains("fn main src/"));
        assert!(stub.contains("retrievable"));
    }

    #[test]
    fn long_arguments_truncate_to_eighty_characters() {
        let long = "x".repeat(200);
        let stub = boundary_stub(1, "Bash", &long, 100);
        assert!(stub.contains(&"x".repeat(ARG_TRUNCATE_CHARS)));
        assert!(!stub.contains(&"x".repeat(ARG_TRUNCATE_CHARS + 1)));
    }

    #[test]
    fn the_ingestion_stub_keeps_the_head_and_the_tail() {
        let content = (1..=20)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let stub = ingestion_stub(53, "Bash", "npm test", 48_000, &content, "");
        assert!(stub.starts_with("[seq 53: Bash npm test - 47KB - stubbed at ingestion]"));
        assert!(stub.contains("line 1\nline 2"));
        assert!(stub.contains("line 20"));
        assert!(!stub.contains("line 10"), "the middle is dropped");
        assert!(stub.ends_with("[retrievable via Retrieve tool]"));
    }

    #[test]
    fn a_short_result_stubs_without_repeating_itself() {
        let stub = ingestion_stub(1, "Bash", "echo", 100, "a\nb\nc", "");
        assert_eq!(stub.matches("\nb").count(), 1, "{stub}");
    }

    #[test]
    fn a_stale_stub_says_what_changed() {
        assert_eq!(
            stale_stub(
                41,
                "Read",
                "config.toml",
                4300,
                "file modified by Write at seq 45"
            ),
            "[seq 41: Read config.toml - 4.2KB - STALE: file modified by Write at seq 45]"
        );
    }

    #[test]
    fn consecutive_stubs_from_one_cycle_collapse_to_a_line() {
        let pruned: Vec<Pruned> = [
            (41, "Read", 4000),
            (42, "Read", 3000),
            (43, "Read", 2000),
            (44, "Grep", 4000),
            (45, "Grep", 3000),
            (46, "Bash", 3000),
        ]
        .iter()
        .map(|(seq, tool, bytes)| Pruned {
            seq: *seq,
            tool: (*tool).to_string(),
            bytes: *bytes,
        })
        .collect();

        let line = collapse(&pruned).expect("collapses");
        assert!(line.starts_with("[seqs 41-46: 6 results pruned (Read x3, Grep x2, Bash x1)"));
        assert!(line.contains("retrievable"));
    }

    #[test]
    fn the_breakdown_is_in_the_order_things_happened() {
        let pruned = vec![
            Pruned {
                seq: 1,
                tool: "Zsh".into(),
                bytes: 10,
            },
            Pruned {
                seq: 2,
                tool: "Ack".into(),
                bytes: 10,
            },
        ];
        let line = collapse(&pruned).unwrap();
        assert!(line.contains("(Zsh x1, Ack x1)"), "{line}");
    }

    #[test]
    fn a_single_pruned_result_stays_a_single_stub() {
        let line = collapse(&[Pruned {
            seq: 41,
            tool: "Read".into(),
            bytes: 4300,
        }])
        .unwrap();
        assert!(line.starts_with("[seq 41:"), "{line}");
        assert!(!line.contains("seqs"), "{line}");
    }

    #[test]
    fn collapsing_nothing_produces_nothing() {
        assert_eq!(collapse(&[]), None);
    }

    #[test]
    fn the_collapsed_line_keeps_the_seq_range_so_individual_retrieval_still_works() {
        let pruned = vec![
            Pruned {
                seq: 41,
                tool: "Read".into(),
                bytes: 10,
            },
            Pruned {
                seq: 46,
                tool: "Read".into(),
                bytes: 10,
            },
        ];
        assert!(collapse(&pruned).unwrap().contains("seqs 41-46"));
    }

    #[test]
    fn a_re_run_re_stubs_against_the_re_runs_seq() {
        assert_eq!(restub_seq(41, Some(90)), 90);
        assert_eq!(restub_seq(41, None), 41);
    }

    fn receipt() -> Receipt {
        Receipt {
            enabled: true,
            current_tail_tokens: 12_400,
            saved_by_pruning: 47_200,
            saved_by_ingestion_stubbing: 18_600,
            compaction_events: 2,
            compaction_spans: vec![(30, 44), (52, 61)],
            retrievals_current: 3,
            retrievals_fresh_rerun: 1,
            retrievals_stale_labeled: 0,
            pins: vec![35, 48],
            thrashing: false,
        }
    }

    #[test]
    fn the_receipt_reports_both_savings_separately() {
        let rendered = receipt().render();
        assert!(rendered.contains("Tokens saved (pruning): 47200"));
        assert!(rendered.contains("Tokens saved (ingestion stubbing): 18600"));
        assert!(rendered.contains("Compaction events: 2 (seqs 30-44, 52-61)\n"), "{rendered}");
        let resumed = Receipt { compaction_events: 0, ..receipt() }.render();
        assert!(resumed.contains("Compaction events: 2 (seqs 30-44, 52-61)\n"), "a resumed session forgot what its log says was compacted:\n{resumed}");
        assert_eq!(
            rendered.matches(BYTES_NOT_TOKENS).count(),
            2,
            "a saving estimated from bytes reads as a provider's count:\n{rendered}"
        );
    }

    #[test]
    fn a_receipt_read_from_the_log_names_every_compacted_span() {
        let compacted = |seq: u64, from: u64, to: u64| {
            crate::events::Event::new(seq, "t", "s_test", crate::context::prune::COMPACTED_EVENT, serde_json::json!({"from_seq": from, "to_seq": to}).as_object().cloned().unwrap())
        };
        let receipt = Receipt::from_log(&[compacted(12, 3, 9), compacted(40, 20, 31)], 5);
        assert_eq!(receipt.compaction_spans, vec![(3, 9), (20, 31)]);
        assert!(receipt.render().contains("Compaction events: 2 (seqs 3-9, 20-31)"), "{}", receipt.render());
    }

    #[test]
    fn the_counterfactual_is_peak_plus_what_was_removed() {
        let r = receipt();
        assert_eq!(r.counterfactual_tokens(100_000), 165_800);
        assert_eq!(r.tokens_saved(), 65_800);
        assert!((r.reduction_percent(100_000) - 39.68).abs() < 0.1);
    }

    #[test]
    fn a_session_that_pruned_nothing_claims_no_saving() {
        let r = Receipt {
            enabled: false,
            ..Receipt::default()
        };
        assert_eq!(r.tokens_saved(), 0);
        assert_eq!(r.reduction_percent(0), 0.0, "no division by zero");
        assert!(r.render().contains("Context Management: OFF"));
    }

    #[test]
    fn the_receipt_counts_retrievals_by_verdict() {
        let rendered = receipt().render();
        assert!(rendered.contains("Retrievals: 4 (3 current, 1 fresh_rerun, 0 stale_labeled)"));
    }

    #[test]
    fn the_compaction_backstop_is_qualified_not_claimed_as_a_failure() {
        let note = compaction_backstop_note(190_000);
        assert!(note.contains("would have triggered"));
        assert!(!note.contains("exceeded"));
    }

    #[test]
    fn the_receipt_says_it_is_not_a_bill() {
        assert!(TOKEN_COUNT_CAVEAT.contains("Not API-billed"));
        assert!(TOKEN_COUNT_CAVEAT.contains("context economics, not cost"));
    }

    #[test]
    fn a_byte_size_renders_to_one_decimal_below_ten_kilobytes_and_whole_above() {
        assert_eq!(human_bytes(4300), "4.2KB");
        assert_eq!(human_bytes(48_000), "47KB");
        assert_eq!(human_bytes(18_800), "18KB");
        assert_eq!(human_bytes(512), "512B");
    }
}
