mod common;

use common::Fixture;

fn a_session_with_a_failing_hook(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    let script = fixture.project().join("stops.py");
    std::fs::write(&script, "import sys\nsys.exit(7)\n").expect("a hook script");
    fixture.write_config(&format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:1\"\n\n\
         [hooks.custom.probe]\nevent = \"session_start\"\n\
         command = \"python3 {}\"\n",
        script.display()
    ));
    fixture
}

#[test]
fn a_hook_that_did_not_answer_is_said_on_the_screen_and_not_only_in_the_log() {
    let fixture = a_session_with_a_failing_hook("hookfailsaid");
    let out = fixture.cli(&["run", "say the thing"]).all();

    assert!(
        out.contains("Hook `probe`"),
        "a hook of the operator's own did not answer and nothing they can see \
         says so:\n{out}"
    );
    assert!(
        out.contains("did not object"),
        "the operator is told a hook failed and not what that meant for the \
         thing it was attached to:\n{out}"
    );
    assert!(
        out.contains("stopped without answering"),
        "the hook stopped and the operator is given some other reading of \
         it:\n{out}"
    );
    assert!(
        out.contains("[hooks.custom.probe]"),
        "the operator is told a hook is misbehaving and not which entry turns \
         that one off:\n{out}"
    );
}

#[test]
fn the_same_notice_reaches_a_session_that_paints_no_screen() {
    let fixture = a_session_with_a_failing_hook("hookfailjson");
    let run = fixture.cli(&["run", "--json", "say the thing"]);

    assert!(
        run.stderr.contains("Hook `probe`"),
        "a hook failed in a session nobody is watching and the notice went \
         nowhere:\nstdout:\n{}\nstderr:\n{}",
        run.stdout,
        run.stderr
    );
    assert!(
        run.stdout.lines().any(|line| !line.trim().is_empty()),
        "the event stream printed nothing, so no line of it was checked"
    );
    for line in run.stdout.lines().filter(|line| !line.trim().is_empty()) {
        serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|err| {
            panic!("a line of the event stream does not parse as JSON ({err}): {line}")
        });
    }
}

#[test]
fn control_a_session_whose_hooks_all_answer_says_nothing_about_them() {
    let fixture = Fixture::new("hookfailcontrol");
    let script = fixture.project().join("allows.py");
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
         [hooks.custom.probe]\nevent = \"session_start\"\n\
         command = \"python3 {}\"\n",
        script.display()
    ));
    let out = fixture.cli(&["run", "say the thing"]).all();

    assert!(
        !out.contains("did not object"),
        "a hook that answered is written up as one that did not, so the gate \
         above would fire for any hook at all:\n{out}"
    );
}
