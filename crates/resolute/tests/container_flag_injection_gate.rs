mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn grants() -> &'static str {
    "\n[[grants]]\ntool = \"Orchestrate\"\nscope = \"write:**\"\n\
     \n[[grants]]\ntool = \"Orchestrate\"\nscope = \"neutral:**\"\n\
     \n[[grants]]\ntool = \"Orchestrate\"\nscope = \"read:**\"\n"
}

fn fake_runtime(fixture: &Fixture) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture.home().join("fakebin");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("argv.log");
    let path = dir.join("docker");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n\
             case \"$1\" in\n\
             \x20 inspect) echo '[{{\"State\":{{\"Status\":\"exited\"}}}}]' ;;\n\
             \x20 image) echo '[{{\"Config\":{{\"Volumes\":null}}}}]' ;;\n\
             \x20 *) echo resolute-flag-gate-container ;;\n\
             esac\nexit 0\n",
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&path, dir.join("podman")).unwrap();
    (dir, log)
}

fn argv_log(log: &std::path::Path) -> String {
    common::reads::absent_or_read(log)
}

#[test]
fn gate_an_image_that_is_a_flag_is_refused_and_never_reaches_the_runtime() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Orchestrate",
            "{\"canary\":{\"expected_sec\":60},\"action\":\"run\",\"image\":\"--network=host\",\"command\":\"alpine\"}",
        ),
        Reply::text("I could not start that container."),
    ]);
    let fixture = Fixture::new("containerflagimage");
    fixture.write_config(&format!("{}{}", model_config(&provider), grants()));
    let (bin, log) = fake_runtime(&fixture);

    let run = fixture.cli_with_path(&["run", "start a container"], Some(&bin));
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let call = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all: {events:#?}"));

    assert_eq!(
        call["payload"]["success"],
        serde_json::Value::Bool(false),
        "an image that is a runtime flag was accepted: {call}"
    );
    let error = call["payload"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("`image`"),
        "the refusal does not name the field that was wrong, so the agent cannot \
         correct it: {call}"
    );
    assert!(
        error.contains("may not begin with"),
        "the call was refused for some other reason than the flag: {call}"
    );

    let seen = argv_log(&log);
    assert!(
        !seen.contains("--network=host"),
        "the runtime was handed the agent's flag: {seen:?}"
    );
}

#[test]
fn gate_a_container_id_that_is_a_flag_is_refused_on_exec() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Orchestrate",
            "{\"action\":\"exec\",\"container_id\":\"--privileged\",\"command\":\"id\"}",
        ),
        Reply::text("I could not run that."),
    ]);
    let fixture = Fixture::new("containerflagid");
    fixture.write_config(&format!("{}{}", model_config(&provider), grants()));
    let (bin, log) = fake_runtime(&fixture);

    let run = fixture.cli_with_path(&["run", "run a command in the container"], Some(&bin));
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let call = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all: {events:#?}"));

    assert_eq!(
        call["payload"]["success"],
        serde_json::Value::Bool(false),
        "a container id that is a runtime flag was accepted: {call}"
    );
    let error = call["payload"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("`container_id`") && error.contains("may not begin with"),
        "the refusal does not name the field that was wrong: {call}"
    );
    let seen = argv_log(&log);
    assert!(
        !seen.contains("--privileged"),
        "the runtime was handed the agent's flag: {seen:?}"
    );
}

#[test]
fn control_an_ordinary_image_runs_and_its_argv_carries_the_separator() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Orchestrate",
            "{\"canary\":{\"expected_sec\":60},\"action\":\"run\",\"image\":\"alpine:3\",\"command\":\"true\"}",
        ),
        Reply::text("The container is running."),
    ]);
    let fixture = Fixture::new("containerflagcontrol");
    fixture.write_config(&format!("{}{}", model_config(&provider), grants()));
    let (bin, log) = fake_runtime(&fixture);

    let run = fixture.cli_with_path(&["run", "start a container"], Some(&bin));
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let call = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Orchestrate")
        .unwrap_or_else(|| panic!("no Orchestrate tool_result at all: {events:#?}"));

    assert_eq!(
        call["payload"]["success"],
        serde_json::Value::Bool(true),
        "an ordinary image was refused: {call}"
    );
    assert_eq!(
        call["payload"]["result"]["container_id"], "resolute-flag-gate-container",
        "`run: {{container_id, status}}` is the declared shape and it did not survive: {call}"
    );

    let seen = argv_log(&log);
    assert!(
        seen.lines().any(|line| line.starts_with("create ") && line.ends_with(" -- alpine:3 true")),
        "the separator is not between the runtime's own options and the image, so a \
         value can still be reparsed as an option: {seen:?}"
    );
}

#[test]
fn a_run_command_that_is_a_shell_line_is_refused_before_the_runtime_creates_anything() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Orchestrate", "{\"canary\":{\"expected_sec\":60},\"action\":\"run\",\"image\":\"debian:12\",\"command\":\"sleep 60\"}"),
        Reply::tool("Orchestrate", "{\"canary\":{\"expected_sec\":60},\"action\":\"run\",\"image\":\"debian:12\",\"command\":\"sleep\"}"),
        Reply::text("One was refused and one started."),
    ]);
    let fixture = Fixture::new("containerrunline");
    fixture.write_config(&format!("{}{}", model_config(&provider), grants()));
    let (bin, log) = fake_runtime(&fixture);

    let run = fixture.cli_with_path(&["run", "start two containers"], Some(&bin));
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let results: Vec<serde_json::Value> = events_of(&events, "tool_result")
        .into_iter()
        .filter(|e| e["payload"]["tool"] == "Orchestrate")
        .cloned()
        .collect();
    assert_eq!(results.len(), 2, "{events:#?}");
    let refused = &results[0];
    assert_eq!(refused["payload"]["success"], serde_json::Value::Bool(false), "a shell line was handed to `run`: {refused}");
    let error = refused["payload"]["error"].as_str().unwrap_or_default();
    assert!(error.contains("`sleep 60`") && error.contains("`exec`") && error.contains("Nothing was started"), "{refused}");

    let seen = argv_log(&log);
    let runs: Vec<&str> = seen.lines().filter(|line| line.starts_with("create ")).collect();
    assert!(!seen.contains("sleep 60"), "the runtime was handed the shell line, so a container was created for a call that fails: {seen:?}");
    assert_eq!(runs.len(), 1, "the control failed: a one-word command did not reach the runtime: {seen:?}");
    assert!(runs[0].ends_with("-- debian:12 sleep"), "{seen:?}");
}

#[test]
fn the_model_is_told_what_command_means_for_each_action() {
    let offered = resolute::tools::surface::native_in(std::path::Path::new("/"));
    let orchestrate = offered
        .iter()
        .find(|tool| tool["function"]["name"] == "Orchestrate")
        .expect("Orchestrate is offered");
    let said = orchestrate["function"]["parameters"]["properties"]["command"]["description"]
        .as_str()
        .unwrap_or_default();
    assert!(said.contains("For `run`") && said.contains("For `exec`") && said.contains("sh -c"), "the model is not told how `command` is read: {orchestrate}");
}
