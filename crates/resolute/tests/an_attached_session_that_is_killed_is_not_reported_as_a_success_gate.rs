mod common;

use common::processes::Owned;
use common::{BIN, FakeProvider, Fixture, Reply};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wait_until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done()
}

fn attached_until(tag: &str, ended_by_a_kill: bool) -> (Option<i32>, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}{}", run.stdout, run.stderr))
        .to_string();
    let mut client = Owned::adopt(
        Command::new(BIN)
            .args(["attach", &session])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the client did not start"),
    );
    let held_open = client.take_stdin().expect("the client's stdin");
    let listed = wait_until(Duration::from_secs(20), || {
        fixture.cli(&["sessions"]).all().contains(&session)
    });
    std::thread::sleep(Duration::from_millis(500));
    let ended = match ended_by_a_kill {
        true => fixture.cli(&["kill", &session]).all(),
        false => fixture.cli(&["detach", &session]).all(),
    };
    let mut code = None;
    wait_until(Duration::from_secs(20), || {
        code = client.try_wait().ok().flatten().and_then(|status| status.code());
        code.is_some()
    });
    drop(held_open);
    assert!(listed, "the session never showed as running, so nothing was measured: {ended}");
    (code, ended)
}

#[test]
fn a_terminal_attached_to_a_session_that_is_killed_exits_as_a_failure() {
    let (code, ended) = attached_until("attach-killed", true);
    assert_eq!(code, Some(1), "the attached terminal reported a killed session as a success: {ended}");
}

#[test]
fn control_a_terminal_whose_session_is_detached_exits_as_a_success() {
    let (code, ended) = attached_until("attach-detached", false);
    assert_eq!(code, Some(0), "a detach is not a failure: {ended}");
}
