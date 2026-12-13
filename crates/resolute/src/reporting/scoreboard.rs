use serde_json::{Value, json};

use super::metric::{MetricType, display_value, is_stale, stale_label};
use super::project::Project;

pub const SCOREBOARD_FILE: &str = "scoreboard.json";

pub const FILE_MODE: u32 = 0o600;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub value: Option<Value>,
    pub metric_type: MetricType,
    pub reporter: String,
    pub reported_ts: Option<u64>,
    pub stale: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scoreboard {
    pub project: String,
    pub updated_ts: u64,
    pub metrics: Vec<(String, Entry)>,
}

impl Scoreboard {
    pub fn entry(&self, metric: &str) -> Option<&Entry> {
        self.metrics
            .iter()
            .find(|(name, _)| name == metric)
            .map(|(_, entry)| entry)
    }

    pub fn project_from(
        project: &Project,
        latest: &[(String, Value, u64)],
        now: u64,
    ) -> Scoreboard {
        let metrics = project
            .metrics
            .iter()
            .map(|metric| {
                let report = latest.iter().find(|(name, _, _)| *name == metric.name);
                let reported_ts = report.map(|(_, _, ts)| *ts);
                (
                    metric.name.clone(),
                    Entry {
                        value: report.map(|(_, value, _)| value.clone()),
                        metric_type: metric.metric_type,
                        reporter: metric.reporter.clone(),
                        reported_ts,
                        stale: is_stale(metric.stale_after_secs, reported_ts, now),
                    },
                )
            })
            .collect();
        Scoreboard {
            project: project.name.clone(),
            updated_ts: now,
            metrics,
        }
    }

    pub fn credited_from(mut self, entries: &[crate::reporting::history::HistoryEntry]) -> Scoreboard {
        for (name, entry) in &mut self.metrics {
            if let Some(last) = entries.iter().rev().find(|reported| reported.metric == *name) {
                entry.reporter = last.reporter.clone();
            }
        }
        self
    }

    pub fn to_json(&self, format_ts: impl Fn(u64) -> String) -> Value {
        let mut metrics = serde_json::Map::new();
        for (name, entry) in &self.metrics {
            metrics.insert(
                name.clone(),
                json!({
                    "value": entry.value.clone().unwrap_or(Value::Null),
                    "type": entry.metric_type.as_str(),
                    "reporter": entry.reporter,
                    "reported_ts": entry.reported_ts.map(&format_ts),
                    "stale": entry.stale,
                }),
            );
        }
        json!({
            "project": self.project,
            "updated_ts": format_ts(self.updated_ts),
            "metrics": Value::Object(metrics),
        })
    }

    pub fn render(&self, now: u64, format_ts: impl Fn(u64) -> String) -> String {
        let mut out = format!(
            "Project: {}\nUpdated: {}\n\n",
            self.project,
            format_ts(self.updated_ts)
        );
        out.push_str(&format!(
            "{:<20}  {:<8}  {:<29}  {:<10}  {:<19}  {}\n",
            "Metric", "Type", "Value", "Reporter", "Last Reported", "Stale"
        ));
        out.push_str(&format!(
            "{}  {}  {}  {}  {}  {}\n",
            "-".repeat(20),
            "-".repeat(8),
            "-".repeat(29),
            "-".repeat(9),
            "-".repeat(19),
            "-".repeat(5)
        ));
        for (name, entry) in &self.metrics {
            let value = truncate(&crate::cli::table::cell(display_value(entry.metric_type, entry.value.as_ref())).to_string(), 29);
            let value = crate::cli::table::cell(value);
            let (last, stale) = match entry.reported_ts {
                None => ("-".to_string(), "-".to_string()),
                Some(ts) if entry.stale => (format_ts(ts), stale_label(ts, now)),
                Some(ts) => (format_ts(ts), "no".to_string()),
            };
            out.push_str(&format!(
                "{name:<20}  {:<8}  {value:<29}  {:<10}  {last:<19}  {stale}\n",
                entry.metric_type.as_str(),
                crate::cli::table::cell(&entry.reporter),
            ));
        }
        out
    }

    pub fn stale_only(&self) -> Scoreboard {
        Scoreboard {
            project: self.project.clone(),
            updated_ts: self.updated_ts,
            metrics: self
                .metrics
                .iter()
                .filter(|(_, entry)| entry.stale)
                .cloned()
                .collect(),
        }
    }
}

fn truncate(text: &str, width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if text.width() <= width {
        return text.to_string();
    }
    let mut columns = 0;
    let kept: String = text.chars().take_while(|ch| {
        let next = columns + ch.width().unwrap_or(0);
        if next > width.saturating_sub(3) { return false; }
        columns = next;
        true
    }).collect();
    format!("{kept}...")
}

pub fn view_without_file(project: &Project, now: u64) -> Scoreboard {
    Scoreboard::project_from(project, &[], now)
}

pub const IS_A_DISPOSABLE_CACHE: &str = "scoreboard.json is a derived cache. If it is lost the daemon rebuilds it from the most recent \
     metric_reported event per metric; metrics.jsonl only makes that faster.";

pub const SINGLE_WRITER: &str = "The daemon is the only writer. Agents call the Report tool and the daemon serializes the \
     writes; the write itself is write-fsync-rename.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOUR: u64 = 3_600;

    fn project() -> Project {
        super::super::project::load(
            r#"
[project]
name = "acme-brands-q3"
summary = "Q3 campaign"

[[metric]]
name = "campaigns_active"
reporter = "manager"
type = "number"
summary = "Active campaigns"
stale_after = "24h"

[[metric]]
name = "competitor_prices"
reporter = "scout"
type = "text"
summary = "Latest competitor pricing"
stale_after = "24h"

[[metric]]
name = "content_drafts_ready"
reporter = "writer"
type = "number"
summary = "Drafts ready"
"#,
        )
        .unwrap()
    }

    fn ts(seconds: u64) -> String {
        format!("t+{seconds}")
    }

    #[test]
    fn a_value_is_credited_to_whoever_reported_it_not_to_who_is_declared_now() {
        let reported = |reporter: &str, value: i64, seq: u64| crate::reporting::history::HistoryEntry {
            metric: "campaigns_active".into(),
            value: json!(value),
            reporter: reporter.into(),
            project: "acme-brands-q3".into(),
            session: "s_one".into(),
            seq,
            ts: crate::events::clock::iso8601(1_000_000_000),
            task_id: None,
        };
        let entries = [reported("manager", 4, 1), reported("former-manager", 5, 2)];
        let board = Scoreboard::project_from(&project(), &[("campaigns_active".into(), json!(5), 100)], 200)
            .credited_from(&entries);
        assert_eq!(board.entry("campaigns_active").map(|e| e.reporter.as_str()), Some("former-manager"), "the value 5 was credited to the reporter declared now");
        assert_eq!(board.entry("competitor_prices").map(|e| e.reporter.as_str()), Some("scout"), "the control failed: an unreported metric lost its declared reporter");
    }

    fn board(now: u64) -> Scoreboard {
        Scoreboard::project_from(
            &project(),
            &[
                ("campaigns_active".into(), json!(5), now - HOUR),
                (
                    "competitor_prices".into(),
                    json!("Competitor A: $29.99, Competitor B: $34.99"),
                    now - 43 * HOUR,
                ),
            ],
            now,
        )
    }

    #[test]
    fn the_board_holds_every_declared_metric_reported_or_not() {
        let board = board(100 * HOUR);
        assert_eq!(board.metrics.len(), 3);
        assert_eq!(
            board.entry("campaigns_active").unwrap().value,
            Some(json!(5))
        );
        assert_eq!(board.entry("content_drafts_ready").unwrap().value, None);
    }

    #[test]
    fn the_metrics_keep_the_order_the_operator_declared() {
        let board = board(100 * HOUR);
        let names: Vec<&str> = board
            .metrics
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "campaigns_active",
                "competitor_prices",
                "content_drafts_ready"
            ]
        );
    }

    #[test]
    fn an_unreported_metric_is_not_marked_stale() {
        let entry = board(100 * HOUR)
            .entry("content_drafts_ready")
            .unwrap()
            .clone();
        assert_eq!(entry.value, None);
        assert!(!entry.stale);
        assert_eq!(entry.reported_ts, None);
    }

    #[test]
    fn a_report_older_than_its_window_goes_stale() {
        let board = board(100 * HOUR);
        assert!(!board.entry("campaigns_active").unwrap().stale);
        assert!(board.entry("competitor_prices").unwrap().stale);
    }

    #[test]
    fn a_metric_dropped_from_the_project_leaves_the_board() {
        let board =
            Scoreboard::project_from(&project(), &[("retired_metric".into(), json!(1), 0)], HOUR);
        assert!(board.entry("retired_metric").is_none());
        assert_eq!(board.metrics.len(), 3);
    }

    #[test]
    fn the_json_shape_is_the_declared_one() {
        let json = board(100 * HOUR).to_json(ts);
        assert_eq!(json["project"], json!("acme-brands-q3"));
        let campaigns = &json["metrics"]["campaigns_active"];
        assert_eq!(campaigns["value"], json!(5));
        assert_eq!(campaigns["type"], json!("number"));
        assert_eq!(campaigns["reporter"], json!("manager"));
        assert_eq!(campaigns["stale"], json!(false));
        assert!(campaigns["reported_ts"].is_string());
    }

    #[test]
    fn an_unreported_metric_serializes_as_null_not_missing() {
        let json = board(100 * HOUR).to_json(ts);
        let drafts = &json["metrics"]["content_drafts_ready"];
        assert_eq!(drafts["value"], json!(null));
        assert_eq!(drafts["reported_ts"], json!(null));
        assert_eq!(drafts["stale"], json!(false));
    }

    #[test]
    fn the_table_carries_the_six_columns() {
        let rendered = board(100 * HOUR).render(100 * HOUR, ts);
        for column in [
            "Metric",
            "Type",
            "Value",
            "Reporter",
            "Last Reported",
            "Stale",
        ] {
            assert!(rendered.contains(column), "{column}");
        }
        assert!(rendered.contains("Project: acme-brands-q3"));
    }

    #[test]
    fn an_unreported_row_shows_dashes_rather_than_a_false_no() {
        let rendered = board(100 * HOUR).render(100 * HOUR, ts);
        let row = rendered
            .lines()
            .find(|l| l.starts_with("content_drafts_ready"))
            .unwrap();
        assert!(row.contains("(not yet reported)"), "{row}");
        assert!(row.trim_end().ends_with('-'), "{row}");
    }

    #[test]
    fn a_stale_row_shows_its_age() {
        let rendered = board(100 * HOUR).render(100 * HOUR, ts);
        let row = rendered
            .lines()
            .find(|l| l.starts_with("competitor_prices"))
            .unwrap();
        assert!(row.contains("YES (43h)"), "{row}");
    }

    #[test]
    fn a_long_value_is_cut_with_an_ellipsis() {
        let rendered = board(100 * HOUR).render(100 * HOUR, ts);
        let row = rendered
            .lines()
            .find(|l| l.starts_with("competitor_prices"))
            .unwrap();
        assert!(row.contains("Competitor A: $29.99, Comp..."), "{row}");
        assert!(
            !row.contains("$34.99"),
            "the tail is cut, not wrapped: {row}"
        );
    }

    #[test]
    fn stale_only_keeps_just_the_stale_rows() {
        let stale = board(100 * HOUR).stale_only();
        assert_eq!(stale.metrics.len(), 1);
        assert_eq!(stale.metrics[0].0, "competitor_prices");
    }

    #[test]
    fn the_view_works_before_any_report_has_happened() {
        let view = view_without_file(&project(), HOUR);
        assert_eq!(view.metrics.len(), 3);
        assert!(view.metrics.iter().all(|(_, e)| e.value.is_none()));
        assert!(view.render(HOUR, ts).contains("(not yet reported)"));
    }

    #[test]
    fn the_board_is_a_cache_with_one_writer() {
        assert_eq!(FILE_MODE, 0o600);
        assert_eq!(SCOREBOARD_FILE, "scoreboard.json");
        assert!(IS_A_DISPOSABLE_CACHE.contains("rebuilds"));
        assert!(SINGLE_WRITER.contains("write-fsync-rename"));
    }
}
