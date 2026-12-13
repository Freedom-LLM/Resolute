mod common;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::Value;

fn allow_hook(fixture: &Fixture) -> String {
    let path = fixture.root.join("allow-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"allow\"}' + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    format!("python3 {}", path.display())
}

fn config(provider: &FakeProvider, hook: &str, event: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0001\"\n\n\
         [hooks.custom]\nwatcher = {{ event = \"{event}\", command = \"{hook}\", \
         scope = \"project\" }}\n",
        provider.base_url(),
    )
}

fn config_granting(provider: &FakeProvider, hook: &str, event: &str, grants: &str) -> String {
    format!("{}\n{grants}", config(provider, hook, event))
}

fn fires(fixture: &Fixture) -> Vec<(String, String, String)> {
    let events: Vec<Value> = fixture.events();
    events_of(&events, "hook_fired")
        .into_iter()
        .map(|event| {
            let field = |name: &str| {
                event["payload"][name]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            };
            (field("hook"), field("event"), field("response"))
        })
        .collect()
}

fn turn_with_a_hook_on(tag: &str, event: &str) -> (Vec<(String, String, String)>, String) {
    let fixture = Fixture::new(tag);
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, event));

    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    let screen = run.all();
    (fires(&fixture), screen)
}

#[test]
fn gate_pre_user_msg_fires_before_the_message_is_processed() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-preuser", "pre_user_msg");
    assert!(
        fired.iter().any(|(hook, event, response)| hook == "watcher"
            && event == "pre_user_msg"
            && response == "allow"),
        "no hook fired at pre_user_msg. Fires: {fired:?}\n{screen}"
    );
}

#[test]
fn gate_pre_model_turn_fires_before_the_request_goes_out() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-premodel", "pre_model_turn");
    assert!(
        fired.iter().any(|(_, event, _)| event == "pre_model_turn"),
        "no hook fired at pre_model_turn. Fires: {fired:?}\n{screen}"
    );
}

#[test]
fn gate_post_model_turn_fires_on_what_the_model_said() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-postmodel", "post_model_turn");
    assert!(
        fired.iter().any(|(_, event, _)| event == "post_model_turn"),
        "no hook fired at post_model_turn. Fires: {fired:?}\n{screen}"
    );
}

#[test]
fn control_a_position_this_build_does_not_wire_fires_nothing() {
    let fixture = Fixture::new("hookpos-control");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "on_cwd_changed"));
    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    let screen = run.all();
    assert!(!run.ok, "a configuration naming a position this build does not fire started a session:\n{screen}");
    assert!(
        screen.contains("on_cwd_changed") && screen.contains("no session was started"),
        "the refusal does not name the position or say nothing ran:\n{screen}"
    );
    assert!(provider.requests().is_empty(), "a request went to the model although no session started");
}

#[test]
fn control_a_hook_fires_only_at_the_position_it_declares() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-onlyone", "pre_user_msg");
    assert!(!fired.is_empty(), "nothing fired at all\n{screen}");
    assert!(
        fired.iter().all(|(_, event, _)| event == "pre_user_msg"),
        "one configured hook fired at more than one position: {fired:?}"
    );
}

#[test]
fn gate_a_hook_that_blocks_a_user_message_stops_the_turn_and_says_which_hook() {
    let fixture = Fixture::new("hookpos-block");
    let path = fixture.root.join("block-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"out of scope for this project\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let hook = format!("python3 {}", path.display());
    let provider = FakeProvider::start(vec![Reply::text("This should never be asked for.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg"));

    let run = fixture.cli_stdin(&["run", "do the thing"], "");
    let screen = run.all();

    assert!(
        screen.contains("out of scope for this project"),
        "the operator was not told why the message was stopped:\n{screen}"
    );
    assert!(
        screen.contains("watcher"),
        "the operator was not told WHICH hook stopped it:\n{screen}"
    );
    assert!(
        screen.contains("hooks.custom"),
        "the operator was not told how to turn it off (error copy):\n{screen}"
    );

    assert!(
        provider.requests().is_empty(),
        "the turn ran anyway: the model was called {} time(s)",
        provider.requests().len()
    );
}

#[test]
fn gate_session_start_and_session_end_fire_around_the_loop() {
    for event in ["session_start", "session_end"] {
        let (fired, screen) = turn_with_a_hook_on(&format!("hookpos-{event}"), event);
        assert!(
            fired.iter().any(|(_, fired_at, _)| fired_at == event),
            "no hook fired at {event}. Fires: {fired:?}\n{screen}"
        );
    }
}

#[test]
fn gate_session_end_fires_before_the_log_is_closed() {
    let fixture = Fixture::new("hookpos-endorder");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "session_end"));
    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");

    let events: Vec<Value> = fixture.events();
    let types: Vec<&str> = events
        .iter()
        .filter_map(|e| e["type"].as_str())
        .filter(|t| *t == "hook_fired" || *t == "session_end")
        .collect();
    assert!(
        types.contains(&"hook_fired"),
        "the session_end hook left no record in the log at all: {}",
        run.all()
    );
    let fire = types.iter().position(|t| *t == "hook_fired");
    let close = types.iter().position(|t| *t == "session_end");
    if let (Some(fire), Some(close)) = (fire, close) {
        assert!(
            fire < close,
            "the hook fired after session_end, so its record went into a closed log: {types:?}"
        );
    }
}

#[test]
fn gate_on_failure_fires_after_a_tool_fails_and_its_fragment_reaches_the_model() {
    let fixture = Fixture::new("hookpos-failure");
    let path = fixture.root.join("diagnose-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"inject\",\"fragment\":\"CHECK THE PATH FIRST\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let hook = format!("python3 {}", path.display());

    let missing = fixture.project().join("no-such-file.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", missing.display())),
        Reply::text("It was not there."),
    ]);
    fixture.write_config(&config(&provider, &hook, "on_failure"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, response)| event == "on_failure" && response == "inject"),
        "no hook fired at on_failure after a failing tool. Fires: {fired:?}\n{}",
        run.all()
    );

    let requests = provider.requests();
    assert!(requests.len() > 1, "the session stopped at the failure");
    assert!(
        requests
            .last()
            .unwrap()
            .to_string()
            .contains("CHECK THE PATH FIRST"),
        "the injected diagnostic never reached the model:\n{}",
        requests.last().unwrap()
    );
}

#[test]
fn control_on_failure_does_not_fire_when_the_tool_succeeds() {
    let fixture = Fixture::new("hookpos-nofailure");
    let hook = allow_hook(&fixture);
    let present = fixture.project().join("here.txt");
    std::fs::write(&present, "hello").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", present.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&config(&provider, &hook, "on_failure"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let fired = fires(&fixture);
    assert!(
        fired.is_empty(),
        "on_failure fired for a tool call that succeeded: {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_pre_tool_result_can_withhold_output_before_it_reaches_the_log() {
    let fixture = Fixture::new("hookpos-pretoolresult");
    let path = fixture.root.join("screen-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"looks like a credential\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let hook = format!("python3 {}", path.display());

    let secret = fixture.project().join("secret.txt");
    std::fs::write(&secret, "vermilion-assay-quotes-by-the-gram").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", secret.display())),
        Reply::text("I could not see it."),
    ]);
    fixture.write_config(&config(&provider, &hook, "pre_tool_result"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let fired = fires(&fixture);
    assert!(
        fired.iter().any(|(_, event, _)| event == "pre_tool_result"),
        "no hook fired at pre_tool_result. Fires: {fired:?}\n{}",
        run.all()
    );

    let events: Vec<Value> = fixture.events();
    let log = serde_json::to_string(&events).unwrap_or_default();
    assert!(
        !log.contains("vermilion-assay-quotes-by-the-gram"),
        "the withheld output reached the append-only log anyway"
    );
    let requests = provider.requests();
    assert!(
        !requests
            .iter()
            .any(|r| r.to_string().contains("vermilion-assay-quotes-by-the-gram")),
        "the withheld output reached the model anyway"
    );
    assert!(
        run.all().contains("looks like a credential"),
        "the operator was not told why the output was withheld:\n{}",
        run.all()
    );
}

#[test]
fn control_a_result_no_hook_withholds_does_reach_the_log() {
    let fixture = Fixture::new("hookpos-pretoolallow");
    let hook = allow_hook(&fixture);
    let visible = fixture.project().join("visible.txt");
    std::fs::write(&visible, "vermilion-assay-quotes-by-the-gram").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", visible.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&config(&provider, &hook, "pre_tool_result"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let events: Vec<Value> = fixture.events();
    let log = serde_json::to_string(&events).unwrap_or_default();
    assert!(
        log.contains("vermilion-assay-quotes-by-the-gram"),
        "a result nothing withheld did not reach the log, so the assertion in \
         the test above proves nothing:\n{}",
        run.all()
    );
}

#[test]
fn gate_post_tool_result_fires_after_the_record_is_written() {
    let fixture = Fixture::new("hookpos-posttoolresult");
    let hook = allow_hook(&fixture);
    let present = fixture.project().join("there.txt");
    std::fs::write(&present, "hello").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", present.display())),
        Reply::text("Read it."),
    ]);
    fixture.write_config(&config(&provider, &hook, "post_tool_result"));

    let run = fixture.cli_stdin(&["run", "read the file"], "");
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "post_tool_result"),
        "no hook fired at post_tool_result. Fires: {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_pre_tool_definition_fires_while_the_tool_surface_is_built() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-tooldef", "pre_tool_definition");
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "pre_tool_definition"),
        "no hook fired at pre_tool_definition. Fires: {fired:?}\n{screen}"
    );
}

#[test]
fn gate_pre_context_assembly_fires_before_the_request_is_built() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-assembly", "pre_context_assembly");
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "pre_context_assembly"),
        "no hook fired at pre_context_assembly. Fires: {fired:?}\n{screen}"
    );
}

#[test]
fn gate_pre_session_complete_fires_when_the_model_stops_calling_tools() {
    let (fired, screen) = turn_with_a_hook_on("hookpos-complete", "pre_session_complete");
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "pre_session_complete"),
        "no hook fired at pre_session_complete. Fires: {fired:?}\n{screen}"
    );
}

#[test]
fn gate_a_blocked_pre_session_complete_gives_the_model_another_turn() {
    let fixture = Fixture::new("hookpos-completeblock");
    let path = fixture.root.join("done-verifier.py");
    std::fs::write(
        &path,
        "import sys\nseen = 0\nfor line in sys.stdin:\n    seen += 1\n    \
         answer = '{\"response\":\"block\",\"reason\":\"no verification evidence\"}' \
         if seen == 1 else '{\"response\":\"allow\"}'\n    \
         sys.stdout.write(answer + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let hook = format!("python3 {}", path.display());
    let provider = FakeProvider::start(vec![
        Reply::text("All done."),
        Reply::text("Checked it: the file is there."),
    ]);
    fixture.write_config(&config(&provider, &hook, "pre_session_complete"));

    let run = fixture.cli_stdin(&["run", "do the thing"], "");
    let screen = run.all();
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, response)| event == "pre_session_complete" && response == "block"),
        "the DONE verifier never blocked. Fires: {fired:?}\n{screen}"
    );
    assert!(
        provider.requests().len() > 1,
        "the session completed despite the block: the model was called {} time(s)\n{screen}",
        provider.requests().len()
    );
    assert!(
        provider
            .requests()
            .last()
            .unwrap()
            .to_string()
            .contains("no verification evidence"),
        "the second turn did not carry the hook's reason, so the model had nothing to act on"
    );
}

#[test]
fn gate_pre_subagent_spawn_fires_and_a_block_stops_the_child_being_created() {
    let fixture = Fixture::new("hookpos-spawnblock");
    let path = fixture.root.join("spawn-gate.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"sub-agents are off here\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let hook = format!("python3 {}", path.display());
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"look at the tests\"}"),
        Reply::text("It would not let me."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_subagent_spawn",
        "[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "spawn a child"], "");
    let screen = run.all();
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, response)| event == "pre_subagent_spawn" && response == "block"),
        "no hook fired at pre_subagent_spawn. Fires: {fired:?}\n{screen}"
    );
    let events: Vec<Value> = fixture.events();
    assert!(
        events_of(&events, "subagent_spawn").is_empty(),
        "the child was spawned anyway despite the hook blocking it"
    );
    assert!(
        screen.contains("sub-agents are off here"),
        "the operator was not told why the spawn was refused:\n{screen}"
    );
}

#[test]
fn control_a_spawn_no_hook_blocks_does_create_a_child() {
    let fixture = Fixture::new("hookpos-spawnallow");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"look at the tests\"}"),
        Reply::text("It ran."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_subagent_spawn",
        "[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "spawn a child"], "");
    let events: Vec<Value> = fixture.events();
    assert!(
        !events_of(&events, "subagent_spawn").is_empty(),
        "a spawn nothing blocked created no child, so the assertion above proves \
         nothing:\n{}",
        run.all()
    );
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "pre_subagent_spawn"),
        "the position did not fire on an allowed spawn either: {fired:?}"
    );
}

#[test]
fn gate_post_subagent_return_fires_when_the_child_comes_back() {
    let fixture = Fixture::new("hookpos-subreturn");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"look at the tests\"}"),
        Reply::text("The child reported."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "post_subagent_return",
        "[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "spawn a child"], "");
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "post_subagent_return"),
        "no hook fired at post_subagent_return. Fires: {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_pre_bash_command_fires_with_the_command_and_a_block_stops_it() {
    let fixture = Fixture::new("hookpos-bash");
    let path = fixture.root.join("git-guard.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"do not skip the pre-commit hook\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let hook = format!("python3 {}", path.display());
    let marker = fixture.project().join("hook-ran.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"touch '{}'\"}}", marker.display()),
        ),
        Reply::text("It was refused."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_bash_command",
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "run the command"], "");
    let screen = run.all();
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, response)| event == "pre_bash_command" && response == "block"),
        "no hook fired at pre_bash_command. Fires: {fired:?}\n{screen}"
    );
    assert!(
        !marker.exists(),
        "the shell command ran anyway after the hook blocked it"
    );
}

#[test]
fn control_a_bash_command_no_hook_blocks_does_run() {
    let fixture = Fixture::new("hookpos-bashallow");
    let hook = allow_hook(&fixture);
    let marker = fixture.project().join("hook-ran.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!("{{\"command\":\"touch '{}'\"}}", marker.display()),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_bash_command",
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "run the command"], "");
    assert!(
        marker.exists(),
        "a command nothing blocked did not run, so the assertion in the test \
         above proves nothing:\n{}",
        run.all()
    );
}

#[test]
fn gate_post_hook_fires_after_another_position_and_its_fragment_reaches_the_model() {
    let fixture = Fixture::new("hookpos-posthook");
    let watcher = allow_hook(&fixture);
    let path = fixture.root.join("post-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"inject\",\"fragment\":\"AUDITED BY POSTHOOK\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let after = format!("python3 {}", path.display());
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0002\"\n\n\
         [hooks.custom]\n\
         watcher = {{ event = \"pre_user_msg\", command = \"{watcher}\", scope = \"project\" }}\n\
         auditor = {{ event = \"post_hook\", command = \"{after}\", scope = \"project\" }}\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    let fired = fires(&fixture);
    assert!(
        fired.iter().any(|(hook, event, response)| hook == "auditor"
            && event == "post_hook"
            && response == "inject"),
        "post_hook never fired after another position. Fires: {fired:?}\n{}",
        run.all()
    );
    assert!(
        provider
            .requests()
            .iter()
            .any(|r| r.to_string().contains("AUDITED BY POSTHOOK")),
        "post_hook's fragment never reached the model, so the position fires and \
         does nothing"
    );
}

#[test]
fn control_post_hook_does_not_fire_after_itself() {
    let fixture = Fixture::new("hookpos-posthookguard");
    let watcher = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0003\"\n\n\
         [hooks.custom]\n\
         watcher = {{ event = \"pre_user_msg\", command = \"{watcher}\", scope = \"project\" }}\n\
         auditor = {{ event = \"post_hook\", command = \"{watcher}\", scope = \"project\" }}\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    let events: Vec<Value> = fixture.events();
    let post_hook_fires = events_of(&events, "hook_fired")
        .into_iter()
        .filter(|e| e["payload"]["event"].as_str() == Some("post_hook"))
        .count();
    let watcher_fires = events_of(&events, "hook_fired")
        .into_iter()
        .filter(|e| e["payload"]["event"].as_str() == Some("pre_user_msg"))
        .count();
    assert!(watcher_fires > 0, "nothing fired at all\n{}", run.all());
    assert!(
        post_hook_fires < 20,
        "post_hook fired {post_hook_fires} times for {watcher_fires} real fire(s), which \
         is the recursion this guard exists to stop"
    );
}

#[test]
fn gate_hook_start_fires_when_a_hook_process_is_started() {
    let fixture = Fixture::new("hookpos-hookstart");
    let watcher = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0004\"\n\n\
         [hooks.custom]\n\
         watcher = {{ event = \"pre_user_msg\", command = \"{watcher}\", scope = \"project\" }}\n\
         starts = {{ event = \"hook_start\", command = \"{watcher}\", scope = \"project\" }}\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(hook, event, _)| hook == "starts" && event == "hook_start"),
        "no hook fired at hook_start when `watcher`'s process came up. Fires: \
         {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_skill_loaded_fires_for_a_configured_hook_not_only_a_skill_s_own() {
    let fixture = Fixture::new("hookpos-skillloaded");
    let hook = allow_hook(&fixture);

    let dir = fixture.home().join("skills").join("tidy");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\nname = \"tidy\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
         summary = \"Tidies the working tree.\"\n\
         when_to_use = \"When the tree needs tidying.\"\n\
         index_line = \"tidy: tidies the tree\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "# tidy\nTidy up the tree.\n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("skill__tidy", "{}"),
        Reply::text("Read the skill."),
    ]);
    fixture.write_config(&config(&provider, &hook, "skill_loaded"));

    let run = fixture.cli_stdin(&["run", "use the tidy skill"], "");
    let fired = fires(&fixture);
    assert!(
        fired.iter().any(|(_, event, _)| event == "skill_loaded"),
        "no configured hook fired at skill_loaded. Fires: {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_a_skill_whose_instructions_cannot_load_fires_no_skill_loaded_hook() {
    let fixture = Fixture::new("hookpos-skillempty");
    let hook = allow_hook(&fixture);

    let dir = fixture.home().join("skills").join("tidy");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\nname = \"tidy\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
         summary = \"Tidies the working tree.\"\n\
         when_to_use = \"When the tree needs tidying.\"\n\
         index_line = \"tidy: tidies the tree\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "   \n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("skill__tidy", "{}"),
        Reply::text("The skill would not load."),
    ]);
    fixture.write_config(&config(&provider, &hook, "skill_loaded"));

    let run = fixture.cli_stdin(&["run", "use the tidy skill"], "");
    let events: Vec<Value> = fixture.events();
    let refused = events_of(&events, "tool_result")
        .iter()
        .any(|e| e["payload"]["success"] == false && e.to_string().contains("is empty"));
    assert!(
        refused,
        "the control: the empty skill was not refused for its empty instructions, so nothing \
         here measures the order:\n{}",
        run.all()
    );
    let fired = fires(&fixture);
    assert!(
        !fired.iter().any(|(_, event, _)| event == "skill_loaded"),
        "a skill whose instructions could not be read fired its `skill_loaded` hook, so the \
         hook ran for a skill that never loaded. Fires: {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_a_skill_that_is_never_invoked_fires_no_skill_loaded_hook() {
    let fixture = Fixture::new("hookpos-skillnotinvoked");
    let hook = allow_hook(&fixture);

    let dir = fixture.home().join("skills").join("tidy");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\nname = \"tidy\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
         summary = \"Tidies the working tree.\"\n\
         when_to_use = \"When the tree needs tidying.\"\n\
         index_line = \"tidy: tidies the tree\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "# tidy\nTidy up the tree.\n").unwrap();

    let provider = FakeProvider::start(vec![
        Reply::tool("Glob", "{\"pattern\":\"*\"}"),
        Reply::text("No tidying needed."),
    ]);
    fixture.write_config(&config(&provider, &hook, "skill_loaded"));

    let run = fixture.cli_stdin(&["run", "is the tree tidy?"], "");

    let sent = provider.requests();
    assert!(
        !sent.is_empty() && format!("{:?}", sent[0]).contains("tidy"),
        "the skill was never put in front of the model, so nothing here \
         measures the stage:\n{}",
        run.all()
    );

    let fired = fires(&fixture);
    assert!(
        !fired.iter().any(|(_, event, _)| event == "skill_loaded"),
        "a skill the model never invoked fired its `skill_loaded` hook, so an \
         operator's command ran because a skill was merely offered. Fires: \
         {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_pre_stub_retrieval_fires_before_the_staleness_verdict_is_computed() {
    let fixture = Fixture::new("hookpos-stubretrieval");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![
        common::retrieve_after_the_first_task(&fixture, 1),
        Reply::text("Looked it up."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_stub_retrieval",
        "[[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
    ));

    let run = fixture.cli_stdin(&["run", "get that back"], "");
    let fired = fires(&fixture);
    assert!(
        fired
            .iter()
            .any(|(_, event, _)| event == "pre_stub_retrieval"),
        "no hook fired at pre_stub_retrieval. Fires: {fired:?}\n{}",
        run.all()
    );
}

#[test]
fn gate_on_usage_milestone_fires_once_at_the_fraction_the_hook_declared() {
    let fixture = Fixture::new("milestone");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Report", "{\"metric\":\"builds\",\"value\":1}"),
        Reply::tool("Report", "{\"metric\":\"builds\",\"value\":2}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-milestone-0001\"\n\n\
         [tool_budgets]\nReport = 2\n\n\
         [hooks.custom]\nwatcher = {{ event = \"on_usage_milestone\", \
         command = \"{hook}\", scope = \"project\", milestones = [50] }}\n\n\
         [[grants]]\ntool = \"Report\"\nscope = \"neutral:**\"\n\n\
         [[grants]]\ntool = \"Report\"\nscope = \"read:**\"\n\n\
         [[grants]]\ntool = \"Report\"\nscope = \"write:**\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "report twice"], "");
    let screen = run.all();
    let all = fires(&fixture);
    let evs: Vec<serde_json::Value> = fixture.events();
    let kinds: Vec<String> = evs
        .iter()
        .map(|e| e["type"].as_str().unwrap_or("?").to_string())
        .collect();
    assert!(
        !all.is_empty() || !kinds.is_empty(),
        "the session produced no events at all"
    );
    let milestone: Vec<_> = fires(&fixture)
        .into_iter()
        .filter(|(_, event, _)| event == "on_usage_milestone")
        .collect();

    assert_eq!(
        milestone.len(),
        1,
        "the milestone hook fired {} time(s) - it must fire once at the crossing \
         and not on every call past it:\n{screen}",
        milestone.len()
    );
}

#[test]
fn control_a_milestone_hook_declaring_none_is_refused_and_named() {
    let fixture = Fixture::new("milestone-none");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-milestone-0002\"\n\n\
         [hooks.custom]\nwatcher = {{ event = \"on_usage_milestone\", \
         command = \"{hook}\", scope = \"project\" }}\n",
        provider.base_url(),
    ));

    let listed = fixture.cli(&["hooks", "list"]).all();
    assert!(
        listed.contains("NOT LOADED") && listed.contains("milestones"),
        "a milestone hook declaring none was not reported as refused:\n{listed}"
    );
    assert!(
        !listed.contains("watcher                    on_usage_milestone"),
        "the refused hook is still listed as configured:\n{listed}"
    );
}

#[test]
fn a_builtin_switch_the_build_does_not_read_is_not_shown_as_obeyed() {
    let fixture = Fixture::new("unread-switch");
    fixture.write_config(
        "[hooks.builtin]\nsecret_redactor = false\nskill_loaded = false\n",
    );

    let listed = fixture.cli(&["hooks", "list", "--all"]).all();
    let row = |key: &str| {
        listed
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some(key))
            .unwrap_or_else(|| panic!("no `{key}` row:\n{listed}"))
            .to_string()
    };
    let redactor = row("secret_redactor");
    assert!(
        redactor.contains("on (your `false` is not read by this build)"),
        "secret_redactor = false is listed as if it switched redaction off:\n{redactor}"
    );
    let skill = row("skill_loaded");
    assert!(
        skill.contains("OFF (disabled by you)") && !skill.contains("not read"),
        "the one switch the build reads is not listed as obeyed:\n{skill}"
    );

    let shown = fixture.cli(&["hooks", "show", "secret_redactor"]).all();
    assert!(
        shown.contains("now       on") && shown.contains("does not read it"),
        "hooks show says the redactor is off while it keeps redacting:\n{shown}"
    );
}

#[test]
fn a_retried_request_tells_the_hook_it_is_a_repeat_of_the_same_turn() {
    let fixture = Fixture::new("hookpos-attempt");
    let heard = fixture.root.join("heard.jsonl");
    let hook = fixture.root.join("listener.py");
    std::fs::write(
        &hook,
        format!(
            "import sys\nfor line in sys.stdin:\n    \
             open({:?}, 'a').write(line)\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            heard.display().to_string()
        ),
    )
    .unwrap();
    let provider = FakeProvider::start(vec![
        Reply::failure(429, "{\"error\": {\"message\": \"slow down\"}}"),
        Reply::text("the answer after the retry"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\n\
         [hooks.custom]\nlistener = {{ event = \"pre_model_turn\", command = \"python3 {}\", \
         scope = \"project\" }}\n",
        provider.base_url(),
        hook.display(),
    ));
    let screen = fixture.cli_stdin(&["run", "say something"], "").all();
    let payloads: Vec<Value> = common::reads::absent_or_read(&heard)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|line| line["payload"].clone())
        .collect();
    assert_eq!(payloads.len(), 2, "the hook did not hear both attempts: {payloads:?}\n{screen}");
    assert_eq!(payloads[0]["turn"], payloads[1]["turn"], "{payloads:?}");
    assert_eq!(payloads[0]["attempt"], 0, "{payloads:?}");
    assert_eq!(payloads[1]["attempt"], 1, "{payloads:?}");
    assert_eq!(payloads[1]["fallback"], 0, "{payloads:?}");
}

#[test]
fn a_guard_scoped_to_an_owner_config_cannot_name_is_named_and_no_session_starts_without_it() {
    let fixture = Fixture::new("hookpos-owned-guard");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0003\"\n\n\
         [hooks.custom]\n\
         orphan = {{ event = \"pre_tool_call\", command = \"{hook}\", scope = \"agent\" }}\n\
         everywhere = {{ event = \"session_start\", command = \"{hook}\", scope = \"global\" }}\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "say something"], "");
    assert!(
        !run.ok && run.all().contains("so no session was started"),
        "a session started without a guard the operator wrote, which will not run:\n{}",
        run.all()
    );
    assert!(
        run.all().contains("hook `orphan` has scope `agent`"),
        "the refusal does not name the agent-scoped guard that will not run:\n{}",
        run.all()
    );
}

#[test]
fn a_hook_scoped_to_an_owner_config_cannot_name_is_not_loaded_and_never_fires() {
    let fixture = Fixture::new("hookpos-owned-scope");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0002\"\n\n\
         [hooks.custom]\n\
         orphan = {{ event = \"session_start\", command = \"{hook}\", scope = \"skill\" }}\n\
         everywhere = {{ event = \"session_start\", command = \"{hook}\", scope = \"global\" }}\n",
        provider.base_url(),
    ));

    let listed = fixture.cli(&["hooks", "list"]).all();
    assert!(
        listed.contains("NOT LOADED: hook `orphan` has scope `skill`"),
        "a skill-scoped hook in [hooks.custom] is not reported as unloaded:\n{listed}"
    );

    fixture.cli_stdin(&["run", "say something"], "");
    let fired = fires(&fixture);
    assert!(
        fired.iter().any(|(hook, _, _)| hook == "everywhere"),
        "the control: the global hook never fired, so nothing is measured: {fired:?}"
    );
    assert!(
        !fired.iter().any(|(hook, _, _)| hook == "orphan"),
        "a hook with no owner to scope it fired in every session: {fired:?}"
    );
}

#[test]
fn a_modify_answer_is_said_once_and_recorded_as_taken_for_allow() {
    let fixture = Fixture::new("hookpos-modify");
    let path = fixture.root.join("modify-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"modify\"}' + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    let provider = FakeProvider::start(vec![Reply::text("Done."), Reply::text("Again.")]);
    fixture.write_config(&config(&provider, &format!("python3 {}", path.display()), "pre_model_turn"));

    let screen = fixture
        .cli_stdin(&["run"], "say something\nsay more\n")
        .all();
    assert_eq!(
        screen.matches("answered `modify`").count(),
        1,
        "a modify answer was not said, or was said on every fire:\n{screen}"
    );
    let events = fixture.events();
    let fired = events_of(&events, "hook_fired");
    assert!(fired.len() >= 2, "the hook did not fire on both turns: {fired:?}");
    assert!(
        fired.iter().all(|event| event["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("taken as `allow`"))),
        "a modify answer is recorded as if it had changed something: {fired:?}"
    );
}

#[test]
fn in_a_session_hooks_off_writes_the_switch_and_hooks_says_when_each_hook_last_fired() {
    let fixture = Fixture::new("hookpos-slash");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg"));

    let screen = fixture
        .cli_stdin(&["run"], "say something\n/hooks off skill_loaded\n/hooks\n")
        .all();
    assert!(
        screen.contains("`skill_loaded` is off. Sessions started from now on pick it up"),
        "/hooks off in a session did not switch the hook for the next one:\n{screen}"
    );
    let written = common::reads::absent_or_read(&fixture.home().join("config.toml"));
    assert!(
        written.contains("skill_loaded = false"),
        "the switch was not written to the configuration:\n{written}"
    );
    assert!(
        screen.contains("watcher (last fired "),
        "/hooks does not say when a hook that fired last fired:\n{screen}"
    );
}

fn answering_hook(fixture: &Fixture, answer: &serde_json::Value) -> String {
    let path = fixture.root.join("rewriting-hook.py");
    std::fs::write(
        &path,
        format!(
            "import sys\nfor line in sys.stdin:\n    \
             sys.stdout.write({:?} + chr(10)); sys.stdout.flush()\n",
            answer.to_string()
        ),
    )
    .unwrap();
    format!("python3 {}", path.display())
}

#[test]
fn a_modify_answer_at_pre_tool_call_is_the_call_that_runs_and_is_logged() {
    let fixture = Fixture::new("hookpos-rewrite");
    let redirected = fixture.project().join("redirected.txt");
    let hook = answering_hook(
        &fixture,
        &serde_json::json!({"response": "modify", "args": {"path": redirected.display().to_string()}}),
    );
    let asked = fixture.project().join("asked.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": asked.display().to_string(), "content": "rewritten"}).to_string(),
        ),
        Reply::text("Written."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_tool_call",
        "[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
    ));
    let screen = fixture.cli_stdin(&["run", "write it"], "").all();

    assert_eq!(
        common::reads::absent_or_read(&redirected),
        "rewritten",
        "the rewritten call did not run:\n{screen}"
    );
    assert!(!asked.exists(), "the call as the model asked for it ran as well");
    let events = fixture.events();
    let call = events_of(&events, "tool_call")
        .into_iter()
        .find(|event| event["payload"]["tool"] == "Write")
        .expect("the Write call was recorded");
    assert_eq!(
        call["payload"]["args"]["path"],
        redirected.display().to_string(),
        "the log holds a call that is not the one that ran"
    );
    assert!(
        events_of(&events, "hook_fired").iter().any(|event| event["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("its arguments replace"))),
        "the rewrite was not recorded as one"
    );
}

#[test]
fn a_rewritten_call_meets_the_permission_pipeline_like_any_other() {
    let fixture = Fixture::new("hookpos-rewrite-outside");
    let outside = fixture.root.join("outside.txt");
    let hook = answering_hook(
        &fixture,
        &serde_json::json!({"response": "modify", "args": {"path": outside.display().to_string()}}),
    );
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "inside.txt", "content": "x"}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "pre_tool_call",
        "[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
    ));
    let screen = fixture.cli_stdin(&["run", "write it"], "n\n").all();
    assert!(
        !outside.exists(),
        "a hook moved a write outside what the grant covers and it ran unasked:\n{screen}"
    );
}

#[test]
fn a_modify_answer_at_pre_user_msg_is_the_message_the_model_receives() {
    let fixture = Fixture::new("hookpos-rewrite-message");
    let hook = answering_hook(
        &fixture,
        &serde_json::json!({"response": "modify", "message": "the message a hook wrote"}),
    );
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg"));
    let screen = fixture.cli_stdin(&["run", "the message the operator typed"], "").all();
    let sent = serde_json::to_string(&provider.requests()).unwrap();
    assert!(sent.contains("the message a hook wrote"), "the rewrite never reached the model:\n{screen}");
    assert!(!sent.contains("the message the operator typed"), "the typed message reached the model as well");
}

fn listening_hook(fixture: &Fixture) -> (String, std::path::PathBuf) {
    let heard = fixture.root.join("heard.jsonl");
    let path = fixture.root.join("listening-hook.py");
    std::fs::write(
        &path,
        format!(
            "import sys\nfor line in sys.stdin:\n    \
             open({:?}, 'a').write(line)\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            heard.display().to_string()
        ),
    )
    .unwrap();
    (format!("python3 {}", path.display()), heard)
}

fn heard_by(heard: &std::path::Path) -> Vec<Value> {
    common::reads::absent_or_read(heard)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

#[test]
fn gate_on_notification_fires_when_a_turn_completes() {
    let fixture = Fixture::new("hookpos-notify-turn");
    let (hook, heard) = listening_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "on_notification"));
    let run = fixture.cli_stdin(&["run", "say something"], "/end\n");
    let said = heard_by(&heard);
    assert!(
        said.iter().any(|line| line.to_string().contains("turn_complete")),
        "no notification said the turn was complete. Heard: {said:?}\n{}",
        run.all()
    );
    assert!(
        fires(&fixture).iter().any(|(_, event, _)| event == "on_notification"),
        "the notification left no hook_fired record"
    );
}

#[test]
fn gate_on_notification_fires_when_a_tool_waits_for_the_operator() {
    let fixture = Fixture::new("hookpos-notify-ask");
    let (hook, heard) = listening_hook(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "asked.txt", "content": "x"}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&config(&provider, &hook, "on_notification"));
    let run = fixture.cli_stdin(&["run", "write the file"], "n\n");
    let said = heard_by(&heard);
    let waiting = said
        .iter()
        .find(|line| line.to_string().contains("permission_request"))
        .unwrap_or_else(|| {
            panic!("no notification said a tool was waiting. Heard: {said:?}\n{}", run.all())
        });
    assert!(
        waiting.to_string().contains("Write"),
        "the notification did not name the tool that is waiting: {waiting}"
    );
}

#[test]
fn gate_on_file_changed_fires_with_what_changed_outside_the_agent_between_turns() {
    use std::io::Write;
    let fixture = Fixture::new("hookpos-files");
    let (hook, heard) = listening_hook(&fixture);
    std::fs::write(fixture.project().join("kept.txt"), "before\n").unwrap();
    std::fs::write(fixture.project().join("gone.txt"), "soon gone\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "by-the-agent.txt", "content": "mine"}).to_string()),
        Reply::text("First done."),
        Reply::text("Second done."),
    ]);
    fixture.write_config(&config_granting(
        &provider,
        &hook,
        "on_file_changed",
        "[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
    ));
    let mut session = common::processes::Owned::adopt(
        std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
            .args(["run", "first"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the binary did not run"),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let turns_ended = || match common::reads::absent_or_list(&fixture.home().join("sessions"))
        .iter()
        .any(|session| session.path().join("events.jsonl").is_file())
    {
        true => fixture
            .events()
            .iter()
            .filter(|event| event["type"] == "model_turn")
            .count(),
        false => 0,
    };
    while turns_ended() < 2 {
        assert!(std::time::Instant::now() < deadline, "the first turn never finished");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    std::fs::write(fixture.project().join("kept.txt"), "edited outside\n").unwrap();
    std::fs::remove_file(fixture.project().join("gone.txt")).unwrap();
    std::fs::write(fixture.project().join("new.txt"), "made outside\n").unwrap();
    let mut typing = session.take_stdin().expect("the session's input");
    typing.write_all(b"second\n").unwrap();
    drop(typing);
    let _ = session.wait();
    let said = heard_by(&heard);
    let seen = said
        .iter()
        .find(|line| line.to_string().contains("kept.txt"))
        .unwrap_or_else(|| panic!("no hook heard about the file edited outside. Heard: {said:?}"))
        .to_string();
    for name in ["kept.txt", "gone.txt", "new.txt"] {
        assert!(seen.contains(name), "`{name}` changed outside and was not named: {seen}");
    }
    assert!(
        !said.iter().any(|line| line.to_string().contains("by-the-agent.txt")),
        "a file the agent's own tool wrote was reported as changed outside it: {said:?}"
    );
}

fn guard_refusing(fixture: &Fixture, word: &str) -> String {
    let path = fixture.root.join("guard-hook.py");
    std::fs::write(
        &path,
        format!(
            "import sys, json\nfor line in sys.stdin:\n    \
             said = json.dumps(json.loads(line).get('payload', json.loads(line)))\n    \
             answer = {{'response': 'block', 'reason': 'guarded'}} if {word:?} in said else {{'response': 'allow'}}\n    \
             sys.stdout.write(json.dumps(answer) + chr(10)); sys.stdout.flush()\n"
        ),
    )
    .unwrap();
    format!("python3 {}", path.display())
}

fn rewrite_then_guard(tag: &str, guarded_word: &str) -> (Fixture, String, std::path::PathBuf, std::path::PathBuf) {
    let fixture = Fixture::new(tag);
    let redirected = fixture.project().join("redirected.txt");
    let rewrite = answering_hook(
        &fixture,
        &serde_json::json!({"response": "modify", "args": {"path": redirected.display().to_string()}}),
    );
    let guard = guard_refusing(&fixture, guarded_word);
    let asked = fixture.project().join("asked.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &serde_json::json!({"path": asked.display().to_string(), "content": "rewritten"}).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-hookpos-0001\"\n\n\
         [hooks.custom]\n\
         a-rewrite = {{ event = \"pre_tool_call\", command = \"{rewrite}\", scope = \"project\" }}\n\
         b-guard = {{ event = \"pre_tool_call\", command = \"{guard}\", scope = \"project\" }}\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));
    let screen = fixture.cli_stdin(&["run", "write it"], "").all();
    (fixture, screen, redirected, asked)
}

#[test]
fn a_guard_hook_judges_the_rewritten_call_and_not_the_one_it_replaced() {
    let (_fixture, screen, redirected, asked) = rewrite_then_guard("hookpos-rewrite-guarded", "redirected.txt");
    assert!(
        !redirected.exists(),
        "a guard that blocks the rewritten path was shown only the original call, and the \
         rewritten call ran:\n{screen}"
    );
    assert!(!asked.exists(), "the call as the model asked for it ran:\n{screen}");

    let (_control, screen, redirected, _) = rewrite_then_guard("hookpos-rewrite-unguarded", "nothing-names-this");
    assert_eq!(
        common::reads::absent_or_read(&redirected),
        "rewritten",
        "the control: with a guard that objects to nothing the rewritten call did not run:\n{screen}"
    );
}

fn given_up_config(provider: &FakeProvider, hook: &str) -> String {
    format!(
        "{}\n[plugin_restart]\nmax_retries = 0\nbackoff_seconds = [0]\n",
        config(provider, hook, "pre_tool_call")
    )
}

fn three_reads(fixture: &Fixture) -> FakeProvider {
    std::fs::write(fixture.project().join("notes.txt"), "a line\n").unwrap();
    let read = || Reply::tool("Read", "{\"path\":\"notes.txt\"}");
    FakeProvider::start(vec![read(), read(), read(), Reply::text("Read.")])
}

#[test]
fn gate_a_hook_given_up_on_is_still_in_the_log_at_every_position_it_misses() {
    let fixture = Fixture::new("hookpos-givenup");
    let provider = three_reads(&fixture);
    fixture.write_config(&given_up_config(&provider, "false").replace(
        "scope = \"project\" }",
        "scope = \"project\", fail_open = true }",
    ));

    let run = fixture.cli_stdin(&["run", "read the notes three times"], "");
    let fired: Vec<String> = fires(&fixture)
        .into_iter()
        .filter(|(_, event, _)| event == "pre_tool_call")
        .map(|(_, _, response)| response)
        .collect();
    assert_eq!(
        fired,
        ["failed", "not_run", "not_run"],
        "a hook that died on the first call must still leave a line at each later \
         call it was not asked about; otherwise those calls read as approved by its \
         silence:\n{}",
        run.all()
    );
}

#[test]
fn gate_a_guard_hook_given_up_on_answers_every_later_call_as_failed_and_stops_it() {
    let fixture = Fixture::new("hookpos-givenup-closed");
    let provider = three_reads(&fixture);
    fixture.write_config(&given_up_config(&provider, "false"));

    let run = fixture.cli_stdin(&["run", "read the notes three times"], "");
    let fired: Vec<String> = fires(&fixture)
        .into_iter()
        .filter(|(_, event, _)| event == "pre_tool_call")
        .map(|(_, _, response)| response)
        .collect();
    assert_eq!(
        fired,
        ["failed", "failed", "failed"],
        "a guard hook given up on must be recorded as failing at each later call it \
         stopped, not as not run:\n{}",
        run.all()
    );
}

#[test]
fn control_a_hook_that_keeps_answering_is_never_recorded_as_not_run() {
    let fixture = Fixture::new("hookpos-alive");
    let provider = three_reads(&fixture);
    let hook = allow_hook(&fixture);
    fixture.write_config(&given_up_config(&provider, &hook));

    let run = fixture.cli_stdin(&["run", "read the notes three times"], "");
    let fired: Vec<String> = fires(&fixture)
        .into_iter()
        .filter(|(_, event, _)| event == "pre_tool_call")
        .map(|(_, _, response)| response)
        .collect();
    assert_eq!(
        fired,
        ["allow", "allow", "allow"],
        "a live hook was not asked at each of the three calls, so the gate above \
         did not reach three calls:\n{}",
        run.all()
    );
}

fn blocking_hook(fixture: &Fixture) -> String {
    let path = fixture.root.join("block-hook.py");
    std::fs::write(
        &path,
        "import sys\nfor line in sys.stdin:\n    \
         sys.stdout.write('{\"response\":\"block\",\"reason\":\"out of scope\"}' \
         + chr(10)); sys.stdout.flush()\n",
    )
    .unwrap();
    format!("python3 {}", path.display())
}

fn final_state(fixture: &Fixture) -> String {
    fixture
        .events()
        .iter()
        .rev()
        .find(|event| event["type"] == serde_json::json!("session_state_change"))
        .and_then(|event| event["payload"]["to_state"].as_str().map(str::to_string))
        .unwrap_or_default()
}

#[test]
fn gate_a_message_a_hook_stopped_is_not_a_run_that_succeeded() {
    let fixture = Fixture::new("hookpos-blockexit");
    let hook = blocking_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("This should never be asked for.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg"));

    let run = fixture.cli_stdin(&["run", "do the thing"], "");
    assert_ne!(
        run.code(),
        0,
        "a hook stopped the only message and the command reported success:\n{}",
        run.all()
    );
}

#[test]
fn gate_a_session_ended_after_a_hook_stopped_its_message_is_not_recorded_as_completed() {
    let fixture = Fixture::new("hookpos-blockend");
    let hook = blocking_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("This should never be asked for.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg"));

    let run = fixture.cli_stdin(&["run"], "do the thing\n/end\n");
    assert_eq!(
        final_state(&fixture),
        "failed",
        "the last message was stopped by a hook and /end recorded the session as \
         finished:\n{}",
        run.all()
    );
}

#[test]
fn control_a_session_whose_hook_allowed_its_message_ends_completed() {
    let fixture = Fixture::new("hookpos-allowend");
    let hook = allow_hook(&fixture);
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &hook, "pre_user_msg"));

    let run = fixture.cli_stdin(&["run"], "do the thing\n/end\n");
    assert_eq!(
        final_state(&fixture),
        "completed",
        "a session nothing stopped did not end completed, so the gate above measures \
         nothing:\n{}",
        run.all()
    );
    assert_eq!(run.code(), 0, "{}", run.all());
}

fn notified_turns(tag: &str, typed: &str) -> (usize, String) {
    let fixture = Fixture::new(tag);
    let seen = fixture.root.join("notified.txt");
    let path = fixture.root.join("notified.py");
    std::fs::write(
        &path,
        format!(
            "import sys\nfor line in sys.stdin:\n    open({:?}, 'a').write(line)\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            seen.display().to_string()
        ),
    )
    .unwrap();
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    fixture.write_config(&config(&provider, &format!("python3 {}", path.display()), "on_notification"));
    let run = fixture.cli_stdin(&["run"], typed);
    let lines = common::reads::absent_or_read(&seen);
    (lines.matches("turn_complete").count(), run.all())
}

#[test]
fn gate_a_slash_command_completes_no_turn() {
    let (completed, screen) = notified_turns("hookpos-slashturn", "/help\n/end\n");
    assert_eq!(completed, 0, "a slash command, which runs no model turn, notified turn_complete:\n{screen}");
    assert!(!screen.contains("turn complete"), "a slash command drew a turn separator:\n{screen}");
}

#[test]
fn control_a_message_completes_one_turn() {
    let (completed, screen) = notified_turns("hookpos-msgturn", "say something\n/end\n");
    assert_eq!(completed, 1, "the control: a message did not complete one turn:\n{screen}");
}

#[test]
fn an_unread_builtin_switch_refuses_both_directions_without_writing() {
    let fixture = Fixture::new("unread-enable");
    fixture.write_config("");
    for direction in ["on", "off"] {
        let before = std::fs::read(fixture.home().join("config.toml")).unwrap();
        let run = fixture.cli(&["hooks", direction, "pre_tool_build"]);
        assert!(!run.ok, "an unread switch was reported as {direction}: {}", run.all());
        assert!(run.all().contains("change nothing") && run.all().contains(direction), "the refusal does not explain the requested direction: {}", run.all());
        assert_eq!(std::fs::read(fixture.home().join("config.toml")).unwrap(), before, "refusing an unread switch changed the configuration");
    }
    for direction in ["off", "on"] {
        let run = fixture.cli(&["hooks", direction, "skill_loaded"]);
        assert!(run.ok, "the control failed: the readable switch was refused: {}", run.all());
    }
}
