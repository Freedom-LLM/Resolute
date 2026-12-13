mod common;

use common::Fixture;

#[test]
fn a_dry_run_leaves_an_earlier_removal_untouched() {
    let fixture = Fixture::new("dry-run-leftover");
    let leftover = fixture.home().join(".session-removing-s_previous");
    std::fs::create_dir_all(&leftover).unwrap();
    let marker = leftover.join("kept.txt");
    std::fs::write(&marker, "unfinished removal\n").unwrap();
    let run = fixture.cli(&["sessions", "clean", "--dry-run", "--older-than", "0s"]);
    assert!(run.ok, "{}", run.all());
    assert_eq!(common::reads::absent_or_read(&marker), "unfinished removal\n", "{}", run.all());
    let real = fixture.cli(&["sessions", "clean", "--older-than", "0s"]);
    assert!(real.ok, "{}", real.all());
    assert!(!leftover.exists(), "a real clean must still finish the earlier removal: {}", real.all());
}

#[test]
fn a_session_listing_that_cannot_scan_exits_with_failure() {
    let fixture = Fixture::new("listing-unreadable");
    std::fs::write(fixture.home().join("sessions"), "not a directory\n").unwrap();
    let run = fixture.cli(&["sessions", "--json"]);
    assert_eq!(run.code(), 1, "{}", run.all());
    let document: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    assert!(!document["unreadable"].as_array().unwrap().is_empty(), "{document}");
}

#[test]
fn usage_does_not_report_an_unreadable_sessions_store_as_empty() {
    let mut wrong = Vec::new();
    for args in [
        &["usage", "--json"][..],
        &["usage", "--all", "--json"][..],
        &["usage", "--by-model", "--json"][..],
        &["usage", "--project"][..],
        &["usage", "--project", "--json"][..],
    ] {
        let fixture = Fixture::new("usage-unreadable");
        std::fs::write(fixture.home().join("sessions"), "not a directory\n").unwrap();
        let run = fixture.cli(args);
        if run.code() != 1 || !run.all().contains("cannot be read") {
            wrong.push(format!("{args:?}: exit {}: {}", run.code(), run.all()));
        }
        if args.contains(&"--json") {
            let document: serde_json::Value = serde_json::from_str(run.all().trim()).unwrap();
            assert!(!document["unreadable"].as_array().unwrap().is_empty(), "{document}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn config_check_inspects_the_explicit_configuration() {
    let fixture = Fixture::new("check-explicit-config");
    fixture.write_config("[broken\n");
    let alternate = fixture.root.join("alternate.toml");
    std::fs::write(&alternate, resolute::setup::silent::reference_config()).unwrap();
    let run = fixture.cli(&["--config", alternate.to_str().unwrap(), "config", "check"]);
    assert_eq!(run.code(), 0, "{}", run.all());
    assert_eq!(std::fs::read_to_string(fixture.home().join("config.toml")).unwrap(), "[broken\n");
    let older = resolute::setup::silent::reference_config().lines().filter(|line| !line.starts_with("# retain_days =")).collect::<Vec<_>>().join("\n");
    std::fs::write(&alternate, older).unwrap();
    let updated = fixture.cli_stdin(&["--config", alternate.to_str().unwrap(), "config", "check"], "y\n");
    assert!(updated.ok, "{}", updated.all());
    let document: toml_edit::DocumentMut = std::fs::read_to_string(&alternate).unwrap().parse().unwrap();
    assert_eq!(document["daemon_log"]["retain_days"].as_integer(), Some(5));
    assert_eq!(std::fs::read_to_string(fixture.home().join("config.toml")).unwrap(), "[broken\n");
}

#[test]
fn all_session_mcp_cost_comes_from_sampling() {
    let fixture = Fixture::new("mcp-category-cost");
    fixture.write_config("[model]\nbackend='custom'\nid='test/model'\n");
    let session = fixture.home().join("sessions/s_category");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("meta.json"), serde_json::json!({"session_id":"s_category","state":"completed","project_path":fixture.project(),"model_id":"test/model","last_seq":2,"log_version":1,"min_reader":1}).to_string()).unwrap();
    let mut events = String::new();
    for (seq, (kind, payload)) in [
        ("model_turn", serde_json::json!({"turn":0,"finish_reason":"stop","tokens_in":100,"tokens_out":20,"total_tokens":120,"cost":1.0})),
        ("mcp_sampling_served", serde_json::json!({"server":"sampler","usage":{"prompt_tokens":7,"completion_tokens":3},"cost":0.25})),
    ].into_iter().enumerate() {
        events.push_str(&serde_json::json!({"seq":seq+1,"ts":resolute::events::clock::now_iso8601(),"session":"s_category","type":kind,"payload":payload}).to_string());
        events.push('\n');
    }
    std::fs::write(session.join("events.jsonl"), events).unwrap();
    let run = fixture.cli(&["usage", "--all", "--category", "mcp"]);
    assert!(run.ok, "{}", run.all());
    assert!(run.stdout.contains("Cost: $0.25") && !run.stdout.contains("$1.00"), "{}", run.all());
    let row: Vec<&str> = run.stdout.lines().find(|line| line.starts_with("s_category")).unwrap().split_whitespace().collect();
    assert_eq!(&row[1..5], &["1", "7", "3", "10"], "{}", run.all());
    let session_only = fixture.cli(&["usage", "--all", "--category", "session"]);
    assert!(session_only.stdout.contains("Cost: $1.00"), "{}", session_only.all());
}

#[test]
fn every_stream_line_ending_keeps_events_and_completion() {
    for ending in ["\n", "\r\n", "\r"] {
        let input = format!("event: message{ending}data: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}{ending}{ending}data: [DONE]{ending}{ending}");
        for split in 0..=input.len() {
            let mut parser = resolute::gateway::sse::FrameParser::new();
            let mut frames = parser.push(&input.as_bytes()[..split]);
            frames.extend(parser.push(&input.as_bytes()[split..]));
            assert_eq!(frames.len(), 1, "{ending:?}, split {split}: {frames:?}");
            assert!(parser.saw_done(), "{ending:?}, split {split}");
            assert_eq!(frames[0].event.as_deref(), Some("message"));
            let mapped = resolute::gateway::openai::Mapper::new().frame(&frames[0].data).unwrap();
            assert!(format!("{mapped:?}").contains("TextDelta(\"ok\")"), "{mapped:?}");
            assert!(parser.finish().is_none());
        }
    }
}

#[test]
fn mixed_stream_line_endings_survive_single_byte_delivery() {
    let input = b": keepalive\r\nevent: message\rdata: first\r\ndata: second\n\rdata: [DONE]\r\n\n";
    let mut parser = resolute::gateway::sse::FrameParser::new();
    let mut frames = Vec::new();
    for byte in input { frames.extend(parser.push(std::slice::from_ref(byte))); }
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0].event.as_deref(), Some("message"));
    assert_eq!(frames[0].data, "first\nsecond");
    assert!(parser.saw_done());
    assert!(parser.finish().is_none());
    let next = parser.push(b"data: again\r\r");
    assert_eq!(next[0].data, "again");
}
