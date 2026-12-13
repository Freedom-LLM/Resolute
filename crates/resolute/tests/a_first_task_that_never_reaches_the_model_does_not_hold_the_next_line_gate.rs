mod common;

use common::{FakeProvider, Fixture, Reply};
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn a_run_given_its_lines(fixture: &Fixture, first_task: &str, piped: &str, within: Duration) -> bool {
    let mut run = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["run", "--answers-on-stdin", first_task])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the binary did not run"),
    );
    let mut stdin = run.take_stdin().expect("the run's input");
    stdin.write_all(piped.as_bytes()).expect("the piped lines were written");
    drop(stdin);
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if run.try_wait().ok().flatten().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    run.kill_hard();
    false
}

fn the_follow_up_was_read(fixture: &Fixture) -> bool {
    fixture.events().iter().any(|event| event["type"] == "user_msg" && event.to_string().contains("and now the follow-up"))
}

#[test]
fn a_first_task_a_hook_stops_before_the_model_lets_the_next_piped_line_in() {
    let fixture = Fixture::new("first-task-hook-stopped");
    let hook = fixture.root.join("block-hook.py");
    std::fs::write(&hook, "import sys\nfor line in sys.stdin:\n    sys.stdout.write('{\"response\":\"block\",\"reason\":\"not now\"}' + chr(10)); sys.stdout.flush()\n").unwrap();
    let provider = FakeProvider::start(vec![Reply::text("never asked")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[hooks.custom]\nstopper = {{ event = \"pre_model_turn\", command = \"python3 {}\", scope = \"project\" }}\n",
        provider.base_url(),
        hook.display()
    ));
    let finished = a_run_given_its_lines(&fixture, "the first task", "and now the follow-up\n/end\n", Duration::from_secs(45));
    let read = the_follow_up_was_read(&fixture);
    assert!(provider.requests().is_empty(), "the control failed: the hook did not keep the first task from the model");
    assert!(read && finished, "a first task a hook stopped before the model held the next piped line (read: {read}, the run ended: {finished})");
}

#[test]
fn a_first_task_too_big_for_the_window_lets_the_next_piped_line_in() {
    let fixture = Fixture::new("first-task-does-not-fit");
    let provider = FakeProvider::start(vec![Reply::text("never asked")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\ncontext_length = 64\n",
        provider.base_url()
    ));
    let finished = a_run_given_its_lines(&fixture, &"a first task far longer than the window can hold ".repeat(40), "and now the follow-up\n/end\n", Duration::from_secs(45));
    let read = the_follow_up_was_read(&fixture);
    assert!(provider.requests().is_empty(), "the control failed: the first task that does not fit was sent");
    assert!(read && finished, "a first task the window refused before the model held the next piped line (read: {read}, the run ended: {finished})");
}
