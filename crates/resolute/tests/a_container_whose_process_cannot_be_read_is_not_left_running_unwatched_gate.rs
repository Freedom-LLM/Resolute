mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const CONTAINER: &str = "4f1c2a7d9e3b5c8a0f6d2e4b7a9c1d3e5f7a9b0c2d4e6f8a1b3c5d7e9f0a2b4c";

fn a_runtime_that_cannot_say_the_main_process(fixture: &Fixture) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture.home().join("fakebin");
    std::fs::create_dir_all(&dir).unwrap();
    let calls = fixture.home().join("runtime-calls");
    let sessions = fixture.home().join("sessions");
    let running = fixture.home().join("runtime-running");
    let script = format!(
        r#"#!/bin/sh
printf '%s\n' "$*" >> '{calls}'
case "$1" in
  image)
    [ "$2" = inspect ] || exit 2
    printf '[{{"Config":{{}}}}]' ;;
  create) echo {CONTAINER} ;;
  start) : > '{running}'; echo {CONTAINER} ;;
  stop) rm -f '{running}' ;;
  inspect)
    session=$(ls -t '{sessions}' | head -1)
    status=exited
    active=false
    if [ -f '{running}' ]; then status=running; active=true; fi
    printf '[{{"Id":"{CONTAINER}","State":{{"Pid":0,"Status":"%s","Running":%s}},"Config":{{"Labels":{{"resolute.session":"%s"}}}}}}]' "$status" "$active" "$session" ;;
  logs|ps|images|rm) ;;
  *) exit 2 ;;
esac
exit 0
"#,
        calls = calls.display(),
        running = running.display(),
        sessions = sessions.display()
    );
    for runtime in ["podman", "docker"] {
        let path = dir.join(runtime);
        std::fs::write(&path, &script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (dir, calls)
}

#[test]
fn a_container_whose_main_process_cannot_be_read_is_stopped_rather_than_left_running_with_no_canary() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Orchestrate", r#"{"action":"run","image":"debian:12","command":"sleep","canary":{"expected_sec":60}}"#),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("container-pid-unread");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[[grants]]\ntool = \"Orchestrate\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let (bin, calls) = a_runtime_that_cannot_say_the_main_process(&fixture);
    let run = fixture.cli_stdin_with_path(&["run", "--answers-on-stdin", "start the service"], "y\n", &bin);
    let calls = common::reads::absent_or_try_read(&calls).expect("the fake runtime's call record is readable");
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    let result = results
        .iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all: {}", run.all()));
    let lines: Vec<_> = calls.lines().collect();
    let image = lines.iter().position(|line| *line == "image inspect -- debian:12").expect("the local image was inspected");
    let create = lines.iter().position(|line| line.starts_with("create ")).expect("the container was created");
    let start = lines.iter().position(|line| *line == format!("start -- {CONTAINER}")).expect("the container was started");
    let stop = lines.iter().position(|line| line.starts_with("stop ") && line.contains(CONTAINER)).expect("the unwatched container was stopped");
    assert!(image < create && create < start && start < stop, "runtime lifecycle: {calls}");
    assert!(!fixture.home().join("runtime-running").exists(), "the runtime still reports the container running: {calls}");
    assert!(result.to_string().contains("main process") && result.to_string().contains("could not be read") && result.to_string().contains("container was stopped"), "{result}");
    assert!(
        calls.lines().any(|line| line.starts_with("stop") && line.contains(CONTAINER)),
        "a running container whose main process could not be read was left running with no canary: {calls}\n{result}"
    );
    assert!(
        !result.to_string().contains("was not running when its canary was set"),
        "the result says a running container was not running: {result}"
    );
}
