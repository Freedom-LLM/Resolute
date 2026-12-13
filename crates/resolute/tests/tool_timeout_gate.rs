mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

#[test]
fn a_bash_timeout_past_the_supported_range_is_refused() {
    for timeout in [0, -1, 86401, i64::MAX] {
        let args = serde_json::json!({"command": "true", "timeout": timeout});
        assert!(matches!(
            resolute::tools::schema::validate("Bash", &args),
            Err(resolute::tools::schema::ArgError::OutOfRange { .. })
        ), "a model timeout outside the supported range was accepted: {timeout}");
    }
    for timeout in [1, 600, 86400] {
        assert!(resolute::tools::schema::validate("Bash",
            &serde_json::json!({"command": "true", "timeout": timeout})).is_ok());
    }
}

#[test]
fn a_tool_deadline_past_the_clock_range_does_not_panic() {
    let fixture = Fixture::new("wide-tool-deadline");
    let done = resolute::sandbox::run::proxied(
        "true", &[], &fixture.project(), u64::try_from(i64::MAX).unwrap(),
    ).expect("the immediate command did not finish");
    assert_eq!(done.exit_code, Some(0));
    assert!(!done.timed_out);
}

#[test]
fn a_requested_bash_timeout_uses_the_default_or_operator_ceiling() {
    let fixture = Fixture::new("requested-timeout-ceiling");
    let asked = Some(86400);
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", asked),
        resolute::sandbox::kill::EXEC_TOOL_WALL_TIME);
    let configured = |text: &str| {
        fixture.write_config(text);
        resolute::config::load(&resolute::config::load::Paths {
            system_dir: fixture.root.join("system"), user_dir: fixture.home(),
            project_dir: fixture.project().join(".resolute"),
        }).unwrap()
    };
    let _raised = resolute::config::held::hold_for_this_session(&fixture.project(),
        configured("[limits]\ntool_wall_time_max_secs = 900\n"));
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", asked),
        std::time::Duration::from_secs(900));
    let _lowered = resolute::config::held::hold_for_this_session(&fixture.project(),
        configured("[limits]\ntool_wall_time_max_secs = 45\n"));
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", asked),
        std::time::Duration::from_secs(45));
}

#[test]
fn a_project_cannot_raise_the_implicit_bash_ceiling() {
    let fixture = Fixture::new("project-timeout-ceiling");
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.project().join(".resolute/config.toml"),
        "[limits]\ntool_wall_time_max_secs = 86400\n").unwrap();
    let cfg = resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("system"), user_dir: fixture.home(),
        project_dir: fixture.project().join(".resolute"),
    }).unwrap();
    let warnings: Vec<_> = cfg.diagnostics().items().iter().map(|item| item.message.clone()).collect();
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), cfg);
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", Some(3600)),
        resolute::sandbox::kill::EXEC_TOOL_WALL_TIME,
        "a project raised the implicit ceiling without an owner setting");
    assert!(warnings.iter().any(|message| message.contains("tool_wall_time_max_secs")
        && message.contains("ignored") && message.contains("Manual: Configuration")), "{warnings:?}");
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", None),
        std::time::Duration::ZERO);
}

#[test]
fn a_project_may_hold_or_lower_the_effective_bash_ceiling() {
    for (owner, project, expected, refused) in [
        (None, 600, 600, false), (None, 45, 45, false),
        (Some(900), 86400, 900, true), (Some(900), 800, 800, false),
        (Some(45), 600, 45, true), (Some(45), 30, 30, false),
    ] {
        let fixture = Fixture::new(&format!("project-timeout-{owner:?}-{project}"));
        if let Some(owner) = owner {
            fixture.write_config(&format!("[limits]\ntool_wall_time_max_secs = {owner}\n"));
        }
        std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
        std::fs::write(fixture.project().join(".resolute/config.toml"),
            format!("[limits]\ntool_wall_time_max_secs = {project}\n")).unwrap();
        let cfg = resolute::config::load(&resolute::config::load::Paths {
            system_dir: fixture.root.join("system"), user_dir: fixture.home(),
            project_dir: fixture.project().join(".resolute"),
        }).unwrap();
        let warned = cfg.diagnostics().items().iter().any(|item|
            item.message.contains("tool_wall_time_max_secs") && item.message.contains("ignored"));
        let _held = resolute::config::held::hold_for_this_session(&fixture.project(), cfg);
        assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", Some(86400)),
            std::time::Duration::from_secs(expected), "owner={owner:?}, project={project}");
        assert_eq!(warned, refused, "owner={owner:?}, project={project}");
    }
}

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn gate_a_timed_out_tool_is_a_failed_tool_result_carrying_timeout() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"sleep 30\",\"timeout\":1}"),
        Reply::text("It timed out."),
    ]);
    let fixture = Fixture::new("tooltimeout");
    fixture.write_config(&format!(
        "{}\n[bash_allowlist]\ncommands = [\"+sleep\"]\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "run the hanging command"]);
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    let bash = results
        .iter()
        .find(|e| e["payload"]["tool"] == "Bash")
        .unwrap_or_else(|| panic!("no Bash tool_result at all: {events:#?}"));

    assert_eq!(
        bash["payload"]["success"],
        serde_json::Value::Bool(false),
        "a killed tool was logged as a successful call: {bash}"
    );
    assert_eq!(
        bash["payload"]["error"], "timeout",
        "the error field does not carry the declared token: {bash}"
    );
    assert!(
        !events_of(&events, "model_turn").is_empty(),
        "the session did not continue past the timeout: {events:#?}"
    );

    let stderr = bash["payload"]["result"]["stderr"]
        .as_str()
        .unwrap_or_default();
    assert!(
        stderr.contains("wall-time limit"),
        "the agent was told nothing about why it stopped: {bash}"
    );
}

#[test]
fn control_a_command_that_finishes_is_logged_as_a_success() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo done\",\"timeout\":30}"),
        Reply::text("It worked."),
    ]);
    let fixture = Fixture::new("tooltimeoutcontrol");
    fixture.write_config(&format!(
        "{}\n[bash_allowlist]\ncommands = [\"+sleep\"]\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "run the quick command"]);
    assert!(run.ok, "{}", run.all());
    let events = fixture.events();
    let bash = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Bash")
        .unwrap_or_else(|| panic!("no Bash tool_result: {events:#?}"));
    assert_eq!(bash["payload"]["success"], serde_json::Value::Bool(true));
    assert!(bash["payload"].get("error").is_none(), "{bash}");
}
