mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

struct Run {
    requests: usize,
    screen: String,
    events: Vec<serde_json::Value>,
}

fn run_scenario(tag: &str, enforce: &str) -> Run {
    let provider = FakeProvider::start(vec![
        Reply::text("DONE = the change is scoped."),
        Reply::text("DONE = notes.md will carry the decision."),
        Reply::tool("Bash", "{\"command\":\"echo hello > notes.md\"}"),
        Reply::text("All finished."),
        Reply::tool("Bash", "{\"command\":\"pytest -q\"}"),
        Reply::text("Verified: the suite ran after the change."),
    ]);
    let fixture = Fixture::new(tag);
    let modes = fixture.home().join("modes").join("checked");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(
        modes.join("resolute.toml"),
        format!(
            "[mode]\nname = \"checked\"\nversion = \"1.0.0\"\n\
             summary = \"Enforces VERIFY.\"\nlicense = \"AGPL-3.0\"\n\n\
             [layers]\nfull = \"checked-full.md\"\n\n\
             [policy]\nenforce_gates = [{enforce}]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        modes.join("checked-full.md"),
        "CHECKED MODE\n\nYou are always at exactly one gate: SCOPE → VERIFY → REPORT.\n\
         Verify every write before calling it done.\n",
    )
    .unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [bash_allowlist]\ncommands = [\"+pytest\"]\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));

    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.project().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pytest"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("pytest"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = fixture.cli_stdin_with_bash_path(
        &["run", "--mode", "checked", "record the decision"],
        "now write it\nand finish\n",
        &bin,
    );

    Run {
        requests: provider.requests().len(),
        screen: run.all(),
        events: fixture.events(),
    }
}

#[test]
fn gate_the_verify_lock_refuses_a_completion_on_an_unverified_write() {
    let run = run_scenario("verifylock", "\"VERIFY\"");

    let classes: Vec<(String, String)> = run
        .events
        .iter()
        .filter(|e| e["type"].as_str() == Some("tool_call"))
        .filter_map(|e| {
            Some((
                e["payload"]["args"]["command"].as_str()?.to_string(),
                e["action_class"].as_str().unwrap_or("<none>").to_string(),
            ))
        })
        .collect();
    assert_eq!(
        run.requests, 6,
        "the session finished on an unverified write: the VERIFY gate blocks \
         completion when writes exist in the cycle with no verification after \
         them. Classes: {classes:?}"
    );

    let engaged = events_of(&run.events, "lock_engaged");
    assert!(
        engaged.iter().any(
            |e| e["payload"]["reason"].as_str() == Some("verification_required")
                && e["payload"]["gate"].as_str() == Some("VERIFY")
        ),
        "no verification_required lock at VERIFY in the log: {:?}",
        run.events
            .iter()
            .filter_map(|e| e["type"].as_str())
            .collect::<Vec<_>>()
    );

    let told = run
        .events
        .iter()
        .filter(|e| e["type"].as_str() == Some("user_msg"))
        .filter_map(|e| e["payload"]["content"].as_str())
        .find(|c| c.contains("VERIFY"))
        .unwrap_or_else(|| {
            panic!(
                "the agent was never told why it could not finish: {:?}",
                run.events
                    .iter()
                    .filter_map(|e| e["type"].as_str())
                    .collect::<Vec<_>>()
            )
        });
    assert!(
        told.contains("no successful check has been credited since the last write"),
        "the message does not name what is missing: {told}"
    );

    let released = events_of(&run.events, "lock_released");
    assert!(
        released
            .iter()
            .any(|e| e["payload"]["reason"].as_str() == Some("verification_passed")),
        "the lock never released: {:?}",
        released
    );
}

#[test]
fn control_a_mode_that_enforces_nothing_lets_the_same_session_finish() {
    let run = run_scenario("verifylockoff", "");

    assert_eq!(
        run.requests, 4,
        "the completion was refused by a mode that enforces nothing. \
         Screen:\n{}",
        run.screen
    );
    assert!(
        events_of(&run.events, "lock_engaged").is_empty(),
        "a mode with an empty enforce_gates engaged a lock"
    );
}
