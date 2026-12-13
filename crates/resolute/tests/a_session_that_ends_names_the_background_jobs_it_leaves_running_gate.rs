mod common;

use common::{FakeProvider, Fixture, Reply};

fn stop(pid: &str) {
    let _ = std::process::Command::new("kill").arg("-9").arg(pid).status();
}

fn run_with(tag: &str, command: &str, background: bool) -> String {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\":\"{command}\",\"background\":{background}{}}}", if background { ",\"canary\":{\"expected_sec\":60}" } else { "" })),
        Reply::text("Started."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\n\
         [bash_allowlist]\ncommands = [\"+sleep\"]\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "start the job"], if background { "y\n/end\n" } else { "/end\n" });
    run.all()
}

#[test]
fn a_job_still_running_when_the_session_ends_is_named_with_its_pid() {
    let screen = run_with("bgleft", "sleep 47", true);
    let pid = screen
        .split("(pid ")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .map(str::to_string);
    if let Some(pid) = pid.as_deref() {
        stop(pid);
    }
    assert!(screen.contains("Started."), "the control failed: the turn did not finish: {screen}");
    assert!(
        screen.contains("still running") && screen.contains("sleep 47"),
        "a session ended with its background job running and said nothing about it:\n{screen}"
    );
    assert!(pid.is_some_and(|pid| pid.parse::<u32>().is_ok()), "the job's pid is not named: {screen}");
}

#[test]
fn control_a_session_that_started_no_job_names_none() {
    let screen = run_with("bgnone", "ls", false);
    assert!(screen.contains("Started."), "the control failed: the turn did not finish: {screen}");
    assert!(!screen.contains("still running"), "a session that started no background job named one:\n{screen}");
}
