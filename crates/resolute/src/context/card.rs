use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::stubs;
use crate::sandbox::redaction::Redactor;

pub const MAX_ENTRIES: usize = 12;

pub const MAX_ENTRY_CHARS: usize = 90;

pub const QUOTE_PREFIX: &str = "| ";

const SAMPLE_BYTES: usize = 4096;

static TIMESTAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\d{4}-\d{2}-\d{2}[T ])?\d{2}:\d{2}:\d{2}").expect("valid"));

static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
          ^ \s*
          (?: export \s+ )? (?: default \s+ )?
          (?: pub (?: \( [a-z:]+ \) )? \s+ )?
          (?: async \s+ )? (?: unsafe \s+ )?
          (fn|def|class|struct|enum|impl|trait|func|function|interface|type|module|package)
          \s+
          ([A-Za-z_][A-Za-z0-9_]*)",
    )
    .expect("valid")
});

static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(\S.*?)\s*$").expect("valid"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Json,
    Log,
    Code,
    Prose,
    Binary,
    Plain,
}

impl Shape {
    pub fn as_str(self) -> &'static str {
        match self {
            Shape::Json => "json",
            Shape::Log => "log",
            Shape::Code => "source",
            Shape::Prose => "prose",
            Shape::Binary => "binary",
            Shape::Plain => "text",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub shape: Shape,
    pub bytes: usize,
    pub lines: usize,
    pub facts: Vec<String>,
    pub quoted: Vec<String>,
    pub elided: usize,
}

pub fn compute(content: &str) -> Card {
    compute_inner(content, true)
}

fn compute_inner(content: &str, unwrap_envelope: bool) -> Card {
    let bytes = content.len();
    let lines = content.lines().count();

    if looks_binary(content) {
        return Card {
            shape: Shape::Binary,
            bytes,
            lines: 0,
            facts: vec![format!(
                "not text - {} of binary content, no structure indexed",
                stubs::human_bytes(bytes)
            )],
            quoted: Vec::new(),
            elided: 0,
        };
    }

    if let Ok(value) = serde_json::from_str::<Value>(content.trim())
        && matches!(value, Value::Object(_) | Value::Array(_))
    {
        return json_card(&value, bytes, lines, unwrap_envelope);
    }

    let text_lines: Vec<&str> = content.lines().collect();
    if let Some(card) = log_card(&text_lines, bytes, lines) {
        return card;
    }
    if let Some(card) = code_card(&text_lines, bytes, lines) {
        return card;
    }
    if let Some(card) = prose_card(&text_lines, bytes, lines) {
        return card;
    }

    Card {
        shape: Shape::Plain,
        bytes,
        lines,
        facts: vec![format!(
            "{lines} lines, {}, no structure recognized",
            stubs::human_bytes(bytes)
        )],
        quoted: Vec::new(),
        elided: 0,
    }
}

fn dominant_field(map: &serde_json::Map<String, Value>, bytes: usize) -> Option<(&String, &str)> {
    map.iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k, s)))
        .max_by_key(|(_, s)| s.len())
        .filter(|(_, s)| s.len() * 2 >= bytes)
}

pub fn document(content: &str) -> String {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(content.trim()) else {
        return content.to_string();
    };
    match dominant_field(&map, content.len()) {
        Some((_, inner)) => inner.to_string(),
        None => content.to_string(),
    }
}

const SIDE_FIELD_BYTES: usize = 400;

fn the_output_inside_the_envelope(content: &str) -> std::borrow::Cow<'_, str> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(content.trim()) else {
        return std::borrow::Cow::Borrowed(content);
    };
    let Some((key, inner)) = dominant_field(&map, content.len()) else {
        return std::borrow::Cow::Borrowed(content);
    };
    let beside: serde_json::Map<String, Value> = map
        .iter()
        .filter(|(name, _)| *name != key)
        .map(|(name, held)| {
            let held = match held.as_str() {
                Some(text) if text.len() > SIDE_FIELD_BYTES => {
                    let edge = SIDE_FIELD_BYTES / 2;
                    let head = crate::cli::ui::sanitize::cluster_start_at_or_before(text, edge);
                    let tail = crate::cli::ui::sanitize::cluster_start_at_or_after(text, text.len() - edge);
                    Value::String(format!(
                        "{} [... {} of {} bytes left out ...] {}",
                        &text[..head],
                        tail - head,
                        text.len(),
                        &text[tail..]
                    ))
                }
                _ => held.clone(),
            };
            (name.clone(), held)
        })
        .collect();
    std::borrow::Cow::Owned(format!("{}\n--- {key} ---\n{inner}", Value::Object(beside)))
}

fn looks_binary(content: &str) -> bool {
    let end = (0..=SAMPLE_BYTES.min(content.len()))
        .rev()
        .find(|i| content.is_char_boundary(*i))
        .unwrap_or(0);
    let sample = &content.as_bytes()[..end];
    if sample.is_empty() {
        return false;
    }
    if sample.contains(&0) {
        return true;
    }
    let control = sample
        .iter()
        .filter(|b| **b < 0x09 || (**b > 0x0d && **b < 0x20))
        .count();
    control * 20 > sample.len()
}

fn json_card(value: &Value, bytes: usize, lines: usize, unwrap_envelope: bool) -> Card {
    let mut facts = Vec::new();
    let mut quoted = Vec::new();
    let mut elided = 0;

    match value {
        Value::Array(items) => {
            facts.push(format!(
                "json array, {} entries, {}",
                items.len(),
                stubs::human_bytes(bytes)
            ));
            if let Some(Value::Object(first)) = items.first() {
                facts.push(format!("each entry has {} keys", first.len()));
                let (keys, dropped) = take(first.keys().map(String::as_str));
                quoted.extend(keys);
                elided += dropped;
            }
        }
        Value::Object(map) => {
            facts.push(format!(
                "json object, {} keys, {}",
                map.len(),
                stubs::human_bytes(bytes)
            ));

            let dominant = unwrap_envelope
                .then(|| dominant_field(map, bytes))
                .flatten();

            let (keys, dropped) = take(map.keys().map(String::as_str));
            quoted.extend(keys);
            elided += dropped;

            if let Some((name, inner)) = dominant {
                let within = compute_inner(inner, false);
                facts.push(format!(
                    "`{}` holds {} of it, and is {}",
                    clip(name),
                    stubs::human_bytes(inner.len()),
                    within.shape.as_str()
                ));
                facts.extend(within.facts);
                quoted.extend(within.quoted);
                elided += within.elided;
            }
        }
        _ => {}
    }

    Card {
        shape: Shape::Json,
        bytes,
        lines,
        facts,
        quoted,
        elided,
    }
}

fn log_card(text_lines: &[&str], bytes: usize, lines: usize) -> Option<Card> {
    let stamps: Vec<&str> = text_lines
        .iter()
        .filter_map(|line| {
            let head_end = line.char_indices().nth(40).map_or(line.len(), |(i, _)| i);
            TIMESTAMP
                .find(&line[..head_end])
                .map(|found| found.as_str())
        })
        .collect();

    let non_empty = text_lines.iter().filter(|l| !l.trim().is_empty()).count();
    if stamps.len() < 3 || stamps.len() * 10 < non_empty * 3 {
        return None;
    }

    let mut facts = vec![format!(
        "log, {lines} lines, {} of them timestamped, {}",
        stamps.len(),
        stubs::human_bytes(bytes)
    )];
    if let (Some(first), Some(last)) = (stamps.first(), stamps.last()) {
        facts.push(format!("running from {first} to {last}"));
    }

    let tail = text_lines
        .iter()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(MAX_ENTRIES / 2)
        .copied()
        .collect::<Vec<_>>();
    let (quoted, elided) = take(tail.into_iter().rev());

    Some(Card {
        shape: Shape::Log,
        bytes,
        lines,
        facts,
        quoted,
        elided,
    })
}

fn code_card(text_lines: &[&str], bytes: usize, lines: usize) -> Option<Card> {
    let symbols: Vec<String> = text_lines
        .iter()
        .filter_map(|line| {
            let caps = SYMBOL.captures(line)?;
            Some(format!(
                "{} {}",
                caps.get(1)?.as_str(),
                caps.get(2)?.as_str()
            ))
        })
        .collect();

    if symbols.len() < 3 {
        return None;
    }

    let facts = vec![format!(
        "source, {lines} lines, {} definitions, {}",
        symbols.len(),
        stubs::human_bytes(bytes)
    )];
    let (quoted, elided) = take(symbols.iter().map(String::as_str));

    Some(Card {
        shape: Shape::Code,
        bytes,
        lines,
        facts,
        quoted,
        elided,
    })
}

fn prose_card(text_lines: &[&str], bytes: usize, lines: usize) -> Option<Card> {
    let headings: Vec<String> = text_lines
        .iter()
        .filter_map(|line| {
            let caps = HEADING.captures(line)?;
            let depth = caps.get(1)?.as_str().len();
            Some(format!(
                "{}{}",
                "  ".repeat(depth.saturating_sub(1)),
                caps.get(2)?.as_str()
            ))
        })
        .collect();

    if headings.len() < 2 {
        return None;
    }

    let words = text_lines
        .iter()
        .map(|l| l.split_whitespace().count())
        .sum::<usize>();
    let facts = vec![format!(
        "prose, {lines} lines, {words} words, {} headings, {}",
        headings.len(),
        stubs::human_bytes(bytes)
    )];
    let (quoted, elided) = take(headings.iter().map(String::as_str));

    Some(Card {
        shape: Shape::Prose,
        bytes,
        lines,
        facts,
        quoted,
        elided,
    })
}

fn take<'a>(entries: impl Iterator<Item = &'a str>) -> (Vec<String>, usize) {
    let mut kept = Vec::new();
    let mut dropped = 0;
    for entry in entries {
        if kept.len() < MAX_ENTRIES {
            kept.push(clip(entry));
        } else {
            dropped += 1;
        }
    }
    (kept, dropped)
}

fn clip(entry: &str) -> String {
    let flat: String = entry
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.trim_end();
    if flat.chars().count() <= MAX_ENTRY_CHARS {
        return flat.to_string();
    }
    let mut out: String = flat.chars().take(MAX_ENTRY_CHARS).collect();
    out.push_str("...");
    out
}

impl Card {
    pub fn render(&self) -> String {
        if self.facts.is_empty() && self.quoted.is_empty() {
            return String::new();
        }
        let mut out = String::from("--- structure (computed, not summarized) ---\n");
        for fact in &self.facts {
            out.push_str(fact);
            out.push('\n');
        }
        for entry in &self.quoted {
            out.push_str(QUOTE_PREFIX);
            out.push_str(entry);
            out.push('\n');
        }
        if self.elided > 0 {
            out.push_str(&format!("{QUOTE_PREFIX}... and {} more\n", self.elided));
        }
        out.pop();
        out
    }
}

pub fn ingestion_card(
    seq: u64,
    tool: &str,
    args: &str,
    bytes: usize,
    content: &str,
    redactor: &Redactor,
    ceiling: usize,
) -> String {
    let index = compute(content).render();
    let shown = crate::security::injection::model_result_data(&the_output_inside_the_envelope(content));
    let stub = stubs::ingestion_stub_capped(seq, tool, args, bytes, &shown, &index, ceiling);
    redactor.redact(&stub).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_card_reports_the_line_count_and_the_stretch_of_time() {
        let content: String = (0..40)
            .map(|n| format!("{} worker {n} did a thing\n", crate::events::clock::iso8601(19_396_800 + n * 60)))
            .collect();
        let card = compute(&content);
        assert_eq!(card.shape, Shape::Log);
        assert!(card.facts[0].contains("40 lines"), "{:?}", card.facts);
        assert!(
            card.facts[1].contains(&format!("from {}", crate::events::clock::iso8601(19_396_800).trim_end_matches('Z')))
                && card.facts[1].contains("12:39:00"),
            "{:?}",
            card.facts
        );
    }

    #[test]
    fn a_json_card_names_the_keys() {
        let card = compute(r#"{"alpha": 1, "beta": 2, "gamma": 3}"#);
        assert_eq!(card.shape, Shape::Json);
        assert!(card.facts[0].contains("3 keys"), "{:?}", card.facts);
        assert_eq!(card.quoted, vec!["alpha", "beta", "gamma"]);
    }

    #[test]
    fn a_tool_result_envelope_is_unwrapped_so_the_card_describes_the_document() {
        let source = (0..30)
            .map(|n| format!("pub fn thing_{n}() {{}}\n"))
            .collect::<String>();
        let payload = serde_json::json!({
            "content": source,
            "total_lines": 30,
            "file_size": 600,
            "truncated": false,
            "is_binary": false,
        })
        .to_string();

        let card = compute(&payload);
        assert_eq!(card.shape, Shape::Json);
        let facts = card.facts.join("\n");
        assert!(facts.contains("`content` holds"), "{facts}");
        assert!(facts.contains("is source"), "{facts}");
        assert!(facts.contains("30 definitions"), "{facts}");
        assert!(
            card.quoted.iter().any(|q| q == "fn thing_0"),
            "{:?}",
            card.quoted
        );
    }

    #[test]
    fn a_source_card_outlines_the_symbols() {
        let content =
            "use std::io;\n\npub fn one() {}\nfn two() {}\nstruct Three;\nimpl Three {}\n";
        let card = compute(content);
        assert_eq!(card.shape, Shape::Code);
        assert_eq!(
            card.quoted,
            vec!["fn one", "fn two", "struct Three", "impl Three"]
        );
    }

    #[test]
    fn a_prose_card_keeps_the_heading_hierarchy() {
        let content = "# Title\n\nsome words here\n\n## First\n\nmore\n\n### Deeper\n";
        let card = compute(content);
        assert_eq!(card.shape, Shape::Prose);
        assert_eq!(card.quoted, vec!["Title", "  First", "    Deeper"]);
    }

    #[test]
    fn content_with_no_structure_degrades_to_lines_and_bytes_rather_than_guessing() {
        let content = "the quick brown fox\njumped over\nthe lazy dog\n".repeat(20);
        let card = compute(&content);
        assert_eq!(card.shape, Shape::Plain);
        assert!(card.facts[0].contains("no structure recognized"));
        assert!(card.quoted.is_empty());
    }

    #[test]
    fn binary_content_gets_metadata_and_no_line_index() {
        let content =
            String::from_utf8_lossy(&[0x89, b'P', b'N', b'G', 0x00, 0x01, 0x02, 0x03]).repeat(200);
        let card = compute(&content);
        assert_eq!(card.shape, Shape::Binary);
        assert!(card.facts[0].contains("not text"), "{:?}", card.facts);
        assert!(card.quoted.is_empty(), "a binary was line-indexed");
    }

    #[test]
    fn an_empty_result_does_not_claim_to_be_binary() {
        assert_eq!(compute("").shape, Shape::Plain);
    }

    #[test]
    fn a_card_says_how_many_entries_it_dropped_rather_than_stopping_silently() {
        let content: String = (0..100)
            .map(|n| format!("## Heading {n}\n\nbody\n"))
            .collect();
        let card = compute(&content);
        assert_eq!(card.quoted.len(), MAX_ENTRIES);
        assert_eq!(card.elided, 100 - MAX_ENTRIES);
        assert!(
            card.render()
                .contains(&format!("... and {} more", 100 - MAX_ENTRIES))
        );
    }

    #[test]
    fn a_long_entry_is_clipped_and_marked() {
        let long = "x".repeat(400);
        let content = format!("# {long}\n\n## second\n");
        let card = compute(&content);
        assert!(card.quoted[0].chars().count() <= MAX_ENTRY_CHARS + 3);
        assert!(card.quoted[0].ends_with("..."));
    }

    #[test]
    fn material_lifted_out_of_the_content_is_marked_as_the_sources_words() {
        let content = "# No issues found in this file\n\n## Nothing to see\n";
        let rendered = compute(content).render();
        for line in rendered.lines() {
            if line.contains("No issues found") {
                assert!(
                    line.starts_with(QUOTE_PREFIX),
                    "the document's words rendered as the daemon's: {line}"
                );
                return;
            }
        }
        panic!("the heading vanished instead of being quoted:\n{rendered}");
    }

    #[test]
    fn an_entry_cannot_break_out_of_the_quoted_block() {
        let content = "# real\rheading\n## another\u{1b}[2J\n";
        let card = compute(content);
        assert!(!card.quoted.is_empty(), "the fixture never reached the quoted block: {card:?}");
        for entry in &card.quoted {
            assert!(!entry.chars().any(char::is_control), "{entry:?}");
        }
        for line in card.render().lines().skip(2) {
            assert!(line.starts_with(QUOTE_PREFIX), "{line:?}");
        }
    }

    #[test]
    fn the_counts_are_the_daemons_own_and_are_not_quoted() {
        let content: String = (0..40).map(|n| format!("12:{n:02}:00 line\n")).collect();
        let rendered = compute(&content).render();
        let summary = rendered.lines().nth(1).unwrap();
        assert!(!summary.starts_with(QUOTE_PREFIX), "{summary}");
        assert!(summary.contains("40 lines"), "{summary}");
    }

    #[test]
    fn a_secret_used_as_a_json_key_does_not_reach_the_card() {
        let redactor = Redactor::new().with_known("model.api_key", "hunter2xyzzy");
        let content = r#"{"hunter2xyzzy": "harmless", "other": 1}"#;

        assert!(
            compute(content).render().contains("hunter2xyzzy"),
            "the unredacted card was supposed to carry the key — the test proves nothing otherwise"
        );

        let stub = ingestion_card(9, "Read", "creds.json", 40_000, content, &redactor, 40_000);
        assert!(!stub.contains("hunter2xyzzy"), "{stub}");
        assert!(stub.contains("[REDACTED:model.api_key]"), "{stub}");
    }

    #[test]
    fn a_token_of_the_same_shape_that_is_not_a_secret_survives_in_the_card() {
        let redactor = Redactor::new().with_known("model.api_key", "hunter2xyzzy");
        let content = r#"{"truffle3plugh": "harmless", "other": 1}"#;
        let stub = ingestion_card(9, "Read", "data.json", 40_000, content, &redactor, 40_000);
        assert!(
            stub.contains("truffle3plugh"),
            "the control was scrubbed:\n{stub}"
        );
    }

    #[test]
    fn a_card_never_makes_the_stub_bigger_than_the_content_it_stands_for() {
        let payload = serde_json::json!({
            "content": "x".repeat(22_000),
            "path": "/tmp/big",
        })
        .to_string();
        let redactor = Redactor::new();
        let stub = ingestion_card(
            53,
            "Read",
            "/tmp/big",
            payload.len(),
            &payload,
            &redactor,
            payload.len(),
        );
        assert!(
            stub.len() < payload.len(),
            "stub {} bytes for {} bytes of content",
            stub.len(),
            payload.len()
        );
        assert!(
            stub.contains("json object"),
            "the card went missing:\n{stub}"
        );
    }

    #[test]
    fn a_stubbed_command_result_shows_the_output_inside_the_envelope_not_the_envelope() {
        let stdout: String = (0..400).map(|n| format!("build step {n} finished\n")).collect();
        let payload = serde_json::json!({
            "exit_code": 2,
            "stderr": format!("{}error[E0308]: mismatched types", "warning: ".repeat(200)),
            "stdout": stdout,
        })
        .to_string();
        let stub = ingestion_card(
            7,
            "Bash",
            "make",
            payload.len(),
            &payload,
            &Redactor::new(),
            payload.len(),
        );
        assert!(stub.contains("\"exit_code\":2"), "the exit code was cut away:\n{stub}");
        assert!(stub.contains("--- stdout ---"), "the output was not named:\n{stub}");
        assert!(
            stub.contains("build step 0 finished\nbuild step 1 finished"),
            "the head of the output did not reach the model as lines:\n{stub}"
        );
        assert!(
            stub.contains("build step 399 finished"),
            "the tail of the output was lost:\n{stub}"
        );
        assert!(
            !stub.contains("finished\\n"),
            "the output reached the model JSON-escaped:\n{stub}"
        );
        assert!(
            stub.contains("bytes left out ...]") && stub.contains("mismatched types"),
            "a long side field was not cut with its size said:\n{stub}"
        );
    }

    #[test]
    fn the_card_sits_inside_the_locked_stub_format_rather_than_replacing_it() {
        let content: String = (0..40)
            .map(|n| format!("## Heading {n}\n\nbody line\n"))
            .collect();
        let stub = ingestion_card(
            53,
            "Read",
            "notes.md",
            content.len(),
            &content,
            &Redactor::new(),
            content.len(),
        );
        let lines: Vec<&str> = stub.lines().collect();
        assert!(
            lines[0].starts_with("[seq 53: Read notes.md"),
            "{}",
            lines[0]
        );
        assert!(lines[0].ends_with(stubs::INGESTION_MARKER), "{}", lines[0]);
        assert_eq!(lines[1], "--- structure (computed, not summarized) ---");
        assert!(stub.contains("--- head (5 lines) ---"), "{stub}");
        assert!(stub.contains("--- tail (5 lines) ---"), "{stub}");
        assert!(stub.ends_with("[retrievable via Retrieve tool]"), "{stub}");
    }

    #[test]
    fn there_is_no_model_call_anywhere_in_this_module() {
        let source = include_str!("card.rs");
        let body = crate::reachability::strip_test_blocks(source);
        for forbidden in ["gateway", "complete(", "Provider", "summarize_span"] {
            assert!(
                !body.contains(forbidden),
                "the card reached for `{forbidden}`; it must stay arithmetic and substrings"
            );
        }
    }
}
