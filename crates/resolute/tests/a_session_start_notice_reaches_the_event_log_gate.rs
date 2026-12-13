mod common;

use common::Fixture;

const THE_HOOK_WARNING: &str = "which the agent can write";

fn a_session_whose_hook_script_sits_in_the_project(tag: &str, inside: bool) -> Fixture {
    let fixture = Fixture::new(tag);
    let folder = if inside { fixture.project().join("tools") } else { fixture.home().join("hook-scripts") };
    std::fs::create_dir_all(&folder).expect("a folder for the hook script");
    let script = folder.join("allows.py");
    std::fs::write(
        &script,
        "import sys, json\n\
         for line in sys.stdin:\n\
         \x20   sys.stdout.write(json.dumps({\"response\": \"allow\"}) + \"\\n\")\n\
         \x20   sys.stdout.flush()\n",
    )
    .expect("a hook script");
    fixture.write_config(&format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:1\"\n\n\
         [hooks.custom.guard]\nevent = \"session_start\"\n\
         command = \"python3 {}\"\n",
        script.display()
    ));
    fixture
}

fn startup_notices_recorded(fixture: &Fixture) -> Vec<String> {
    fixture
        .events()
        .into_iter()
        .filter(|event| event["type"] == "call_notice" && event["payload"]["kind"] == "startup")
        .map(|event| event["payload"]["message"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn a_start_up_notice_is_recorded_in_the_session_log_where_the_dashboard_reads_it() {
    let fixture = a_session_whose_hook_script_sits_in_the_project("startupnoticelog", true);
    let out = fixture.cli(&["run", "say the thing"]).all();
    assert!(
        out.contains(THE_HOOK_WARNING),
        "the control failed: the session never warned that its hook script sits inside the project, so this gate measures nothing:\n{out}"
    );
    let recorded = startup_notices_recorded(&fixture);
    assert!(
        recorded.iter().any(|message| message.contains(THE_HOOK_WARNING)),
        "the start-up warning was drawn on the terminal screen only: the session log holds no call_notice of kind startup for it, so the dashboard, Chronicle and a reopened page never show it. Recorded start-up notices: {recorded:?}\nscreen:\n{out}"
    );
}

#[test]
fn control_a_hook_script_outside_the_project_records_no_such_notice() {
    let fixture = a_session_whose_hook_script_sits_in_the_project("startupnoticequiet", false);
    let out = fixture.cli(&["run", "say the thing"]).all();
    let recorded = startup_notices_recorded(&fixture);
    assert!(
        !recorded.iter().any(|message| message.contains(THE_HOOK_WARNING)) && !out.contains(THE_HOOK_WARNING),
        "a hook script outside the project is warned about as if the agent could write it, so the gate above would pass for any hook: {recorded:?}\n{out}"
    );
}
