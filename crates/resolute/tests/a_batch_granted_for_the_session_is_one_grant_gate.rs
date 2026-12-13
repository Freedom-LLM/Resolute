mod common;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::Value;

fn outside_files(fixture: &Fixture, tag: &str) -> Vec<std::path::PathBuf> {
    let dir = fixture.project().parent().unwrap().join(format!("out-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    ["auth.py", "config.py", "utils.py"]
        .iter()
        .map(|name| {
            let path = dir.join(name);
            std::fs::write(&path, format!("name = {name:?}\nvalue = 1\n")).unwrap();
            path
        })
        .collect()
}

fn three_reads(files: &[std::path::PathBuf]) -> Reply {
    let args = |path: &std::path::Path| format!("{{\"path\":\"{}\"}}", path.display());
    Reply::tools(&[("Read", args(&files[0])), ("Read", args(&files[1])), ("Read", args(&files[2]))])
}

fn granted(fixture: &Fixture, tag: &str, input: &str, replies: Vec<Reply>) -> (Vec<Value>, Value) {
    let files = outside_files(fixture, tag);
    let mut all = vec![three_reads(&files)];
    all.extend(replies);
    let provider = FakeProvider::start(all);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-batchgrant-0001\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "read the three files"], input);
    let events = fixture.events();
    assert!(
        run.all().contains("PERMISSION REQUIRED (3 reads batched)"),
        "the control failed: the three reads were not asked about as one batch:\n{}",
        run.all()
    );
    let session = events[0]["session"].as_str().unwrap().to_string();
    let layout = resolute::storage::Layout::at(fixture.home());
    let listed = resolute::cli::grants_cmd::session_grants(&layout, &session).expect("the grants listing");
    (events, listed)
}

#[test]
fn a_batch_answered_for_the_session_is_recorded_and_listed_as_one_grant() {
    let fixture = Fixture::new("batchgrant-one");
    let (events, listed) = granted(&fixture, "one", "s\n", vec![Reply::text("Read all three.")]);
    let decisions: Vec<&str> = events_of(&events, "perm_grant").iter().filter_map(|e| e["payload"]["decision"].as_str()).collect();
    assert_eq!(decisions.len(), 3, "the control failed: one perm_grant per call is not recorded: {decisions:?}");
    assert_eq!(
        decisions.iter().filter(|d| **d == "granted_session").count(),
        1,
        "one answer for the batch is recorded as a session grant per member, and the session holds only one: {decisions:?}"
    );
    assert_eq!(
        decisions.iter().filter(|d| **d == "granted_session_held").count(),
        2,
        "the members after the first are not recorded as covered by the batch's grant: {decisions:?}"
    );
    let rows = listed["grants"].as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), 1, "the grants list shows rows the session does not hold: {listed}");
}

#[test]
fn a_clear_after_a_batch_grant_leaves_nothing_listed_as_held() {
    let fixture = Fixture::new("batchgrant-clear");
    let (events, listed) = granted(&fixture, "clear", "s\n/clear\n", vec![Reply::text("Read all three.")]);
    assert!(
        !events_of(&events, "grant_revoked").is_empty(),
        "the control failed: /clear recorded the end of no grant: {events:#?}"
    );
    let rows = listed["grants"].as_array().cloned().unwrap_or_default();
    assert!(rows.is_empty(), "after /clear the grants list still shows batch members the session never held: {listed}");
}
