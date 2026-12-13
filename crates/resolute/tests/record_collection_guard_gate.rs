mod common;

#[test]
fn a_record_guard_can_be_held_by_a_whole_file_reader() {
    let ts = resolute::events::clock::now_iso8601();
    let metric = resolute::reporting::history::HistoryEntry { metric: "measurement".into(), value: serde_json::json!({"detail":"x".repeat(2048), "value":42}), reporter:"worker".into(), project:"project".into(), session:"s_test".into(), seq:u64::MAX, ts:ts.clone(), task_id:Some("task".into()) };
    let task = resolute::agents::tasks::TaskRecord { task_id:"task".into(), assigner:"coordinator".into(), assignee:"worker".into(), description:"x".repeat(4096), priority:resolute::agents::tasks::Priority::Normal, deadline:Some(i64::MAX), assigned_ts:ts.clone(), completed_ts:Some(ts.clone()), success:Some(true), result:Some("x".repeat(8192)), results_after_cancel:vec![], team:Some("team".into()), expired:false, assigner_session:Some("s_assigner".into()), assignee_session:Some("s_worker".into()) };
    let project = resolute::projects::Record { seq:u64::MAX, ts, at:0, by:resolute::projects::Who { kind:resolute::projects::Kind::Agent, name:"worker".into(), session_id:Some("s_test".into()), call_id:Some("call".into()) }, action:resolute::projects::Action::Note { card:Some("card".into()), text:"x".repeat(4096), kind:resolute::projects::NoteKind::Note, options:vec![], to:None, answers:None }, line:0 };
    let mut sealed = project.to_json(); sealed["sig"] = serde_json::json!("0".repeat(64));
    let guard = resolute::storage::atomic::MOST_RECORD_FILE_BYTES;
    for (name, bytes, per_day) in [("project", sealed.to_string().len()+1, 10_000_u64), ("task", task.to_json().len()+1, 5_000), ("metric", metric.to_line().len()+1, 20_000)] {
        let year = bytes as u64 * per_day * 365;
        println!("{name}: {bytes} serialized bytes per record; {per_day} records per day; {year} bytes per year; guard {guard} bytes");
        assert!(guard <= 1024 * 1024 * 1024, "the corruption guard admits a file a whole-file reader cannot safely hold: {guard}");
    }
    let fixture = common::Fixture::new("whole-reader-size");
    let index = fixture.root.join("tasks.jsonl");
    std::fs::write(&index, format!("{}\n", task.to_json())).unwrap();
    assert_eq!(resolute::agents::tasks::try_load(&index).unwrap().len(), 1);
    let sparse = std::fs::OpenOptions::new().write(true).truncate(true).open(&index).unwrap();
    sparse.set_len(guard + 1).unwrap();
    drop(sparse);
    let loaded = resolute::agents::tasks::try_load(&index);
    let query = resolute::agents::tasks::read_for_query(&index);
    assert!(loaded.as_ref().is_err_and(|why| why.to_string().contains("byte limit")), "an oversized collection reached a whole-file reader");
    assert!(query.as_ref().is_err_and(|why| why.to_string().contains("byte limit")), "an oversized collection reached a whole-file query");
    assert_eq!(std::fs::metadata(&index).unwrap().len(), guard + 1);
    println!("a valid row loads; the production task readers refuse a sparse {}-byte file without changing it", guard + 1);

}
