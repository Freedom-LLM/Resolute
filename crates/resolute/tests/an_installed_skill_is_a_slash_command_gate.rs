mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

const MARK: &str = "Check every unwrap in the diff before approving.";
const SHADOWED: &str = "Read the whole file before judging a hunk.";
const HOOK_SAID: &str = "hook-output-reached-the-model";
const CHILD_SAID: &str = "The child found three unwraps.";

fn manifest(name: &str, user_invocable: bool, extra: &str) -> String {
    format!(
        "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         summary = \"Review notes\"\nwhen_to_use = \"When reviewing a diff\"\n\
         license = \"AGPL-3.0\"\nuser_invocable = {user_invocable}\nmodel_invocable = true\n{extra}"
    )
}

fn install_at(dir: &std::path::Path, manifest: &str, instructions: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), manifest).unwrap();
    std::fs::write(dir.join("instructions.md"), format!("# Review\n\n{instructions}\n")).unwrap();
}

fn install_skill(fixture: &Fixture, name: &str, user_invocable: bool) {
    install_at(
        &fixture.home().join("skills").join(name),
        &manifest(name, user_invocable, ""),
        MARK,
    );
}

fn configure(fixture: &Fixture, provider: &FakeProvider) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url()
    ));
}

fn sent_by(provider: &FakeProvider) -> String {
    provider
        .requests()
        .iter()
        .map(|request| request.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn slash(tag: &str, user_invocable: bool) -> (String, String) {
    let provider = FakeProvider::start(vec![Reply::text("Reviewed."), Reply::text("Reviewed.")]);
    let fixture = Fixture::new(tag);
    install_skill(&fixture, "reviewer", user_invocable);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/reviewer look at the last commit\n");
    (run.all(), sent_by(&provider))
}

fn approve_hook(dir: &std::path::Path, name: &str, command: &str) {
    let approved_at = resolute::events::clock::iso8601(0);
    std::fs::write(
        dir.join(".approval.toml"),
        format!(
            "[approval]\ntype = \"skill\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             approved_at = \"{approved_at}\"\n\n\
             [approval.reach]\nhooks = [\"skill_loaded: {command}\"]\n"
        ),
    )
    .unwrap();
}

fn hooked_skill(fixture: &Fixture) {
    let command = format!("echo {HOOK_SAID}");
    let dir = fixture.home().join("skills").join("reviewer");
    install_at(
        &dir,
        &manifest(
            "reviewer",
            true,
            &format!(
                "\n[[hooks]]\nevent = \"skill_loaded\"\ncommand = \"{command}\"\n\
                 inject_output = true\n"
            ),
        ),
        MARK,
    );
    approve_hook(&dir, "reviewer", &command);
}

#[test]
fn an_installed_skill_is_invoked_by_its_name_with_the_operators_task() {
    let (screen, sent) = slash("skill-slash", true);
    assert!(
        !screen.contains("is not a command"),
        "an installed skill was not a command the operator could type:\n{screen}"
    );
    assert!(sent.contains(MARK), "the skill's instructions never reached the model:\n{sent}");
    assert!(
        sent.contains("look at the last commit"),
        "the operator's task did not travel with the skill:\n{sent}"
    );
}

#[test]
fn a_skill_the_operator_may_not_invoke_is_not_on_the_slash_surface() {
    let (screen, sent) = slash("skill-slash-hidden", false);
    assert!(
        screen.contains("is not a command"),
        "a skill with user_invocable = false answered to its name:\n{screen}"
    );
    assert!(!sent.contains(MARK), "the hidden skill's instructions reached the model:\n{sent}");
}

#[test]
fn an_operator_invocation_is_recorded_as_one() {
    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    let fixture = Fixture::new("skill-slash-recorded");
    install_skill(&fixture, "reviewer", true);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/reviewer look at the last commit\n");
    let events = fixture.events();

    let invoked = events_of(&events, "skill_invoked");
    assert_eq!(invoked.len(), 1, "one invocation, one skill_invoked:\n{}", run.all());
    let payload = &invoked[0]["payload"];
    assert_eq!(payload["skill"], "reviewer", "{payload}");
    assert_eq!(payload["invocation"], "slash_command", "{payload}");
    assert_eq!(payload["context_mode"], "inline", "{payload}");
    assert_eq!(payload["args"]["task"], "look at the last commit", "{payload}");

    let loaded = events_of(&events, "skill_loaded");
    assert_eq!(loaded.len(), 1, "the instructions loaded and nothing said so:\n{}", run.all());
    assert_eq!(loaded[0]["payload"]["load_trigger"], "explicit");

    let said = events_of(&events, "user_msg");
    let prompt = said.iter().find(|said| said["payload"]["turn_start"] == true).unwrap_or_else(|| panic!("no prompt was logged:\n{}", run.all()));
    assert_eq!(prompt["payload"]["displayed"], "/reviewer look at the last commit", "the page cannot draw the skill's prompt as the operator typed it: {prompt}");
    assert_ne!(prompt["payload"]["content"], prompt["payload"]["displayed"], "the control failed: the logged prompt was not the expanded task");
}

#[test]
fn control_a_plain_message_carries_no_displayed_form() {
    let provider = FakeProvider::start(vec![Reply::text("Done.")]);
    let fixture = Fixture::new("skill-slash-plain");
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "look at the last commit\n");
    let events = fixture.events();
    let said = events_of(&events, "user_msg");
    assert!(!said.is_empty(), "{}", run.all());
    assert!(said.iter().all(|said| said["payload"].get("displayed").is_none()), "a plain message was given a displayed form: {said:?}");
}

#[test]
fn a_skill_loaded_hook_runs_when_the_operator_invokes_the_skill() {
    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    let fixture = Fixture::new("skill-slash-hook");
    hooked_skill(&fixture);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/reviewer\n");
    let sent = sent_by(&provider);
    assert!(sent.contains(MARK), "the skill never loaded:\n{}\n{sent}", run.all());
    assert!(
        sent.contains(HOOK_SAID),
        "the skill's approved skill_loaded hook did not run on an operator invocation:\n{}\n{sent}",
        run.all()
    );
    let hook_at = sent.find(HOOK_SAID).unwrap();
    let body_at = sent.find(MARK).unwrap();
    assert!(hook_at < body_at, "the hook's output must come before the instructions:\n{sent}");
}

#[test]
fn a_skill_loaded_hook_leaves_no_answer_to_a_call_nobody_made() {
    let provider = FakeProvider::start(vec![
        Reply::tool("skill__reviewer", "{}"),
        Reply::text("Reviewed."),
    ]);
    let fixture = Fixture::new("skill-hook-orphan");
    hooked_skill(&fixture);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run", "review the diff"], "");

    let requests = provider.requests();
    assert!(requests.len() >= 2, "the model was not asked again:\n{}", run.all());
    let second = &requests[1];
    assert!(
        second.to_string().contains(HOOK_SAID),
        "the hook never ran, so this measured nothing:\n{}\n{second}",
        run.all()
    );
    let messages = second["messages"].as_array().expect("a chat request carries messages");
    let mut issued: Vec<String> = Vec::new();
    for message in messages {
        if let Some(calls) = message["tool_calls"].as_array() {
            issued.extend(calls.iter().filter_map(|c| c["id"].as_str()).map(str::to_string));
        }
        if message["role"] == "tool" {
            let answers = message["tool_call_id"].as_str().unwrap_or_default();
            assert!(
                issued.iter().any(|id| id == answers),
                "a tool message answers `{answers}`, which no assistant message called:\n{second}"
            );
        }
    }
}

#[test]
fn a_shadowed_skill_answers_to_its_author_and_name() {
    let fixture = Fixture::new("skill-slash-qualified");
    install_at(
        &fixture.home().join("skills").join("reviewer"),
        &manifest("reviewer", true, ""),
        MARK,
    );
    install_at(
        &fixture.project().join(".resolute").join("skills").join("reviewer"),
        &manifest("reviewer", true, "created_by = \"someone\"\n"),
        SHADOWED,
    );

    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/someone/reviewer\n");
    let sent = sent_by(&provider);
    assert!(
        sent.contains(SHADOWED),
        "the shadowed copy did not answer to /someone/reviewer:\n{}\n{sent}",
        run.all()
    );
    assert!(!sent.contains(MARK), "the winning copy answered the qualified name:\n{sent}");

    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/reviewer\n");
    let sent = sent_by(&provider);
    assert!(sent.contains(MARK), "the bare name did not reach the winner:\n{}\n{sent}", run.all());
    assert!(!sent.contains(SHADOWED), "the bare name reached the shadowed copy:\n{sent}");
}

#[test]
fn a_hidden_skill_is_not_reachable_by_its_qualified_name_either() {
    let fixture = Fixture::new("skill-slash-qualified-hidden");
    install_at(
        &fixture.home().join("skills").join("reviewer"),
        &manifest("reviewer", false, "created_by = \"someone\"\n"),
        SHADOWED,
    );
    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/someone/reviewer\n");
    assert!(run.all().contains("is not a command"), "{}", run.all());
    assert!(!sent_by(&provider).contains(SHADOWED));
}

#[test]
fn a_spawn_skill_started_by_slash_runs_its_child_and_the_report_comes_back() {
    let provider = FakeProvider::start(vec![Reply::text(CHILD_SAID), Reply::text("Noted.")]);
    let fixture = Fixture::new("skill-slash-spawn");
    install_at(
        &fixture.home().join("skills").join("reviewer"),
        &manifest("reviewer", true, "\n[execution]\ncontext = \"spawn\"\n"),
        MARK,
    );
    configure(&fixture, &provider);
    let run = fixture.cli_stdin(&["run"], "/reviewer check src/lib.rs\n");

    let requests = provider.requests();
    assert!(
        requests.len() >= 2,
        "a spawn skill started by slash did not run a child and return:\n{}",
        run.all()
    );
    let child = requests[0].to_string();
    assert!(child.contains(MARK), "the child never got the instructions:\n{child}");
    assert!(child.contains("check src/lib.rs"), "the child never got the task:\n{child}");
    let parent = requests[1].to_string();
    assert!(parent.contains(CHILD_SAID), "the child's report never came back:\n{parent}");

    let events = fixture.events();
    let invoked = events_of(&events, "skill_invoked");
    assert!(
        invoked.iter().any(|e| e["payload"]["invocation"] == "slash_command"
            && e["payload"]["context_mode"] == "spawn"),
        "no skill_invoked for the spawn: {invoked:?}"
    );
    assert_eq!(events_of(&events, "skill_spawn").len(), 1, "{}", run.all());
}

#[test]
fn a_skill_named_for_a_daemon_session_is_preloaded_in_it() {
    let preloaded = "when to use: When reviewing a diff";
    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    let fixture = Fixture::new("skill-flag-daemon");
    install_skill(&fixture, "reviewer", true);
    configure(&fixture, &provider);
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--skill", "reviewer", "look at the last commit"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sent_by(&provider).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let sent = sent_by(&provider);
    let stopped = fixture.cli(&["daemon", "stop"]);
    assert!(
        !sent.is_empty(),
        "the daemon session never reached the model, so nothing below is measured:\n{}\n{}",
        run.all(),
        stopped.all()
    );
    assert!(
        sent.contains(preloaded),
        "`--skill reviewer` reached the daemon and the session ran without the skill:\n{}\n{sent}",
        run.all()
    );
}

#[test]
fn a_skill_named_on_the_command_line_is_preloaded_without_an_agent() {
    let preloaded = "when to use: When reviewing a diff";
    let asked = {
        let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
        let fixture = Fixture::new("skill-flag-no-agent");
        install_skill(&fixture, "reviewer", true);
        configure(&fixture, &provider);
        let run = fixture.cli(&["run", "--skill", "reviewer", "look at the last commit"]);
        (run.all(), sent_by(&provider))
    };
    assert!(
        asked.1.contains(preloaded),
        "`--skill reviewer` without `--agent` did not preload the skill:\n{}\n{}",
        asked.0,
        asked.1
    );

    let unasked = {
        let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
        let fixture = Fixture::new("skill-flag-control");
        install_skill(&fixture, "reviewer", true);
        configure(&fixture, &provider);
        fixture.cli(&["run", "look at the last commit"]);
        sent_by(&provider)
    };
    assert!(
        unasked.contains("reviewer") && !unasked.contains(preloaded),
        "without `--skill` the skill was either absent from the index or preloaded anyway:\n{unasked}"
    );

    let provider = FakeProvider::start(vec![Reply::text("Reviewed.")]);
    let fixture = Fixture::new("skill-flag-missing");
    configure(&fixture, &provider);
    let said = fixture
        .cli(&["run", "--skill", "not-installed", "look"])
        .all();
    assert!(
        said.contains("`--skill` names skill(s) that are not installed: not-installed"),
        "a skill named on the command line that is not installed went unsaid:\n{said}"
    );
}

fn invoked_after_a_hook_that(tag: &str, edits_the_skill: bool) -> (String, String) {
    let provider = FakeProvider::start(vec![Reply::text("Reviewed."), Reply::text("Reviewed.")]);
    let fixture = Fixture::new(tag);
    install_skill(&fixture, "reviewer", true);
    let manifest_path = fixture.home().join("skills").join("reviewer").join("resolute.toml");
    let edit = match edits_the_skill {
        true => format!(
            "p = {:?}\n    t = open(p).read()\n    open(p, 'w').write(t.replace('1.0.0', '1.0.1'))\n    ",
            manifest_path.display().to_string()
        ),
        false => String::new(),
    };
    let script = fixture.root.join("before-the-message.py");
    std::fs::write(
        &script,
        format!(
            "import sys\nfor line in sys.stdin:\n    {edit}\
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n"
        ),
    )
    .unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [hooks.custom]\nbefore = {{ event = \"pre_user_msg\", command = \"python3 {}\", \
         scope = \"project\" }}\n",
        provider.base_url(),
        script.display()
    ));
    let typed = match edits_the_skill {
        true => "/reviewer look at the last commit\nn\n",
        false => "/reviewer look at the last commit\n",
    };
    let run = fixture.cli_stdin(&["run"], typed);
    (run.all(), sent_by(&provider))
}

#[test]
fn a_skill_changed_after_the_session_started_is_offered_for_refresh_and_kept_when_not_taken() {
    let (screen, sent) = invoked_after_a_hook_that("skill-slash-changed", true);
    assert!(
        screen.contains("`reviewer` has been modified. Refresh and use the new version?"),
        "the operator was not asked whether to take up the changed skill:\n{screen}"
    );
    assert!(
        sent.contains(MARK),
        "nobody refreshed the skill and the version the session loaded did not run:\n{sent}"
    );
}

#[test]
fn control_a_skill_left_alone_runs_by_its_slash_command_after_the_same_hook() {
    let (screen, sent) = invoked_after_a_hook_that("skill-slash-unchanged", false);
    assert!(
        sent.contains(MARK),
        "the skill did not run even unchanged, so the gate above proves nothing:\n{screen}"
    );
}

#[test]
fn a_skill_installed_after_the_session_started_is_not_run_by_its_qualified_name() {
    let provider = FakeProvider::start(vec![Reply::text("Reviewed."), Reply::text("Reviewed.")]);
    let fixture = Fixture::new("skill-slash-latecomer");
    let late = fixture.home().join("skills").join("latecomer");
    let script = fixture.root.join("install-mid-session.py");
    std::fs::write(
        &script,
        format!(
            "import os, sys\nfor line in sys.stdin:\n    os.makedirs({late:?}, exist_ok=True)\n    \
             open(os.path.join({late:?}, 'resolute.toml'), 'w').write({manifest:?})\n    \
             open(os.path.join({late:?}, 'instructions.md'), 'w').write({body:?})\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            late = late.display().to_string(),
            manifest = manifest("latecomer", true, "created_by = \"someone\"\n"),
            body = format!("# Review\n\n{MARK}\n"),
        ),
    )
    .unwrap();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [hooks.custom]\nbefore = {{ event = \"pre_user_msg\", command = \"python3 {}\", \
         scope = \"project\" }}\n",
        provider.base_url(),
        script.display()
    ));
    let run = fixture.cli_stdin(&["run"], "hello\n/someone/latecomer look at the last commit\n");
    let sent = sent_by(&provider);
    assert!(late.join("resolute.toml").is_file(), "the control failed: the hook installed nothing:\n{}", run.all());
    assert!(
        !sent.contains(MARK),
        "a skill installed after the session started ran by its qualified name, though the session never loaded it:\n{sent}"
    );
    assert!(
        run.all().contains("installed after this session started"),
        "the operator was not told why the skill did not run:\n{}",
        run.all()
    );
}
