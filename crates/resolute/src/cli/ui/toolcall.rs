use super::layout;
use super::palette::{DIM_LINEN, LINEN, PATRIOT_RED, Paint};
use crate::tools::ToolClass;

pub const INDENT: usize = 4;

pub const PARALLEL_CAP: usize = 3;

pub const ARGUMENT_CAP: usize = 40;

pub const RESULT_CAP: usize = 50;

pub const DURATION_FLOOR_MS: u64 = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub class: Option<ToolClass>,
    pub attempt: u32,
}

impl Call {
    pub fn new(tool: impl Into<String>, summary: impl Into<String>) -> Call {
        Call {
            id: String::new(),
            tool: tool.into(),
            summary: summary.into(),
            class: None,
            attempt: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Ok { summary: String, duration_ms: u64 },
    Failed { error: String, duration_ms: u64 },
}

impl Outcome {
    pub fn redact_preview(&mut self, redactor: &crate::sandbox::redaction::Redactor) {
        match self {
            Self::Ok { summary, .. } => *summary = redactor.redact(summary).0,
            Self::Failed { error, .. } => *error = redactor.redact(error).0,
            Self::Running => {}
        }
    }
}

fn color(class: Option<ToolClass>) -> super::palette::Color {
    match class {
        Some(ToolClass::Evidence) => DIM_LINEN,
        Some(ToolClass::Write) => PATRIOT_RED,
        Some(ToolClass::Neutral) | None => LINEN,
    }
}

pub fn line(call: &Call, outcome: &Outcome, paint: Paint) -> String {
    let mut text = super::sanitize::strip_control(&call.tool);
    if !call.summary.is_empty() {
        text.push_str("  ");
        text.push_str(&super::sanitize::strip_control(&call.summary));
    }

    let mut out = paint.wrap(color(call.class), &layout::left_align(&text, INDENT));

    if call.attempt > 1 {
        out.push_str(&paint.wrap(PATRIOT_RED, &format!("  attempt {}", call.attempt)));
    }

    match outcome {
        Outcome::Running => out.push_str(&paint.wrap(DIM_LINEN, "  ...")),
        Outcome::Ok {
            summary,
            duration_ms,
        } => {
            if !summary.is_empty() {
                out.push_str(&paint.wrap(DIM_LINEN, &format!("  {}", cap(summary, RESULT_CAP))));
            }
            if let Some(shown) = duration(*duration_ms, false) {
                out.push_str(&paint.wrap(DIM_LINEN, &format!("  {shown}")));
            }
        }
        Outcome::Failed { duration_ms, .. } => {
            out.push_str(&paint.wrap(PATRIOT_RED, "  failed"));
            if let Some(shown) = duration(*duration_ms, true) {
                out.push_str(&paint.wrap(DIM_LINEN, &format!("  {shown}")));
            }
        }
    }
    out
}

pub fn duration(ms: u64, failed: bool) -> Option<String> {
    if !failed && ms < DURATION_FLOOR_MS {
        return None;
    }
    Some(if ms < DURATION_FLOOR_MS {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    })
}

pub fn parallel(calls: &[Call], paint: Paint) -> Vec<String> {
    let mut out: Vec<String> = calls
        .iter()
        .take(PARALLEL_CAP)
        .map(|c| line(c, &Outcome::Running, paint))
        .collect();
    if calls.len() > PARALLEL_CAP {
        let more = calls.len() - PARALLEL_CAP;
        out.push(paint.wrap(
            DIM_LINEN,
            &layout::left_align(&format!("and {more} more"), INDENT),
        ));
    }
    out
}

pub fn error(call: &Call, message: &str, width: usize, paint: Paint) -> Vec<String> {
    let body = super::errorblock::render(
        &super::sanitize::strip_control(&super::errorblock::label(&format!("{}: {message}", call.tool))),
        width.saturating_sub(INDENT),
        paint,
    );
    body.into_iter()
        .map(|l| format!("{}{l}", " ".repeat(INDENT)))
        .collect()
}

pub fn key_argument(redactor: &crate::sandbox::redaction::Redactor, tool: &str, args: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut args = args.clone();
    crate::sandbox::redaction::redact_payload(redactor, &mut args);
    let primary = crate::tools::schema::schema(tool)
        .and_then(|s| s.args.first())
        .and_then(|a| args.get(a.name))
        .and_then(render_value);

    let chosen = primary.or_else(|| args.values().find_map(render_value));
    cap(&chosen.unwrap_or_default(), ARGUMENT_CAP)
}

fn render_value(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) if !text.is_empty() => Some(text.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn cap(text: &str, limit: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let head: String = flat.chars().take(limit.saturating_sub(3)).collect();
    format!("{head}...")
}

#[cfg(test)]
mod tests {
    use super::super::palette::strip_ansi;
    use super::*;
    use serde_json::json;

    fn call(tool: &str, summary: &str, class: Option<ToolClass>) -> Call {
        Call {
            id: String::new(),
            tool: tool.into(),
            summary: summary.into(),
            class,
            attempt: 1,
        }
    }

    fn args(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn a_model_written_argument_cannot_redraw_the_line_or_reach_the_terminal() {
        let hostile = "rm -rf build\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}ls -la \u{1b}]52;c;Zm9v\u{7} \u{202e}txt.exe";
        let drawn = line(&call("Bash", hostile, None), &Outcome::Running, Paint::Off);
        let failed = error(&call("mcp__x__y\u{1b}[2J", "", None), "boom \u{1b}[1D\u{1b}[K", 80, Paint::Off).join("\n");
        for shown in [&drawn, &failed] {
            assert!(!shown.contains('\u{1b}'), "an escape reached the screen: {shown:?}");
            assert!(!shown.contains('\u{8}'), "a backspace reached the screen: {shown:?}");
            assert!(!shown.contains('\u{202e}'), "a reordering mark reached the screen: {shown:?}");
        }
        assert!(drawn.contains("rm -rf build"), "the control: the real command is still shown: {drawn:?}");
    }

    #[test]
    fn the_three_classes_get_three_different_colors() {
        let paint = Paint::On;
        let evidence = line(
            &call("Read", "a.txt", Some(ToolClass::Evidence)),
            &Outcome::Running,
            paint,
        );
        let write = line(
            &call("Write", "a.txt", Some(ToolClass::Write)),
            &Outcome::Running,
            paint,
        );
        let neutral = line(
            &call("Git", "status", Some(ToolClass::Neutral)),
            &Outcome::Running,
            paint,
        );
        assert_ne!(evidence, write);
        assert_ne!(write, neutral);
        assert_ne!(evidence, neutral);
    }

    #[test]
    fn no_line_ever_uses_yankees_blue() {
        let blue = super::super::palette::YANKEES_BLUE;
        let escape = format!("{};{};{}", blue.rgb.0, blue.rgb.1, blue.rgb.2);
        for class in [
            Some(ToolClass::Evidence),
            Some(ToolClass::Write),
            Some(ToolClass::Neutral),
            None,
        ] {
            for outcome in [
                Outcome::Running,
                Outcome::Ok {
                    summary: "ok".into(),
                    duration_ms: 5000,
                },
                Outcome::Failed {
                    error: "no".into(),
                    duration_ms: 5,
                },
            ] {
                let rendered = line(&call("Read", "a.txt", class), &outcome, Paint::On);
                assert!(!rendered.contains(&escape), "blue leaked in: {rendered}");
            }
        }
    }

    #[test]
    fn an_unclassifiable_tool_renders_neutral_rather_than_guessing() {
        let unknown = line(&call("mcp__x__y", "", None), &Outcome::Running, Paint::On);
        let neutral = line(
            &call("mcp__x__y", "", Some(ToolClass::Neutral)),
            &Outcome::Running,
            Paint::On,
        );
        assert_eq!(unknown, neutral);
    }

    #[test]
    fn a_fast_call_shows_no_duration_and_a_slow_one_does() {
        assert_eq!(duration(12, false), None);
        assert_eq!(duration(999, false), None);
        assert_eq!(duration(1_400, false).as_deref(), Some("1.4s"));
        assert_eq!(duration(12, true).as_deref(), Some("12ms"));
    }

    #[test]
    fn the_running_phase_is_marked_and_the_finished_one_is_not() {
        let c = call("Bash", "cargo test", Some(ToolClass::Neutral));
        let running = strip_ansi(&line(&c, &Outcome::Running, Paint::On));
        assert!(running.ends_with("..."), "{running}");

        let done = strip_ansi(&line(
            &c,
            &Outcome::Ok {
                summary: "exit 0".into(),
                duration_ms: 10,
            },
            Paint::On,
        ));
        assert!(!done.contains('…'), "{done}");
        assert!(done.contains("exit 0"), "{done}");
    }

    #[test]
    fn a_success_summary_is_capped_and_a_failure_is_not_summarized_on_the_line() {
        let long = "x".repeat(200);
        let ok = strip_ansi(&line(
            &call("Read", "a", Some(ToolClass::Evidence)),
            &Outcome::Ok {
                summary: long.clone(),
                duration_ms: 1,
            },
            Paint::On,
        ));
        assert!(ok.chars().count() < 100, "{ok}");

        let failed = strip_ansi(&line(
            &call("Read", "a", Some(ToolClass::Evidence)),
            &Outcome::Failed {
                error: long,
                duration_ms: 1,
            },
            Paint::On,
        ));
        assert!(failed.contains("failed"), "{failed}");
    }

    #[test]
    fn a_retry_is_counted_and_never_blinks() {
        let mut c = call("Bash", "flaky", Some(ToolClass::Neutral));
        c.attempt = 9;
        let rendered = line(&c, &Outcome::Running, Paint::On);
        assert!(strip_ansi(&rendered).contains("attempt 9"), "{rendered}");
        assert!(!rendered.contains("\x1b[5m"), "a blink escape was emitted");
    }

    #[test]
    fn the_key_argument_is_the_schemas_primary_one() {
        assert_eq!(
            key_argument(&crate::sandbox::redaction::Redactor::new(), "Read", &args(json!({"path": "src/auth.py", "limit": 5}))),
            "src/auth.py"
        );
        assert_eq!(
            key_argument(&crate::sandbox::redaction::Redactor::new(), "Bash", &args(json!({"command": "cargo test"}))),
            "cargo test"
        );
        assert_eq!(
            key_argument(&crate::sandbox::redaction::Redactor::new(), "Grep", &args(json!({"pattern": "TODO", "path": "."}))),
            "TODO"
        );
        assert_eq!(
            key_argument(&crate::sandbox::redaction::Redactor::new(), "memory", &args(json!({"action": "write", "topic": "t"}))),
            "write"
        );
    }

    #[test]
    fn a_tool_with_no_schema_falls_back_to_its_first_string_argument() {
        assert_eq!(
            key_argument(&crate::sandbox::redaction::Redactor::new(), "mcp__demo__weather", &args(json!({"city": "Lisbon"}))),
            "Lisbon"
        );
        assert_eq!(key_argument(&crate::sandbox::redaction::Redactor::new(), "skill__greeter", &args(json!({}))), "");
    }

    #[test]
    fn a_long_argument_is_capped_to_one_readable_segment() {
        let long = "/very/deep/".repeat(20);
        let rendered = key_argument(&crate::sandbox::redaction::Redactor::new(), "Read", &args(json!({"path": long})));
        assert!(rendered.chars().count() <= ARGUMENT_CAP, "{rendered}");
        assert!(rendered.ends_with("..."));
    }

    #[test]
    fn parallel_caps_at_three_then_counts() {
        let calls: Vec<Call> = (0..7).map(|i| call(&format!("T{i}"), "", None)).collect();
        let lines = parallel(&calls, Paint::Off);
        assert_eq!(lines.len(), PARALLEL_CAP + 1);
        assert!(lines.last().unwrap().contains("and 4 more"));
    }

    #[test]
    fn every_line_starts_at_indent_four_with_no_prefix_character() {
        let rendered = strip_ansi(&line(
            &call("Read", "a.txt", Some(ToolClass::Evidence)),
            &Outcome::Running,
            Paint::Off,
        ));
        assert!(rendered.starts_with("    Read"), "{rendered:?}");
        assert!(!rendered.trim_start().starts_with(['*', '-', '>', '[']));
    }

    #[test]
    fn the_whole_surface_stays_inside_courier_new() {
        let rendered = strip_ansi(&line(
            &call("Read", "a.txt", Some(ToolClass::Evidence)),
            &Outcome::Running,
            Paint::Off,
        ));
        for ch in rendered.chars() {
            assert!(
                ch.is_ascii() || ch == '…',
                "{ch:?} is not in the PuTTY-safe set"
            );
        }
    }
}
