mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn gates(events: &[serde_json::Value]) -> Vec<String> {
    events_of(events, "gate_change")
        .into_iter()
        .filter_map(|e| e["payload"]["to_gate"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn plan_approval_turned_on_in_a_session_is_still_on_after_its_resume() {
    let provider = FakeProvider::start(vec![
        Reply::text("Gate: SCOPE\nDONE = the auth fix lands in src/auth.rs."),
        Reply::text("Gate: SCOPE\nDONE = the auth fix lands in src/auth.rs, as before."),
    ]);
    let fixture = Fixture::new("plan-across-resume");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let first = fixture.cli_stdin(&["run", "--no-setup", "--mode", "deep-reasoning"], "/plan on\nfix the auth bug\n");
    fixture.stop_daemon();
    let before = fixture.events();
    assert_eq!(
        events_of(&before, "plan_review_requested").len(),
        1,
        "the control failed: a DONE at SCOPE with /plan on did not ask for a review:\n{}",
        first.all()
    );
    let id = before[0]["session"].as_str().unwrap_or_default().to_string();

    let resumed = fixture.cli_stdin(&["resume", &id, "--no-setup"], "carry on with the fix\n");
    let after = fixture.events();
    let new = &after[before.len()..];
    println!("gates after the resume: {:?}\n{}", gates(new), resumed.all());
    assert_eq!(
        gates(new).first().map(String::as_str),
        Some("SCOPE"),
        "the resumed gate cycle does not restart at SCOPE: {:?}\n{}",
        gates(new),
        resumed.all()
    );
    assert_eq!(
        events_of(new, "plan_review_requested").len(),
        1,
        "plan approval turned on with /plan on was off after the resume, so a DONE at SCOPE went unreviewed:\n{}",
        resumed.all()
    );
}
