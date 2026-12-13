mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn gate_mode_system_deep_reasoning_activates_and_its_gates_move_in_the_log() {
    let provider = FakeProvider::start(vec![
        Reply::text(
            "Gate: SCOPE\nDONE = the auth bug is fixed and `cargo test auth` passes.\n\
             KNOWN: the test suite runs offline.",
        ),
        Reply::text("Gate: INTEL\nReading the real file now."),
    ]);
    let fixture = Fixture::new("modesystem");
    fixture.write_config(&model_config(&provider));

    let listed = fixture.cli(&["mode", "list"]);
    assert!(listed.ok, "resolute mode list failed: {}", listed.all());
    assert!(
        listed.stdout.contains("deep-reasoning"),
        "the default mode is not listed: {}",
        listed.stdout
    );
    for gate in ["SCOPE", "INTEL", "ATTACK", "VERIFY", "REPORT"] {
        assert!(
            listed.stdout.contains(gate),
            "the gate progression is missing {gate}: {}",
            listed.stdout
        );
    }

    let run = fixture.cli(&["run", "--mode", "deep-reasoning", "fix the auth bug"]);
    assert!(
        run.all().contains("SCOPE"),
        "the session never reported a gate: {}",
        run.all()
    );

    let events = fixture.events();

    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    let system = serde_json::to_string(&sent[0]).unwrap();
    assert!(
        system.contains("DEEP REASONING MODE"),
        "the mode layer never reached the model's context: {system}"
    );

    let changes = events_of(&events, "gate_change");
    assert!(
        !changes.is_empty(),
        "no gate_change event was written; types seen: {:?}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );

    let reached: Vec<&str> = changes
        .iter()
        .filter_map(|e| e["payload"]["to_gate"].as_str())
        .collect();
    assert!(
        reached.contains(&"INTEL"),
        "the DONE declaration did not advance the gate; reached: {reached:?}"
    );
}

#[test]
fn deep_reasoning_nudges_a_write_with_no_done_and_lets_the_work_happen() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            r#"{"path":"notes.md","content":"the auth bug is in parse()"}"#,
        ),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new("deepreasoningnudge");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "--mode", "deep-reasoning", "write the notes"]);

    assert!(
        !run.all().contains("blocked by a gate lock"),
        "Deep Reasoning blocked a write: {}",
        run.all()
    );
    let events = fixture.events();
    let refusals: Vec<&serde_json::Value> = events_of(&events, "tool_result")
        .into_iter()
        .filter(|e| e["payload"]["success"] == serde_json::Value::Bool(false))
        .filter(|e| {
            e["payload"]["error"]
                .as_str()
                .unwrap_or_default()
                .contains("DONE")
        })
        .collect();
    assert!(
        refusals.is_empty(),
        "a gate refused a write-class call: {refusals:?}"
    );

    assert!(
        fixture.project().join("notes.md").exists(),
        "the write never landed: {}",
        run.all()
    );
}

#[test]
fn control_a_mode_that_declares_a_hard_lock_still_gets_one() {
    use resolute::events::ActionClass;
    use resolute::modes::gates::{Decision, check_write};

    let strict = resolute::modes::gates::Policy {
        gates: vec!["SCOPE".into()],
        enforce_gates: vec!["SCOPE".into()],
        nudge_gates: Vec::new(),
    };
    let cycle = resolute::modes::gates::GateCycle::entering("SCOPE");
    assert!(
        matches!(
            check_write(&strict, &cycle, ActionClass::Write),
            Decision::Block(_)
        ),
        "a mode that declares an enforced gate must still block"
    );
}

#[test]
fn gate_mode_system_a_modeless_session_is_ungated() {
    let provider = FakeProvider::start(vec![Reply::text("Gate: SCOPE\nDONE = anything.")]);
    let fixture = Fixture::new("modeless");
    fixture.write_config(&format!(
        "default_mode = \"none\"\n{}",
        model_config(&provider)
    ));

    fixture.cli(&["run", "do a thing"]);

    let events = fixture.events();
    assert!(
        events_of(&events, "gate_change").is_empty(),
        "a session with no mode active emitted gate changes; types seen: {:?}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn gate_memory_a_decision_written_in_one_session_is_readable_in_the_next() {
    let fixture = Fixture::new("memory");

    let writer = FakeProvider::start(vec![
        Reply::tool(
            "memory",
            "{\"action\":\"write\",\"topic\":\"deployment\",\
             \"content\":\"We deploy on Fridays because the release train is weekly.\",\
             \"description\":\"When and why we deploy\"}",
        ),
        Reply::text("Recorded."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"memory\"\nscope = \"write:**\"\n",
        model_config(&writer)
    ));
    let first = fixture.cli(&["run", "remember that we deploy on Fridays"]);
    assert!(
        first.all().contains("Recorded."),
        "the first session did not finish: {}",
        first.all()
    );

    let listed = fixture.cli(&["memory", "list"]);
    assert!(listed.ok, "resolute memory list failed: {}", listed.all());
    assert!(
        listed.stdout.contains("deployment"),
        "the topic is not in MEMORY.md: {}",
        listed.stdout
    );

    let shown = fixture.cli(&["memory", "show", "deployment"]);
    assert!(shown.ok, "resolute memory show failed: {}", shown.all());
    assert!(
        shown.stdout.contains("Fridays"),
        "the topic body is not readable: {}",
        shown.stdout
    );

    let reader = FakeProvider::start(vec![Reply::text("Fridays, per the deployment topic.")]);
    fixture.write_config(&model_config(&reader));
    let second = fixture.cli(&["run", "when do we deploy?"]);
    assert!(
        second.all().contains("Fridays"),
        "the second session did not answer: {}",
        second.all()
    );

    let sent = reader.requests();
    assert!(!sent.is_empty(), "the second session sent nothing");
    let context = serde_json::to_string(&sent[0]).unwrap();
    assert!(
        context.contains("deployment"),
        "the [memory] slot did not load MEMORY.md into the fresh session: {context}"
    );

    let events = fixture.events();
    let loaded = events_of(&events, "memory_loaded");
    assert_eq!(
        loaded.len(),
        1,
        "the memory preload was not logged: {events:?}"
    );
    let payload = &loaded[0]["payload"];
    assert!(
        payload["index_file"]
            .as_str()
            .is_some_and(|p| p.ends_with("MEMORY.md")),
        "index_file does not name the index: {payload}"
    );
    assert_eq!(
        payload["topic_count"].as_u64(),
        Some(1),
        "one topic was written, so one is what the index lists: {payload}"
    );
    assert!(
        payload["tokens_estimate"].as_u64().is_some_and(|t| t > 0),
        "a loaded slot cannot be zero tokens: {payload}"
    );
}

fn install_skill(fixture: &Fixture) {
    let dir = fixture.home().join("skills").join("ledger-audit");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[skill]\n\
         name = \"ledger-audit\"\n\
         version = \"1.0.0\"\n\
         summary = \"Audit a ledger for unbalanced entries\"\n\
         when_to_use = \"When asked to check a ledger or reconcile accounts\"\n\
         license = \"AGPL-3.0\"\n\
         user_invocable = true\n\
         model_invocable = true\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("instructions.md"),
        "# Ledger audit\n\n\
         1. Sum every debit and every credit.\n\
         2. Report the difference and the first entry that breaks the balance.\n",
    )
    .unwrap();
}

#[test]
fn gate_skill_engine_a_skill_is_listed_expanded_and_reaches_the_model() {
    let provider = FakeProvider::start(vec![Reply::text("I would run the ledger audit.")]);
    let fixture = Fixture::new("skillengine");
    fixture.write_config(&model_config(&provider));
    install_skill(&fixture);

    let listed = fixture.cli(&["skills", "list"]);
    assert!(listed.ok, "resolute skills list failed: {}", listed.all());
    assert!(
        listed.stdout.contains("ledger-audit"),
        "the installed skill is not listed: {}",
        listed.stdout
    );

    assert!(
        !listed.stdout.contains("Sum every debit"),
        "the skill body was disclosed in the index: {}",
        listed.stdout
    );

    let expanded = fixture.cli(&["skills", "expand", "ledger-audit"]);
    assert!(expanded.ok, "skills expand failed: {}", expanded.all());
    assert!(
        expanded.stdout.contains("Sum every debit"),
        "expanding did not load the skill body: {}",
        expanded.stdout
    );

    fixture.cli(&["run", "audit the ledger"]);
    let sent = provider.requests();
    assert!(!sent.is_empty(), "no request reached the model");
    let context = serde_json::to_string(&sent[0]).unwrap();
    assert!(
        context.contains("ledger-audit"),
        "the skills index never reached the model: {context}"
    );
    assert!(
        !context.contains("Sum every debit"),
        "the skill body was in the prefix without being invoked: {context}"
    );
}

#[test]
fn gate_bash_sub_classifier_assigns_a_class_per_command_in_the_log() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"cat notes.txt\"}"),
        Reply::tool("Bash", "{\"command\":\"echo hello > notes.txt\"}"),
        Reply::tool("Bash", "{\"command\":\"cargo test\"}"),
        Reply::text("write"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("bashclass");
    fixture.write_config(&format!(
        "{}\n[bash_allowlist]\ncommands = [\"+cargo\"]\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        model_config(&provider)
    ));
    std::fs::write(fixture.project().join("notes.txt"), "some notes\n").unwrap();

    use std::os::unix::fs::PermissionsExt;
    let bin = fixture.project().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("cargo"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(bin.join("cargo"), std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.cli_stdin_with_bash_path(&[
        "run",
        "--mode",
        "deep-reasoning",
        "look at the notes then change them then test",
    ], "", &bin);

    let events = fixture.events();
    let classes: Vec<&str> = events
        .iter()
        .filter(|e| e["type"].as_str() == Some("tool_call"))
        .filter_map(|e| e["action_class"].as_str())
        .collect();

    assert!(
        !classes.is_empty(),
        "no tool_call carried an action_class; events: {:?}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );
    let distinct: std::collections::BTreeSet<&&str> = classes.iter().collect();
    assert!(
        distinct.len() >= 2,
        "every command was classified the same way: {classes:?}"
    );
    assert!(
        classes.contains(&"write"),
        "the redirect was not classified write: {classes:?}"
    );
    assert!(
        events.iter().any(|event| event["type"] == "tool_result" && event["action_class"] == "verification"),
        "the test run after the write was not classified verification: {classes:?}"
    );

    let session = events[0]["session"].as_str().unwrap().to_string();
    let log = fixture.cli(&["log", &session, "--verbose"]);
    assert!(log.ok, "resolute log --verbose failed: {}", log.all());
}

#[test]
fn gate_the_operator_extends_the_bash_allowlist_from_config() {
    fn class_of_docker_ps(tag: &str, allowlist_line: &str) -> Vec<String> {
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", "{\"command\":\"docker ps\"}"),
            Reply::text("Done."),
        ]);
        let fixture = Fixture::new(tag);
        fixture.write_config(&format!(
            "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
             [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n{allowlist_line}",
            model_config(&provider)
        ));
        fixture.cli(&["run", "--mode", "deep-reasoning", "list the containers"]);
        fixture
            .events()
            .iter()
            .filter(|e| matches!(e["type"].as_str(), Some("tool_call" | "tool_result" | "perm_request")))
            .filter_map(|e| e["action_class"].as_str().map(str::to_string))
            .collect()
    }

    let control = class_of_docker_ps("allowlistcontrol", "");
    assert!(
        !control.is_empty(),
        "the control session classified nothing, so it proves nothing"
    );
    assert!(
        !control.contains(&"evidence".to_string()),
        "`docker ps` was evidence with no operator config at all, so this gate \
         cannot show the config doing anything: {control:?}"
    );

    let extended = class_of_docker_ps(
        "allowlistappend",
        "[bash_allowlist]\ncommands = [\"+docker ps\"]\n",
    );
    assert!(
        extended.contains(&"evidence".to_string()),
        "the operator added `docker ps` to the allowlist and the classifier did \
         not consult it: {extended:?}"
    );
}

#[test]
fn gate_a_bare_array_narrows_the_bash_allowlist() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"cat notes.txt\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("allowlistreplace");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\
         [bash_allowlist]\ncommands = [\"docker ps\"]\n",
        model_config(&provider)
    ));
    std::fs::write(fixture.project().join("notes.txt"), "some notes\n").unwrap();

    fixture.cli(&["run", "--mode", "deep-reasoning", "read the notes"]);

    let classes: Vec<String> = fixture
        .events()
        .iter()
        .filter(|e| matches!(e["type"].as_str(), Some("tool_call" | "tool_result" | "perm_request")))
        .filter_map(|e| e["action_class"].as_str().map(str::to_string))
        .collect();
    assert!(
        !classes.is_empty(),
        "nothing was classified, so this proves nothing"
    );
    assert!(
        !classes.contains(&"evidence".to_string()),
        "`cat` is on the RELEASE list and the operator replaced that list with \
         `docker ps` alone — it must no longer be evidence: {classes:?}"
    );
}

#[test]
fn gate_a_mode_can_disable_the_bash_allowlist() {
    fn classes_under(tag: &str, classifier_block: &str) -> Vec<String> {
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", "{\"command\":\"cat notes.txt\"}"),
            Reply::text("Done."),
        ]);
        let fixture = Fixture::new(tag);
        let modes = fixture.home().join("modes").join("quiet");
        std::fs::create_dir_all(&modes).unwrap();
        std::fs::write(
            modes.join("resolute.toml"),
            format!(
                "[mode]\nname = \"quiet\"\nversion = \"1.0.0\"\n\
                 summary = \"Classifies carefully.\"\nlicense = \"AGPL-3.0\"\n\n\
                 [layers]\nfull = \"quiet-full.md\"\n\n\
                 [policy]\nenforce_gates = []\n{classifier_block}"
            ),
        )
        .unwrap();
        std::fs::write(modes.join("quiet-full.md"), "QUIET MODE\n\nBe careful.\n").unwrap();
        fixture.write_config(&format!(
            "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
             [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
            model_config(&provider)
        ));
        std::fs::write(fixture.project().join("notes.txt"), "some notes\n").unwrap();

        let out = fixture.cli(&["run", "--mode", "quiet", "read the notes"]);
        assert!(
            out.all().contains("Mode: quiet"),
            "the fixture mode did not activate, so nothing below tests the \
             classifier:\n{}",
            out.all()
        );
        fixture
            .events()
            .iter()
            .filter(|e| matches!(e["type"].as_str(), Some("tool_call" | "tool_result" | "perm_request")))
            .filter_map(|e| e["action_class"].as_str().map(str::to_string))
            .collect()
    }

    let control = classes_under("modeallowlistcontrol", "");
    assert!(
        control.contains(&"evidence".to_string()),
        "`cat` was not evidence even with the allowlist on, so this gate cannot \
         show a mode turning it off: {control:?}"
    );

    let disabled = classes_under(
        "modeallowlistoff",
        "\n[classifier]\ndisable_allowlist = true\n",
    );
    assert!(
        !disabled.is_empty(),
        "the mode session classified nothing, so it proves nothing"
    );
    assert!(
        !disabled.contains(&"evidence".to_string()),
        "the mode declared `disable_allowlist = true` and layer 1 still matched: \
         {disabled:?}"
    );
}

#[test]
fn gate_context_management_pruning_fires_and_the_receipt_shows_the_delta() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"big.txt\"}"),
        Reply::tool("Read", "{\"path\":\"big.txt\"}"),
        Reply::tool_at_tokens("Read", "{\"path\":\"big.txt\"}", 100_000),
        Reply::text_at_tokens("Done reading.", 100_000),
    ]);
    let fixture = Fixture::new("ctxmgmt");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n",
        model_config(&provider)
    ));
    let added = fixture.cli(&[
        "models",
        "add",
        "--backend",
        "custom",
        "--id",
        "test/model",
        "--window",
        "128000",
    ]);
    assert!(added.ok, "models add failed: {}", added.all());

    std::fs::write(
        fixture.project().join("big.txt"),
        "the quick brown fox jumps over the lazy dog\n".repeat(120),
    )
    .unwrap();

    let run = fixture.cli_stdin(&["run", "read the file a few times"], "and again\n");
    assert!(
        run.all().contains("Done reading."),
        "the session did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let session = events[0]["session"].as_str().unwrap().to_string();

    for result in events_of(&events, "tool_result") {
        assert!(
            result["payload"].get("stubbed_at_ingestion").is_none(),
            "the fixture crossed the ingestion threshold, so these are ingestion \
             stubs and pruning them is forbidden — this gate would then be testing \
             nothing: {:#?}",
            result["payload"]
        );
    }

    let pruned = events_of(&events, "context_pruned");
    assert!(
        !pruned.is_empty(),
        "pruning never fired; event types: {:?}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );

    let freed: u64 = pruned
        .iter()
        .filter_map(|e| e["payload"]["tokens_freed"].as_u64())
        .sum();
    assert!(freed > 0, "a prune event freed no tokens: {pruned:?}");

    for args in [
        vec!["log", session.as_str(), "--context"],
        vec!["log", "--context", session.as_str()],
    ] {
        let receipt = fixture.cli(&args);
        assert!(
            receipt.ok,
            "`resolute {}` failed: {}",
            args.join(" "),
            receipt.all()
        );
        assert!(
            receipt.stdout.contains("Context Receipt"),
            "`--context` printed an ordinary log rather than the receipt: {}",
            receipt.stdout
        );
        assert!(
            receipt.stdout.contains("Pruning events: "),
            "the receipt does not report pruning: {}",
            receipt.stdout
        );
        assert!(
            receipt.stdout.contains("Tokens saved:"),
            "the receipt shows no token delta, which is the whole point: {}",
            receipt.stdout
        );
        let flat = receipt
            .stdout
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for clause in [
            "Not API-billed amounts",
            "system prompts, tool definitions and cache hits differently",
            "context economics, not cost",
        ] {
            assert!(
                flat.contains(clause),
                "the receipt omits the counts-are-local statement ({clause:?}): {}",
                receipt.stdout
            );
        }
        let counterfactual = receipt
            .stdout
            .lines()
            .position(|l| l.starts_with("Counterfactual"))
            .unwrap_or_else(|| panic!("no counterfactual line: {}", receipt.stdout));
        let next = receipt.stdout.lines().nth(counterfactual + 1).unwrap_or("");
        assert!(
            next.contains("compaction would have triggered at"),
            "the counterfactual stands unqualified, which the receipt forbids: {}",
            receipt.stdout
        );
        assert!(
            receipt.stdout.contains("Compaction threshold: ")
                && receipt.stdout.contains("Pruning threshold: "),
            "the receipt reports savings against thresholds it never states: {}",
            receipt.stdout
        );
    }

    let plain = fixture.cli(&["log", &session, "--context"]);
    assert!(
        !plain.stdout.contains("Per turn:"),
        "the summary receipt is not a summary"
    );
    let verbose = fixture.cli(&["log", &session, "--context", "--verbose"]);
    assert!(
        verbose.stdout.contains("Per turn:"),
        "--verbose added no per-turn table: {}",
        verbose.stdout
    );

    let raw = fixture.cli(&["log", &session, "--raw"]);
    assert!(raw.ok, "raw log failed: {}", raw.all());
    let results = events_of(&events, "tool_result").len();
    assert_eq!(
        raw.stdout
            .lines()
            .filter(|l| l.contains("\"type\":\"tool_result\""))
            .count(),
        results,
        "pruning removed a tool_result from the log itself; it may only change the view"
    );
}

#[test]
fn gate_staleness_guard_a_superseded_read_is_labeled_on_retrieval() {
    let fixture = Fixture::new("staleness");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"watched.txt\"}"),
        Reply::tool(
            "Write",
            "{\"path\":\"watched.txt\",\"content\":\"replaced by the agent\\n\"}",
        ),
        common::retrieve_after_the_first_task(&fixture, 3),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
        model_config(&provider)
    ));
    std::fs::write(
        fixture.project().join("watched.txt"),
        "the original contents\n",
    )
    .unwrap();

    let run = fixture.cli(&["run", "read it, change it, then retrieve the read"]);
    assert!(
        run.all().contains("Done."),
        "the session did not finish: {}",
        run.all()
    );

    let events = fixture.events();
    let session = events[0]["session"].as_str().unwrap().to_string();

    let retrieved_target = events
        .iter()
        .find(|e| e["seq"] == common::first_task_seq_under(&fixture.home()) + 3)
        .expect("no event at the Read's tool_call");
    assert_eq!(
        retrieved_target["type"], "tool_call",
        "the event the Read's tool_call should be at is not it, so this gate retrieves the wrong one: {retrieved_target}"
    );
    assert_eq!(retrieved_target["payload"]["tool"], "Read");

    let retrievals = events_of(&events, "stub_retrieved");
    assert!(
        !retrievals.is_empty(),
        "no stub_retrieved event was written; types seen: {:?}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>()
    );

    let verdict = retrievals[0]["payload"]["verdict"]
        .as_str()
        .expect("stub_retrieved carries no verdict");
    assert!(
        matches!(verdict, "stale_labeled" | "fresh_rerun"),
        "a read superseded by a later write to the same path came back `{verdict}`; \
         the gate requires stale_labeled or fresh_rerun"
    );

    let superseding = retrievals[0]["payload"]["superseding_write_seq"].as_u64();
    assert!(
        superseding.is_some(),
        "the verdict names no superseding write: {}",
        retrievals[0]
    );
    let write_seq = superseding.unwrap();
    let write = events
        .iter()
        .find(|e| e["seq"] == write_seq)
        .expect("the superseding seq is not in the log");
    assert_eq!(
        write["payload"]["tool"], "Write",
        "the superseding event is not the Write: {write}"
    );
    assert!(
        write_seq > common::first_task_seq_under(&fixture.home()) + 3,
        "a write at seq {write_seq} cannot supersede the read before it"
    );

    let log = fixture.cli(&["log", &session, "--verbose"]);
    assert!(log.ok, "resolute log --verbose failed: {}", log.all());
}

#[test]
fn a_fresh_rerun_actually_re_executes_the_tool_and_returns_the_new_bytes() {
    let fixture = Fixture::new("freshrerun");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"watched.txt\"}"),
        Reply::tool(
            "Write",
            "{\"path\":\"watched.txt\",\"content\":\"replaced by the agent\\n\"}",
        ),
        common::retrieve_after_the_first_task(&fixture, 4),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
        model_config(&provider)
    ));
    std::fs::write(
        fixture.project().join("watched.txt"),
        "the original contents\n",
    )
    .unwrap();

    fixture.cli(&["run", "read it, change it, then retrieve the read"]);
    let events = fixture.events();

    let retrievals = events_of(&events, "stub_retrieved");
    assert!(!retrievals.is_empty(), "no stub_retrieved event");
    assert_eq!(
        retrievals[0]["payload"]["verdict"], "fresh_rerun",
        "a re-runnable tool with a valid standing grant must re-run: {}",
        retrievals[0]
    );

    let rerun_seq = retrievals[0]["payload"]["rerun_seq"]
        .as_u64()
        .unwrap_or_else(|| panic!("no rerun_seq on the retrieval: {}", retrievals[0]));
    let rerun = events
        .iter()
        .find(|e| e["seq"] == rerun_seq)
        .unwrap_or_else(|| panic!("rerun_seq {rerun_seq} is not in the log"));
    assert_eq!(rerun["type"], "tool_result");
    assert_eq!(rerun["payload"]["tool"], "Read");
    assert_eq!(rerun["payload"]["success"], true);

    let reads: Vec<&serde_json::Value> = events_of(&events, "tool_result")
        .into_iter()
        .filter(|e| e["payload"]["tool"] == "Read")
        .collect();
    assert_eq!(
        reads.len(),
        2,
        "the tool was not re-executed; Read results in the log: {}",
        reads.len()
    );

    let fresh = serde_json::to_string(&reads[1]["payload"]["result"]).unwrap();
    assert!(
        fresh.contains("replaced by the agent"),
        "the re-run returned the old bytes: {fresh}"
    );

    let read_calls = events_of(&events, "tool_call")
        .into_iter()
        .filter(|e| e["payload"]["tool"] == "Read")
        .count();
    assert_eq!(read_calls, 2, "the re-run did not go through the tool path");
}

#[test]
fn a_bash_write_outside_the_project_is_refused_even_with_a_standing_grant() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            "{\"command\":\"echo pwned > /tmp/../etc/resolute-probe\"}",
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("bashescape");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "write outside the project"]);
    assert!(
        run.all().contains("Refused: this command writes to"),
        "the escape was not refused: {}",
        run.all()
    );
    assert!(
        !std::path::Path::new("/etc/resolute-probe").exists(),
        "a Bash command wrote outside the project"
    );

    let events = fixture.events();
    let refusals: Vec<&serde_json::Value> = events_of(&events, "tool_result")
        .into_iter()
        .filter(|e| e["payload"]["success"] == false)
        .filter(|e| {
            e["payload"]["error"]
                .as_str()
                .unwrap_or_default()
                .contains("outside the project")
        })
        .collect();
    assert_eq!(
        refusals.len(),
        1,
        "the refusal was not logged in full: {events:?}"
    );
    assert!(
        refusals[0]["payload"]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("/etc/resolute-probe"),
        "{}",
        refusals[0]
    );
}

#[test]
fn a_bash_write_outside_the_project_is_refused_however_it_is_spelled() {
    for (tag, command) in [
        ("bashescapeamp", "echo pwned >&/tmp/../etc/resolute-probe"),
        ("bashescapeampspace", "echo pwned >& /tmp/../etc/resolute-probe"),
        ("bashescapefd", "echo pwned 1>&/tmp/../etc/resolute-probe"),
        ("bashescapebar", "echo pwned >|/tmp/../etc/resolute-probe"),
        ("bashescapecp", "cp /dev/null /tmp/../etc/resolute-probe 2>/dev/null"),
        ("bashescapetee", "echo pwned|tee /tmp/../etc/resolute-probe"),
    ] {
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", &serde_json::json!({ "command": command }).to_string()),
            Reply::text("Done."),
        ]);
        let fixture = Fixture::new(tag);
        fixture.write_config(&format!(
            "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
             [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
            model_config(&provider)
        ));

        let run = fixture.cli(&["run", "write outside the project"]);
        let events = fixture.events();
        let refused = events_of(&events, "tool_result").into_iter().any(|e| {
            e["payload"]["success"] == false
                && e["payload"]["error"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("outside the project")
        });
        assert!(
            refused && run.all().contains("/etc/resolute-probe"),
            "`{command}` was not refused as a write outside the project: {}",
            run.all()
        );
    }
}

#[test]
fn a_write_whose_place_cannot_be_read_is_asked_about_under_a_standing_grant() {
    for (tag, command) in [
        ("bashunread", "echo pwned > $PWD/../unread-probe.txt; echo in > in.txt"),
        ("bashcdaway", "cd .. && echo pwned > unread-probe.txt"),
        ("bashlinkaway", "ln -s .. up && echo pwned > up/unread-probe.txt"),
    ] {
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", &serde_json::json!({ "command": command }).to_string()),
            Reply::text("Done."),
        ]);
        let fixture = Fixture::new(tag);
        fixture.write_config(&format!(
            "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
             [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
            model_config(&provider)
        ));

        let run = fixture.cli(&["run", "write the file"]);
        let outside = fixture.project().join("..").join("unread-probe.txt");
        assert!(
            !outside.exists(),
            "`{command}` wrote outside the project under the standing grant: {}",
            run.all()
        );
        let events = fixture.events();
        let paused = events_of(&events, "session_state_change").iter().any(|e| e["payload"]["to_state"] == "waiting_permission");
        let asked_after_a_move = paused && run.all().contains("Where this command writes cannot be determined after it changes to a directory that cannot be read");
        let asked_after_a_climb = paused && run.all().contains("Where this command writes cannot be determined because its path climbs with .. out of a value that cannot be read");
        let asked_as_unreadable = asked_after_a_move || asked_after_a_climb;
        assert_eq!(asked_after_a_move, tag == "bashcdaway", "`{command}`: a relative write after a directory change is asked about as unreadable, and only then: {}", run.all());
        assert_eq!(asked_after_a_climb, tag == "bashunread", "`{command}`: a write that climbs out of an unread value is asked about as unreadable, and only then: {}", run.all());
        assert!(
            asked_as_unreadable || !events_of(&events, "perm_request").is_empty(),
            "`{command}` was not asked about: {events:?}"
        );
    }
}

#[test]
fn a_parent_step_through_a_link_that_leads_out_of_the_project_is_refused() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo pwned > away/../resolute-probe\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("bashlinkparent");
    std::os::unix::fs::symlink("/etc/ssl", fixture.project().join("away")).unwrap();
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "write the file"]);
    let events = fixture.events();
    let refused = events_of(&events, "tool_result").into_iter().any(|e| {
        let said = e["payload"]["error"].as_str().unwrap_or_default();
        said.contains("outside the project") && said.contains("/etc/resolute-probe")
    });
    assert!(
        refused,
        "a write through a link and back up out of it was not refused where it lands: {}",
        run.all()
    );
}

#[test]
fn control_ordinary_bash_writes_still_run() {
    let fixture = Fixture::new("bashordinary");
    let scratch = std::path::Path::new("/tmp").join(format!("{}-scratch.txt", fixture.root.file_name().unwrap().to_string_lossy()));
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo in-project > notes.txt\"}"),
        Reply::tool(
            "Bash",
            &serde_json::json!({"command": format!("echo scratch > '{}'", scratch.display())}).to_string(),
        ),
        Reply::text("Both done."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "write in the project and in scratch"]);
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(
        results.len(),
        2,
        "the session did not reach both writes: {}",
        run.all()
    );
    for result in &results {
        assert_eq!(
            result["payload"]["success"].as_bool(),
            Some(true),
            "ordinary work was refused: {:#?}\n{}",
            result["payload"],
            run.all()
        );
    }
    assert!(
        fixture.project().join("notes.txt").exists(),
        "the in-project write did not happen: {}",
        run.all()
    );
    let _ = std::fs::remove_file(&scratch);
}

#[test]
fn gate_staleness_guard_an_untouched_read_is_current() {
    let fixture = Fixture::new("staleness-control");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"untouched.txt\"}"),
        common::retrieve_after_the_first_task(&fixture, 3),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
        model_config(&provider)
    ));
    std::fs::write(fixture.project().join("untouched.txt"), "unchanged\n").unwrap();

    fixture.cli(&["run", "read it then retrieve it"]);

    let events = fixture.events();
    let retrievals = events_of(&events, "stub_retrieved");
    assert!(
        !retrievals.is_empty(),
        "no stub_retrieved event was written"
    );
    assert_eq!(
        retrievals[0]["payload"]["verdict"], "current",
        "nothing wrote to the file, so the retrieval is not stale: {}",
        retrievals[0]
    );
    assert!(
        retrievals[0]["payload"]["superseding_write_seq"].is_null(),
        "a current verdict must name no superseding write: {}",
        retrievals[0]
    );
}

#[test]
fn gate_compaction_fires_and_the_summary_carries_its_footer() {
    let provider = FakeProvider::start(vec![
        Reply::text_at_tokens("The first answer.", 38_400),
        Reply::text("Operator asked about the deployment schedule. Decision: Fridays."),
        Reply::text("The second answer."),
    ]);
    let fixture = Fixture::new("compaction");
    fixture.write_config(&model_config(&provider));
    let added = fixture.cli(&[
        "models",
        "add",
        "--backend",
        "custom",
        "--id",
        "test/model",
        "--window",
        "40000",
    ]);
    assert!(added.ok, "models add failed: {}", added.all());

    let asked = format!(
        "tell me about deployment. {}",
        "The deployment runs on Fridays after the freeze, and the rollback plan is the previous tag. ".repeat(20)
    );
    let run = fixture.cli_stdin(&["run", &asked], "and now summarize\n");

    let events = fixture.events();
    let session = events[0]["session"].as_str().unwrap().to_string();

    let compacted = events_of(&events, "context_compacted");
    assert!(
        !compacted.is_empty(),
        "compaction never fired; types seen: {:?}\noutput: {}",
        events
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect::<Vec<_>>(),
        run.all()
    );

    let payload = &compacted[0]["payload"];
    assert_eq!(
        payload["summary_model"], "test/model",
        "the log does not record which model summarized: {payload}"
    );
    let before = payload["tokens_before"].as_u64().unwrap_or(0);
    let after = payload["tokens_after"].as_u64().unwrap_or(u64::MAX);
    assert!(
        after < before,
        "compaction did not reduce anything: {before} -> {after}"
    );

    let sent = provider.requests();
    let last = sent.last().expect("no request reached the model");
    let body = serde_json::to_string(last).unwrap();
    assert!(
        body.contains("retrievable via Retrieve tool"),
        "the compaction footer is not in the model's context: {body}"
    );
    assert!(
        body.contains("compacted from seqs"),
        "the footer does not name the span it replaced: {body}"
    );

    let receipt = fixture.cli(&["log", &session, "--context"]);
    assert!(
        receipt.ok,
        "resolute log --context failed: {}",
        receipt.all()
    );
    assert!(
        receipt.stdout.contains("Context Receipt"),
        "--context printed an ordinary log: {}",
        receipt.stdout
    );
}

#[test]
fn a_result_retrieved_twice_is_pinned_and_the_pin_is_logged() {
    let fixture = Fixture::new("pin");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"working-set.txt\"}"),
        common::retrieve_after_the_first_task(&fixture, 3),
        common::retrieve_after_the_first_task(&fixture, 3),
        Reply::text("Read it twice more."),
        Reply::text("And the second turn."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
        model_config(&provider)
    ));
    std::fs::write(
        fixture.project().join("working-set.txt"),
        "the thing being worked on\n",
    )
    .unwrap();

    fixture.cli_stdin(&["run", "read it then retrieve it twice"], "carry on\n");

    let events = fixture.events();
    let retrievals = events_of(&events, "stub_retrieved");
    assert_eq!(
        retrievals.len(),
        2,
        "the fixture did not retrieve twice, so the rule was never reached: {events:?}"
    );
    let retrieved_seq = retrievals[0]["payload"]["retrieved_seq"].as_u64();

    let pins = events_of(&events, "pin");
    assert_eq!(pins.len(), 1, "the pinning rule did not fire: {events:?}");
    let payload = &pins[0]["payload"];
    assert_eq!(
        payload["pinned_seq"].as_u64(),
        retrieved_seq,
        "the pin names a different result than the one retrieved: {payload}"
    );
    assert_eq!(payload["pinned_by"].as_str(), Some("agent"));
    assert!(
        payload["reason"].as_str().is_some_and(|r| r.contains("retrieved 2 times")),
        "the reason should say how many retrievals triggered it: {payload}"
    );
}

#[test]
fn a_result_retrieved_once_is_not_pinned() {
    let fixture = Fixture::new("pin-control");
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"working-set.txt\"}"),
        common::retrieve_after_the_first_task(&fixture, 3),
        Reply::text("Read it once more."),
        Reply::text("And the second turn."),
    ]);
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Read\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Retrieve\"\nscope = \"evidence:**\"\n",
        model_config(&provider)
    ));
    std::fs::write(
        fixture.project().join("working-set.txt"),
        "the thing being worked on\n",
    )
    .unwrap();

    fixture.cli_stdin(&["run", "read it then retrieve it once"], "carry on\n");

    let events = fixture.events();
    assert_eq!(
        events_of(&events, "stub_retrieved").len(),
        1,
        "the fixture did not retrieve exactly once: {events:?}"
    );
    assert!(
        events_of(&events, "pin").is_empty(),
        "a single retrieval pinned a result: {events:?}"
    );
}

#[test]
fn a_mode_with_an_enforced_gate_logs_the_lock_engaging_and_releasing() {
    let dir = std::path::PathBuf::from("strict");
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", r#"{"path":"notes.md","content":"early"}"#),
        Reply::text("DONE = notes.md records the decision."),
        Reply::tool("Write", r#"{"path":"notes.md","content":"allowed"}"#),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new("lockevents");
    let modes = fixture.home().join("modes").join(&dir);
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::write(
        modes.join("resolute.toml"),
        "[mode]\nname = \"strict\"\nversion = \"1.0.0\"\n\
         summary = \"Enforces SCOPE.\"\nlicense = \"AGPL-3.0\"\n\n\
         [layers]\nfull = \"strict-full.md\"\n\n\
         [policy]\nenforce_gates = [\"SCOPE\"]\n",
    )
    .unwrap();
    std::fs::write(
        modes.join("strict-full.md"),
        "STRICT MODE\n\nYou are always at exactly one gate: SCOPE.\n\
         Declare DONE before writing anything.\n",
    )
    .unwrap();
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    fixture.cli(&["run", "--mode", "strict", "write the notes"]);

    let events = fixture.events();
    let engaged = events_of(&events, "lock_engaged");
    assert_eq!(
        engaged.len(),
        1,
        "the gate was locked and the log does not say so: {events:?}"
    );
    let payload = &engaged[0]["payload"];
    assert_eq!(payload["gate"].as_str(), Some("SCOPE"));
    assert_eq!(payload["reason"].as_str(), Some("no_done_declaration"));
    assert_eq!(payload["held_by"].as_str(), Some("system"));

    let released = events_of(&events, "lock_released");
    assert_eq!(
        released.len(),
        1,
        "the DONE declaration released the lock and nothing logged it: {events:?}"
    );
    assert_eq!(released[0]["payload"]["gate"].as_str(), Some("SCOPE"));
    assert_eq!(
        released[0]["payload"]["reason"].as_str(),
        Some("done_declared")
    );
    assert!(
        released[0]["payload"].get("held_by").is_none(),
        "lock_released declares no held_by and an unknown field is refused"
    );

    let order: Vec<&str> = events
        .iter()
        .filter_map(|e| e["type"].as_str())
        .filter(|t| *t == "lock_engaged" || *t == "lock_released")
        .collect();
    assert_eq!(order, vec!["lock_engaged", "lock_released"]);
}

#[test]
fn a_context_receipt_refuses_log_filters_instead_of_ignoring_them() {
    let fixture = Fixture::new("receipt-flags");
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = "receipt";
    std::fs::create_dir_all(layout.session(id)).unwrap();
    let event = resolute::events::Event::new(0, resolute::events::clock::iso8601(1), id, "session_start", serde_json::json!({"project_path":fixture.project(), "model":"local/sample"}).as_object().unwrap().clone());
    std::fs::write(layout.session_events(id), format!("{}\n", event.to_json())).unwrap();
    for filter in [vec!["--raw"], vec!["--relay"], vec!["--tail", "3"], vec!["--from", "0"], vec!["--to", "1"]] {
        let mut args = vec!["log", id, "--context"];
        args.extend(filter.iter().copied());
        let run = fixture.cli(&args);
        assert!(!run.ok, "the context receipt silently ignored {}: {}", filter.join(" "), run.all());
        assert!(run.all().contains("--context") && run.all().contains(filter[0]), "the refusal does not name the conflict: {}", run.all());
    }
    for args in [vec!["log", id, "--context"], vec!["log", id, "--context", "--verbose"], vec!["log", id, "--raw", "--tail", "1"]] {
        let run = fixture.cli(&args);
        assert!(run.ok, "the control failed: a compatible query was refused: {}", run.all());
    }
}
