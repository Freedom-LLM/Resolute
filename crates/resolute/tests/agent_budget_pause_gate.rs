mod common;

use common::{FakeProvider, Fixture, Reply};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_agent(fixture: &Fixture, name: &str, budget: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [access]\nprojects = [{project:?}]\n\n\
             {budget}",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let activated = fixture.cli(&["agent", "activate", name]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());
}

const FIRST: &str = "Price the vermilion sample";
const SECOND: &str = "Now price the cinnabar sample";
const SERVED: &str = "The assay house quotes by the gram.";
const NEVER: &str = "This second answer must never be served.";

#[test]
fn a_second_turn_that_would_break_the_budget_pauses_the_session_before_it_runs() {
    let provider = FakeProvider::start(vec![Reply::text_costing(SERVED, 0.75), Reply::text(NEVER)]);
    let fixture = Fixture::new("budget-pause");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 0.50\n");

    let run = fixture.cli_stdin(
        &["run", "--agent", "scout"],
        &format!("{FIRST}\n{SECOND}\n"),
    );
    let screen = run.all();
    println!("{screen}");

    assert!(
        screen.contains("Budget limit reached (daily)"),
        "the declared message never reached the operator:\n{screen}"
    );
    assert!(
        screen.contains("resolute agent budget override scout --amount"),
        "Error copy's next step is not readable on the screen — the block \
         truncates per line, so a one-line message loses it:\n{screen}"
    );
    assert!(
        !screen.contains("Operator can ov..."),
        "the declared sentence is being truncated:\n{screen}"
    );

    let requests = provider.requests();
    assert_eq!(
        requests.len(),
        1,
        "the check is 'before each model_turn', so the second turn must not \
         have been sent: {requests:#?}"
    );
    assert!(
        !screen.contains(NEVER),
        "the second reply was served, so the turn ran:\n{screen}"
    );
    assert!(
        screen.contains(SERVED),
        "the first turn never ran, so nothing was ever spent:\n{screen}"
    );

    let events = fixture.events();
    let paused: Vec<&serde_json::Value> = events
        .iter()
        .filter(|e| {
            e["type"] == "session_state_change"
                && e["payload"]["to_state"] == "waiting_user_input"
                && e["payload"]["reason"] == "resource_limit"
        })
        .collect();
    assert_eq!(
        paused.len(),
        1,
        "an exhausted budget transitions the session to waiting_user_input, with \
         a reason \
         that says why; the log holds: {events:#?}"
    );
}

#[test]
fn a_tool_loop_that_breaks_the_budget_stops_before_its_next_model_turn() {
    let provider = FakeProvider::start(vec![
        Reply::tool_costing("Read", "{\"path\":\"notes.md\"}", 0.75),
        Reply::text(NEVER),
    ]);
    let fixture = Fixture::new("budget-per-turn");
    fixture.write_config(&model_config(&provider));
    std::fs::write(fixture.project().join("notes.md"), "vermilion\n").unwrap();
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 0.50\n");

    let run = fixture.cli_stdin(&["run", "--agent", "scout"], &format!("{FIRST}\n"));
    let screen = run.all();
    assert_eq!(
        provider.requests().len(),
        1,
        "a model turn ran after the one that broke the budget:\n{screen}"
    );
    assert!(!screen.contains(NEVER), "{screen}");
    assert!(
        screen.contains("Budget limit reached (daily)"),
        "the operator was not told why the session stopped:\n{screen}"
    );
}

#[test]
fn a_session_inside_its_budget_runs_the_second_turn() {
    let provider = FakeProvider::start(vec![Reply::text_costing(SERVED, 0.75), Reply::text(NEVER)]);
    let fixture = Fixture::new("budget-under");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 5.00\n");

    let run = fixture.cli_stdin(
        &["run", "--agent", "scout"],
        &format!("{FIRST}\n{SECOND}\n"),
    );
    let screen = run.all();
    println!("{screen}");

    assert!(
        !screen.contains("Budget limit reached"),
        "a session well inside its budget was paused:\n{screen}"
    );
    assert_eq!(
        provider.requests().len(),
        2,
        "the second turn never reached the model even though the budget allowed it"
    );
    assert!(
        !fixture
            .events()
            .iter()
            .any(|e| e["type"] == "session_state_change"
                && e["payload"]["reason"] == "resource_limit"),
        "an unbreached budget still paused the session"
    );
}

#[test]
fn the_per_turn_budget_starts_again_at_each_model_turn() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo one\"}"),
        Reply::tool("Bash", "{\"command\":\"echo two\"}"),
        Reply::tool("Bash", "{\"command\":\"echo three\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("budget-each-turn");
    fixture.write_config(&format!(
        "max_tool_calls_per_turn = 1\n\n{}\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "echo three times"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    let events = fixture.events();
    let ran = events
        .iter()
        .filter(|e| e["type"] == "tool_result" && e["payload"]["success"] == serde_json::Value::Bool(true))
        .count();
    assert_eq!(ran, 3, "one call in each of three model turns was held to one budget: {events:#?}");
    assert!(
        !events.iter().any(|e| e["type"] == "tool_budget_exceeded"),
        "a call in a later model turn was counted against an earlier one: {events:#?}"
    );
}

#[test]
fn gate_a_budget_refusal_reaches_the_agent_as_the_sentence_written_for_it() {
    let provider = FakeProvider::start(vec![
        Reply::tools(&[
            ("Bash", "{\"command\":\"echo one\"}".to_string()),
            ("Bash", "{\"command\":\"echo two\"}".to_string()),
        ]),
        Reply::text("Stopped."),
    ]);
    let fixture = Fixture::new("budget-refusal-copy");
    fixture.write_config(&format!(
        "max_tool_calls_per_turn = 1\n\n{}\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "echo twice"]);
    assert!(run.ok, "the session did not run: {}", run.all());
    let events = fixture.events();
    let results: Vec<&serde_json::Value> = events
        .iter()
        .filter(|e| e["type"] == "tool_result")
        .collect();
    let refused = results
        .iter()
        .find(|e| e["payload"]["success"] == serde_json::Value::Bool(false))
        .unwrap_or_else(|| {
            panic!(
                "no refused tool_result. results: {}",
                results
                    .iter()
                    .map(std::string::ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        });
    let message = refused["payload"]["error"]
        .as_str()
        .or_else(|| refused["payload"]["message"].as_str())
        .unwrap_or_default()
        .to_string();

    assert!(
        message.contains("This turn's tool budget is spent"),
        "the refusal does not say what happened: {message}"
    );
    assert!(
        message.contains("End the turn; the next turn starts a fresh budget."),
        "the refusal does not say what to do next, which is the whole of the \
         sentence: {message}"
    );
    assert!(
        !message.contains("Exceeded {"),
        "the agent was handed a Debug dump rather than the sentence: {message}"
    );
    assert!(
        events.iter().any(|e| e["type"] == "tool_budget_exceeded"),
        "no tool_budget_exceeded event was written: {events:#?}"
    );
}

#[test]
fn gate_an_override_that_is_not_a_number_of_dollars_is_refused_before_it_is_written() {
    let fixture = Fixture::new("budget-nonfinite");
    install_agent(&fixture, "scout", "");
    let index = fixture.home().join("agents").join("index.jsonl");

    for raw in ["inf", "-inf", "nan", "NaN", "1e400", "infinity"] {
        let said = fixture.cli(&["agent", "budget", "override", "scout", "--amount", raw]);
        assert!(
            !said.ok,
            "`{raw}` was accepted as an amount of dollars: {}",
            said.all()
        );
        assert!(
            said.all().contains("is not an amount of dollars"),
            "the operator was not told why `{raw}` is not an amount: {}",
            said.all()
        );
        let written = common::reads::absent_or_read(&index);
        assert!(
            !written.contains("\"override_amount\":null"),
            "`{raw}` reached the index as a null, which every later read takes for no \
             override at all:\n{written}"
        );
    }

    let good = fixture.cli(&["agent", "budget", "override", "scout", "--amount", "7"]);
    assert!(good.ok, "a real amount was refused: {}", good.all());
    let written = std::fs::read_to_string(&index).expect("the index is unreadable");
    let row: serde_json::Value =
        serde_json::from_str(written.trim()).expect("the index row is not readable JSON");
    assert_eq!(
        row["spend"]["override_amount"].as_f64(),
        Some(7.0),
        "a real amount did not reach the index as a number:\n{written}"
    );
}

#[test]
fn gate_a_spend_limit_that_is_not_finite_is_a_manifest_that_does_not_install() {
    for (key, raw) in [
        ("daily_cost_limit", "nan"),
        ("daily_cost_limit", "inf"),
        ("daily_cost_limit", "-inf"),
        ("monthly_cost_limit", "nan"),
        ("monthly_cost_limit", "+nan"),
        ("monthly_cost_limit", "+inf"),
        ("monthly_cost_limit", "-nan"),
    ] {
        let fixture = Fixture::new("budget-limit-nonfinite");
        let dir = fixture.root.join("pkg-scout");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
                 summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"researcher\"\n\
                 persona = \"scout validates every source before surfacing a claim.\"\n\n\
                 [runtime]\nmodel = \"test/model\"\n\n\
                 [memory]\nscope = \"agent\"\n\n\
                 [schedule]\ntype = \"event-driven\"\n\n\
                 [budget]\n{key} = {raw}\n"
            ),
        )
        .unwrap();

        let said = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
        assert!(
            !said.ok,
            "a `{key}` of `{raw}` was installed, and a limit nothing can exceed is a \
             budget that never bites: {}",
            said.all()
        );
        assert!(
            said.all().contains(&format!("budget.{key}")),
            "the operator was not told which field is wrong: {}",
            said.all()
        );
    }

    let fixture = Fixture::new("budget-limit-finite");
    install_agent(
        &fixture,
        "scout",
        "[budget]\ndaily_cost_limit = 0\nmonthly_cost_limit = 2\n",
    );
    let listed = fixture.cli(&["agent", "list"]);
    assert!(
        listed.all().contains("scout") && !listed.all().contains("budget."),
        "a finite spend limit was refused, so the test for a limit nobody can exceed \
         also stops one an operator meant: {}",
        listed.all()
    );
}

#[test]
fn gate_a_session_against_an_index_it_cannot_read_is_stopped_without_a_budget_cause() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let fixture = Fixture::new("budget-unreadable");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 5\n");

    let index = fixture.home().join("agents").join("index.jsonl");
    std::fs::write(&index, "{not an agent row\n").unwrap();

    let run = fixture.cli_stdin(&["run", "--agent", "scout"], "count to three\n");
    let screen = run.all();
    assert!(
        screen.contains("cannot be read"),
        "a session ran against an index nobody could read:\n{screen}"
    );
    assert!(
        !screen.contains("Budget limit reached"),
        "a spend nobody could read was reported as a limit that was reached, which is \
         a cause nothing observed:\n{screen}"
    );
    assert_eq!(
        provider.requests().len(),
        0,
        "the agent reached the model while what it had spent could not be read"
    );
}

#[test]
fn an_agent_not_woken_because_it_is_over_budget_exits_seven() {
    let provider = FakeProvider::start(vec![Reply::text_costing(SERVED, 0.75), Reply::text(NEVER)]);
    let fixture = Fixture::new("budget-exit-seven");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 0.50\n");
    let spent = fixture.cli_stdin(&["run", "--agent", "scout"], &format!("{FIRST}\n"));
    assert!(spent.all().contains(SERVED), "nothing was spent: {}", spent.all());

    let woken = fixture.cli(&["agent", "wake", "scout"]);
    assert!(
        woken.all().contains("was not woken"),
        "an agent over its budget was woken anyway: {}",
        woken.all()
    );
    assert_eq!(woken.code(), 7, "{}", woken.all());
}

#[test]
fn what_a_sub_agent_spends_counts_against_its_agent_before_the_parents_next_turn() {
    let provider = FakeProvider::start(vec![
        Reply::tool_costing("Spawn", &serde_json::json!({"goal": "price the vermilion sample", "wait": true}).to_string(), 0.10),
        Reply::text_costing(SERVED, 1.50),
        Reply::text(NEVER),
    ]);
    let fixture = Fixture::new("budget-child-spend");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        model_config(&provider)
    ));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 1.00\n");

    let run = fixture.cli_stdin(&["run", "--agent", "scout"], &format!("{FIRST}\ny\n"));
    let screen = run.all();
    println!("{screen}");
    let requests = provider.requests();
    assert!(requests.len() >= 2, "the control: the sub-agent never asked the model: {requests:#?}");
    assert!(!screen.contains(NEVER), "the parent took another turn after its sub-agent spent past the agent's limit:\n{screen}");
    assert_eq!(requests.len(), 2, "the parent's next turn was sent after its sub-agent spent past the limit: {requests:#?}");
    let budget = fixture.cli(&["agent", "budget", "scout"]);
    println!("{}", budget.all());
    assert!(budget.all().contains("spent $1.60"), "the agent's recorded spend leaves out its sub-agent's turn: {}", budget.all());
}

#[test]
fn a_woken_agent_stopped_by_its_budget_mid_turn_is_not_reported_as_having_answered() {
    let provider = FakeProvider::start(vec![
        Reply::ToolCall {
            name: "Read".to_string(),
            arguments: r#"{"path":"notes.txt"}"#.to_string(),
            tokens_in: 120,
            says: "Reading the notes before pricing it.".to_string(),
            cost: Some(0.75),
        },
        Reply::text(NEVER),
    ]);
    let fixture = Fixture::new("budget-stop-mid-turn");
    fixture.write_config(&model_config(&provider));
    std::fs::write(fixture.project().join("notes.txt"), "vermilion: 4 grams\n").unwrap();
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 0.50\n");
    let _daemon = fixture.start_daemon();

    let woke = fixture.cli(&["agent", "wake", "scout", "--from", "assay", "--about", FIRST]);
    let said = woke.all();
    println!("{said}");
    assert!(
        provider.requests().len() == 1,
        "control: the budget did not stop the turn after its first, costly cycle, so this proves nothing ({} requests)",
        provider.requests().len()
    );
    assert!(
        !woke.ok && said.contains("did not answer") && !said.contains("woke and worked it"),
        "an agent stopped by its budget mid-turn was reported as having worked: {said}"
    );
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().expect("the woken session").id.clone();
    let events = common::reads::must_read(&layout.session_events(&id));
    assert!(
        events.contains("\"source\":\"budget\"") && events.contains("\"to_state\":\"failed\"") && events.contains("\"final_state\":\"failed\""),
        "the session an over-budget stop ended was not closed as failed for its budget:\n{events}"
    );
    fixture.stop_daemon();
}

#[test]
fn a_woken_agent_whose_finished_turn_crossed_its_budget_ends_as_it_finished() {
    let provider = FakeProvider::start(vec![Reply::text_costing(SERVED, 0.75), Reply::text(NEVER)]);
    let fixture = Fixture::new("budget-crossed-after-the-work");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 0.50\n");
    let _daemon = fixture.start_daemon();

    let woke = fixture.cli(&["agent", "wake", "scout", "--from", "assay", "--about", FIRST]);
    let said = woke.all();
    println!("{said}");
    assert_eq!(provider.requests().len(), 1, "control: the agent was asked more than its one turn");
    assert!(woke.ok && said.contains("woke and worked it"), "a wake whose work finished was reported as not having worked because the turn crossed the budget: {said}");
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().expect("the woken session").id.clone();
    let events = common::reads::must_read(&layout.session_events(&id));
    assert!(
        events.contains("\"final_state\":\"completed\""),
        "a woken session whose work finished before the budget was crossed was left open or failed:\n{events}"
    );
    fixture.stop_daemon();
}

#[test]
fn an_unknown_cloud_bill_is_not_relabeled_by_the_agents_current_local_model() {
    let fixture = Fixture::new("unknown-cloud-spend");
    let provider = common::FakeProvider::start(vec![]);
    fixture.write_config(&format!("[model]\nbackend = \"ollama\"\nid = \"test/model\"\nbase_url = {:?}\n", provider.base_url()));
    install_agent(&fixture, "scout", "[budget]\ndaily_cost_limit = 5.00\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let now = resolute::events::clock::now_iso8601();
    resolute::agents::index::add_spend(&layout, "scout", None, true, &now, resolute::storage::perms::Policy::default()).unwrap();
    let budget = fixture.cli(&["agent", "budget", "scout"]);
    assert!(budget.ok, "{}", budget.all());
    assert!(budget.all().contains("spent at least $0.00"), "{}", budget.all());
    assert!(!budget.all().contains("turn(s) on a model this machine serves"), "{}", budget.all());
}

#[test]
fn the_local_model_budget_fixture_names_its_fake_endpoint() {
    let source = include_str!("agent_budget_pause_gate.rs");
    let block = source.split("fn an_unknown_cloud_bill_is_not_relabeled_by_the_agents_current_local_model()").nth(1).unwrap().split("#[test]").next().unwrap();
    assert!(block.contains("FakeProvider::start"), "the local-model fixture has no fake server");
    assert!(block.contains("provider.base_url()"), "the local-model fixture can reach the host's server");
}
