mod common;
use common::Fixture;
use resolute::gateway::usage::{McpRecord, McpSpend, SessionUsage};
use unicode_width::UnicodeWidthStr;

fn manual() -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md")).unwrap()
}

#[test]
fn bare_invocation_is_documented_as_first_steps() {
    let fixture = Fixture::new("bare-first-steps");
    let run = fixture.cli(&[]);
    assert!(run.ok && run.stdout.contains("first") || run.ok && run.stdout.contains("New here?"), "{}", run.all());
    assert!(!fixture.home().join("resolute.sock").exists());
    assert!(manual().contains("Bare `resolute` prints first steps"));
}

#[test]
fn provider_costs_keep_their_precision() {
    for cost in [0.123456789123, 0.00000000001, 1.2, 0.0] {
        let printed = resolute::gateway::usage::as_the_provider_wrote(cost);
        assert_eq!(printed.parse::<f64>().unwrap(), cost, "{printed}");
    }
    assert_eq!(resolute::gateway::usage::as_the_provider_wrote(0.1 + 0.2), "0.30", "a summed cost printed the float's binary residue");
    assert_eq!(resolute::gateway::usage::as_the_provider_wrote(2.0), "2.00");
}

#[test]
fn the_label_limit_includes_its_documented_ellipsis_exception() {
    assert!(manual().contains("48 characters plus an ellipsis when shortened"));
}

#[test]
fn an_unnamed_session_without_words_uses_its_start_time() {
    let row = resolute::cli::sessions_cmd::Row {
        id: "s_empty".into(), state: resolute::session::state::State::Completed,
        project: "project".into(), model: "model".into(), fell_back_to: None,
        events: 2, started: "earlier-start".into(), agent: None, turns: 0,
        duration_sec: None, last_activity: "later-activity".into(), not_whole: None,
        first_words: None, first_words_from: None, first_words_via: None, name: None,
    };
    let table = resolute::cli::sessions_cmd::sessions_table(&[row]);
    assert!(table.contains("earlier-start"), "{table}");
}

#[test]
fn paste_labels_count_trailing_blank_lines() {
    for text in ["one\n\n\n\n\n", "one\n", "one\ntwo", ""] {
        assert_eq!(resolute::cli::ui::paste::line_count(text), text.lines().count(), "{text:?}");
    }
}

#[test]
fn the_manual_identifies_derived_mcp_totals() {
    let spend = McpSpend { records: vec![McpRecord { prompt_tokens: Some(7), completion_tokens: Some(3), ..Default::default() }], ..Default::default() };
    assert_eq!(spend.total_tokens(), Some(10));
    assert!(manual().contains("MCP totals add the reported prompt and completion counts"));
}

#[test]
fn an_unknown_code_theme_is_saved_with_a_fallback_notice() {
    let fixture = Fixture::new("unknown-code-theme");
    let run = fixture.cli(&["config", "set", "display.code_theme", "unknown-code-theme"]);
    assert!(run.ok, "{}", run.all());
    let shown = fixture.cli(&["config", "get", "display.code_theme"]);
    assert!(shown.ok && shown.stdout.trim() == "unknown-code-theme", "{}", shown.all());
    assert!(run.all().contains("base16-ocean.dark"), "{}", run.all());
}

#[test]
fn changing_one_memory_entry_preserves_other_entries_spacing() {
    let original = "# Notes\n  - [build](build.md): build notes  \n- [deploy](deploy.md): old\n";
    let mut index = resolute::memory::Index::parse(original);
    index.upsert("deploy", "new");
    let rendered = index.render();
    assert!(rendered.contains("  - [build](build.md): build notes  \n"), "{rendered:?}");
    assert!(rendered.contains("- [deploy](deploy.md): new\n"));
}

#[test]
fn wide_metric_values_keep_later_columns_aligned() {
    use resolute::reporting::{metric::MetricType, scoreboard::{Entry, Scoreboard}};
    for text in ["plain".to_string(), "漢字".to_string(), "漢".repeat(40)] {
        let board = Scoreboard { project: "ledger".into(), updated_ts: 0,
            metrics: vec![("note".into(), Entry { value: Some(serde_json::json!(text)), metric_type: MetricType::Text,
                reporter: "reporter-value".into(), reported_ts: Some(0), stale: false })] };
        let shown = board.render(0, |_| "now".into());
        let header = shown.lines().find(|line| line.starts_with("Metric ")).unwrap();
        let row = shown.lines().find(|line| line.starts_with("note ")).unwrap();
        assert_eq!(row[..row.find("reporter-value").unwrap()].width(), header[..header.find("Reporter").unwrap()].width(), "{shown}");
    }
}

#[test]
fn idle_usage_does_not_invent_provider_token_counts() {
    let idle = SessionUsage::default();
    assert_eq!([idle.prompt_tokens(), idle.completion_tokens(), idle.total_tokens(), idle.cached_tokens(), idle.cache_write_tokens(), idle.reasoning_tokens()], [None; 6]);
}

#[test]
fn a_hand_added_skill_with_different_names_is_named_in_the_warning() {
    let fixture = Fixture::new("skill-name-warning");
    let skill = fixture.home().join("skills/header-name");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("resolute.toml"), "[contribution]\ntype='skill'\nname='header-name'\nversion='1.0.0'\nsummary='Listing fixture'\nlicense='AGPL-3.0-only'\nrequires='>=0.1'\n[skill]\nname='table-name'\nversion='1.0.0'\nsummary='Listing fixture'\nwhen_to_use='Listing only'\nlicense='AGPL-3.0-only'\n").unwrap();
    std::fs::write(skill.join("instructions.md"), "Read the fixture.").unwrap();
    let run = fixture.cli(&["skills", "list"]);
    assert!(run.all().contains("table-name"), "{}", run.all());
    assert!(run.all().contains("header-name") && run.all().contains("differs"), "{}", run.all());
}
