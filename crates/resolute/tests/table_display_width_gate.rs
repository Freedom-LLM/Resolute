mod common;

use common::Fixture;
use resolute::cli::{automations_cmd, bundle_cmd, mcp_cmd, sessions_cmd, table};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn at(line: &str, marker: &str) -> usize {
    line[..line.find(marker).expect(marker)].width()
}

#[test]
fn cells_pad_cjk_and_combining_marks_in_each_direction() {
    let value = table::cell("漢字e\u{301}\t");
    assert_eq!(value.display_columns(), 6);
    assert_eq!(format!("{value:<9}"), "漢字e\u{301}    ");
    assert_eq!(format!("{value:>9}"), "   漢字e\u{301} ");
    assert_eq!(format!("{value:^10}"), "  漢字e\u{301}   ");
    assert_eq!(format!("{value:>2}"), "漢字e\u{301} ");
    assert_eq!(table::fit_table_cell("漢字漢字漢字", 8), "漢字...");
    assert_eq!(table::fit_table_cell("e\u{301}漢字漢字", 6), "e\u{301}漢...");
}

#[test]
fn every_session_column_after_a_cjk_name_keeps_its_heading_alignment() {
    let row = sessions_cmd::Row {
        id: "sample".into(),
        state: resolute::session::state::State::Created,
        project: String::new(),
        model: "漢字漢字e\u{301}".into(),
        fell_back_to: None,
        events: 1,
        started: String::new(),
        agent: Some("漢字漢字漢字".into()),
        turns: 7,
        duration_sec: Some(1),
        last_activity: "recent".into(),
        not_whole: None,
        first_words: None,
        first_words_from: None,
        first_words_via: None,
        name: None,
    };
    let shown = sessions_cmd::sessions_table(&[row]);
    let lines: Vec<_> = shown.lines().collect();
    for (heading, value, right) in [("MODEL", "漢字漢字e", false), ("TURNS", "7", true), ("DURATION", "1s", true), ("LAST ACTIVITY", "recent", false)] {
        let end = |line: &str, text: &str| at(line, text) + if right { text.width() } else { 0 };
        assert_eq!(end(lines[0], heading), end(lines[1], value), "{shown}");
    }
}

#[test]
fn prompt_names_and_categories_keep_the_following_columns_under_headings() {
    let fixture = Fixture::new("cjk-prompt");
    let made = fixture.cli(&["prompt", "new", "漢字漢字漢字", "--category", "漢字漢字漢字", "--body", "body"]);
    assert!(made.ok, "{}", made.all());
    let listed = fixture.cli(&["prompt", "list"]);
    assert!(listed.ok, "{}", listed.all());
    let lines: Vec<_> = listed.stdout.lines().filter(|line| line.contains("FIRST LINE") || line.contains("body")).collect();
    assert_eq!(lines.len(), 2, "{}", listed.all());
    assert_eq!(at(lines[0], "FIRST LINE"), at(lines[1], "body"), "{}", listed.all());
}

#[test]
fn model_names_keep_every_following_column_under_its_heading() {
    let fixture = Fixture::new("cjk-model");
    let made = fixture.cli(&["models", "add", "--backend", "custom", "--id", "sample/model", "--name", "漢字漢字漢字e\u{301}", "--config-key", "sample", "--license-class", "own", "--instruction-tier", "medium"]);
    assert!(made.ok, "{}", made.all());
    let listed = fixture.cli(&["models", "list"]);
    assert!(listed.ok, "{}", listed.all());
    let heading = listed.stdout.lines().find(|line| line.starts_with("ID ")).unwrap();
    let row = listed.stdout.lines().find(|line| line.starts_with("sample/model")).unwrap();
    for (label, value) in [("Provider", "sample "), ("Adapter", "openai_compat"), ("License Class", "own"), ("Tier", "medium")] {
        assert_eq!(at(heading, label), at(row, value), "{}", listed.all());
    }
}

#[test]
fn automation_and_mcp_rows_align_after_wide_names() {
    let shown = automations_cmd::render_the_listing(&json!({"automations": [
        {"id": 1, "name": "漢字漢字", "enabled": true, "reading": "marker"},
        {"id": 2, "name": "ascii", "enabled": true, "reading": "marker"}
    ]}));
    let lines: Vec<_> = shown.lines().filter(|line| line.contains("marker")).collect();
    assert_eq!(lines.len(), 2, "{shown}");
    assert_eq!(at(lines[0], "marker"), at(lines[1], "marker"), "{shown}");
    let shown = mcp_cmd::render_list(&["漢字漢字", "ascii"].map(|name| mcp_cmd::Listed {
        name: name.into(), reached_at: "endpoint".into(), connected: true, detail: "marker".into(),
    }));
    let lines: Vec<_> = shown.lines().filter(|line| line.contains("marker") || line.contains("endpoint")).collect();
    assert_eq!(lines.len(), 4, "{shown}");
    let expected = 10 + 8 + 2;
    for line in lines {
        assert_eq!(at(line, if line.contains("marker") { "marker" } else { "endpoint" }), expected, "{shown}");
    }
}

#[test]
fn bundle_versions_stay_under_the_heading_after_cjk_names() {
    let shown = bundle_cmd::refusal(&[resolute::agents::bundle::Dependency {
        kind: "skill".into(), name: "漢字漢字漢字".into(), range: "1.0.0".into(),
    }]);
    let heading = shown.lines().find(|line| line.contains("VERSION")).unwrap();
    let row = shown.lines().find(|line| line.contains("1.0.0")).unwrap();
    assert_eq!(at(heading, "VERSION"), at(row, "1.0.0"), "{shown}");
}

#[test]
fn canary_columns_remain_aligned_after_a_truncated_cjk_name() {
    let fixture = Fixture::new("cjk-canary");
    let layout = resolute::storage::Layout::at(fixture.home());
    let policy = resolute::storage::perms::Policy::default();
    let name = "漢字".repeat(16);
    resolute::session::Meta {
        session_id: "sample".to_string(),
        state: resolute::session::State::Running,
        project_path: fixture.root.display().to_string(),
        model_id: "test/model".to_string(),
        parent_session: None,
        last_seq: 0,
        log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: resolute::session::SESSION_LOG_VERSION,
    }
    .write(&layout, policy)
    .expect("the creating session's meta");
    let args = json!({"action": "create", "name": name, "target_type": "file", "target": fixture.root.join("sample.log").display().to_string(), "interval_sec": 5, "metrics": ["size_bytes"], "completion_criteria": ["file_stalled=99"]});
    resolute::tools::canary::actions::run(&layout, policy, "sample", None, resolute::tools::canary::actions::By::Operator, args.as_object().unwrap()).unwrap();
    let listed = resolute::cli::canary_cmd::list(&layout, false);
    assert!(listed.ok, "{:?}", listed.lines);
    let row = &listed.lines[1];
    let heading = &listed.lines[0];
    assert!(row.contains("..."), "{row}");
    assert_eq!(at(row, "active"), at(heading, "STATUS"), "{heading}\n{row}");
    let starts = |line: &str| -> Vec<usize> {
        let mut previous = ' ';
        line.char_indices().filter_map(|(byte, c)| {
            let begins = previous == ' ' && c != ' ';
            previous = c;
            begins.then(|| line[..byte].width())
        }).collect()
    };
    assert_eq!(starts(row), starts(heading), "{heading}\n{row}");
}

#[test]
fn cleanup_keeps_the_size_column_after_wide_descriptions() {
    let fixture = Fixture::new("cjk-cleanup");
    let layout = resolute::storage::Layout::at(fixture.home());
    let cleaning = sessions_cmd::Cleaning {
        layout: &layout, query: Default::default(), cascade: None,
        policy: resolute::storage::perms::Policy::default(),
    };
    let candidates = ["漢字".repeat(20), "short".into()].map(|description| sessions_cmd::Candidate {
        id: "sample".into(), description, started: String::new(), own_bytes: 1024, frees_bytes: 0,
    });
    let shown = cleaning.render(&candidates);
    let rows: Vec<_> = shown.lines().filter(|line| line.contains("sample")).collect();
    assert_eq!(rows.len(), 2, "{shown}");
    assert_eq!(rows[0].width(), rows[1].width(), "{shown}");
    assert!(rows[0].contains("..."), "{shown}");
}

#[test]
fn custom_hook_names_keep_the_event_and_scope_columns_aligned() {
    let fixture = Fixture::new("cjk-hooks");
    fixture.write_config("[hooks.custom]\n\"漢字漢字漢字\" = { event = \"pre_tool_call\", command = \"true\", scope = \"global\" }\nascii = { event = \"pre_tool_call\", command = \"true\", scope = \"global\" }\n");
    let listed = fixture.cli(&["hooks"]);
    assert!(listed.ok, "{}", listed.all());
    let lines: Vec<_> = listed.stdout.lines().filter(|line| (line.contains("漢字") || line.contains("ascii")) && line.contains("pre_tool_call")).collect();
    assert_eq!(lines.len(), 2, "{}", listed.all());
    for marker in ["pre_tool_call", "global"] {
        assert_eq!(at(lines[0], marker), at(lines[1], marker), "{}", listed.all());
    }
}

#[test]
fn unreadable_plugin_names_keep_version_and_state_under_headings() {
    let fixture = Fixture::new("cjk-plugins");
    let name = "漢字漢字漢字漢字";
    let dir = fixture.home().join("plugins").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), "[plugin]\nname = [\n").unwrap();
    let listed = fixture.cli(&["plugins", "list"]);
    let heading = listed.stdout.lines().find(|line| line.starts_with("NAME")).expect(&listed.stdout);
    let row = listed.stdout.lines().find(|line| line.starts_with(name)).expect(&listed.stdout);
    assert_eq!(at(row, "-"), at(heading, "VERSION"), "{}", listed.all());
    assert_eq!(at(row, "NOT LOADED"), at(heading, "STATE"), "{}", listed.all());
}
