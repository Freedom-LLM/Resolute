mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

struct Run {
    screen: String,
    events: Vec<serde_json::Value>,
    project: std::path::PathBuf,
    _fixture: Fixture,
}

fn run_scenario(tag: &str, failure_recovery: bool) -> Run {
    run_replies(
        tag,
        failure_recovery,
        vec![
            Reply::tool("Write", "{\"path\":\"blocked/a.txt\",\"content\":\"x\\n\"}"),
            Reply::tool("Bash", "{\"command\":\"echo held > held.txt\"}"),
            Reply::tool_saying(
                "MISS: blocked is a file, so nothing can be written under it.",
                "Bash",
                "{\"command\":\"ls\"}",
            ),
            Reply::tool("Bash", "{\"command\":\"echo free > free.txt\"}"),
            Reply::text("Finished."),
        ],
        "",
    )
}

fn run_replies(tag: &str, failure_recovery: bool, replies: Vec<Reply>, input: &str) -> Run {
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    std::fs::write(fixture.project().join("blocked"), "a file, not a directory\n").unwrap();
    let modes = fixture.home().join("modes").join("careful");
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(
        modes.join("resolute.toml"),
        format!(
            "[mode]\nname = \"careful\"\nversion = \"1.0.0\"\n\
             summary = \"Recovers from a failure.\"\nlicense = \"AGPL-3.0\"\n\n\
             [layers]\nfull = \"careful-full.md\"\n\n\
             [policy]\nenforce_gates = []\nfailure_recovery = {failure_recovery}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        modes.join("careful-full.md"),
        "CAREFUL MODE\n\nYou are always at exactly one gate: SCOPE → ATTACK → REPORT.\n\
         Diagnose a failure before retrying it.\n",
    )
    .unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "--mode", "careful", "write the note"], input);

    Run {
        screen: run.all(),
        events: fixture.events(),
        project: fixture.project(),
        _fixture: fixture,
    }
}

fn result_of_command<'a>(events: &'a [serde_json::Value], command: &str) -> &'a serde_json::Value {
    let at = events
        .iter()
        .position(|e| {
            e["type"].as_str() == Some("tool_call")
                && e["payload"]["args"]["command"].as_str() == Some(command)
        })
        .unwrap_or_else(|| panic!("the model's `{command}` never reached the log"));
    let id = events[at]["payload"]["call_id"].as_str().unwrap_or_default();
    events[at..]
        .iter()
        .find(|e| {
            e["type"].as_str() == Some("tool_result")
                && e["payload"]["call_id"].as_str() == Some(id)
        })
        .unwrap_or_else(|| panic!("`{command}` has no result in the log"))
}

#[test]
fn a_shell_write_is_held_while_a_failed_file_is_under_recovery() {
    let run = run_scenario("pathlessheld", true);

    let write_failed = events_of(&run.events, "tool_result")
        .into_iter()
        .any(|e| e["payload"]["success"].as_bool() == Some(false));
    assert!(write_failed, "the Write under a file never failed, so nothing was under recovery");

    assert!(
        !run.project.join("held.txt").exists(),
        "a shell write that names no file ran while `blocked/a.txt` was locked by failure \
         recovery. Screen:\n{}",
        run.screen
    );
    let held = result_of_command(&run.events, "echo held > held.txt");
    assert_eq!(held["payload"]["success"].as_bool(), Some(false));
    let said = held["payload"]["error"].as_str().unwrap_or_default();
    assert!(
        said.contains("blocked/a.txt") && said.contains("names no file"),
        "the refusal does not say which file holds it or why this call is held: {said}"
    );

    let unlocked = events_of(&run.events, "recovery_unlocked");
    assert!(
        unlocked.iter().any(|e| e["payload"]["path"].as_str() == Some("blocked/a.txt")
            && e["payload"]["evidence_tool"].as_str() == Some("Bash")),
        "a shell read after the MISS did not unlock the failed file: {unlocked:?}"
    );
    assert!(
        run.project.join("free.txt").exists(),
        "the shell write after the diagnosis and the evidence did not run. Screen:\n{}",
        run.screen
    );
}

#[test]
fn control_without_failure_recovery_the_same_shell_write_runs() {
    let run = run_scenario("pathlessfree", false);
    assert!(
        run.project.join("held.txt").exists(),
        "the shell write did not run even with failure recovery off, so the held case \
         proves nothing. Screen:\n{}",
        run.screen
    );
    assert!(events_of(&run.events, "recovery_unlocked").is_empty());
}

fn run_after_a_failed_write(tag: &str, input: &str) -> Run {
    run_replies(
        tag,
        true,
        vec![
            Reply::tool("Write", "{\"path\":\"blocked/a.txt\",\"content\":\"x\\n\"}"),
            Reply::text("The write failed."),
            Reply::tool("Bash", "{\"command\":\"echo held > held.txt\"}"),
            Reply::text("Finished."),
        ],
        input,
    )
}

#[test]
fn the_operators_unlock_releases_the_failure_recovery_lock() {
    let run = run_after_a_failed_write("pathlessunlock", "/unlock the operator checked it\ntry again\n");
    assert!(
        !events_of(&run.events, "unlock_override").is_empty(),
        "the /unlock never reached the log. Screen:\n{}",
        run.screen
    );
    assert!(
        run.project.join("held.txt").exists(),
        "/unlock did not release the failure-recovery lock, so the operator has no way past \
         it. Screen:\n{}",
        run.screen
    );
}

#[test]
fn control_without_the_unlock_the_same_write_stays_held() {
    let run = run_after_a_failed_write("pathlessnounlock", "try again\n");
    assert!(
        !run.project.join("held.txt").exists(),
        "the write ran with no /unlock, so the unlock case proves nothing. Screen:\n{}",
        run.screen
    );
}
