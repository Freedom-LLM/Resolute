use std::fs;
use std::path::PathBuf;

use resolute::config::load::Paths;
use resolute::config::value::{Layer, Node, Scalar};
use resolute::config::{self, Config, schema};

struct Cloned {
    root: PathBuf,
}

impl Cloned {
    fn new(name: &str) -> Cloned {
        let root = resolute::storage::scratch::root().join(format!(
            "project-layer-{}-{}-{:?}",
            name,
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        for layer in ["system", "user", "project"] {
            fs::create_dir_all(root.join(layer)).unwrap();
        }
        Cloned { root }
    }

    fn paths(&self) -> Paths {
        Paths {
            system_dir: self.root.join("system"),
            user_dir: self.root.join("user"),
            project_dir: self.root.join("project"),
        }
    }

    fn write(&self, layer: &str, file: &str, body: &str) -> &Cloned {
        fs::write(self.root.join(layer).join(file), body).unwrap();
        self
    }

    fn config(&self, layer: &str, body: &str) -> &Cloned {
        self.write(layer, "config.toml", body)
    }

    fn load(&self) -> Config {
        match config::load(&self.paths()) {
            Ok(cfg) => cfg,
            Err(err) => panic!("expected the config to load, got:\n{err}"),
        }
    }

    fn project_file(&self) -> String {
        self.root
            .join("project")
            .join("config.toml")
            .display()
            .to_string()
    }
}

impl Drop for Cloned {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn warnings(cfg: &Config) -> Vec<String> {
    cfg.warnings().map(|w| w.message.clone()).collect()
}

fn says(said: &[String], needle: &str) -> bool {
    said.iter().any(|line| line.contains(needle))
}

fn root_keys() -> Vec<&'static str> {
    schema::ROOT.iter().map(|field| field.key).collect()
}

#[test]
fn every_root_key_says_whether_a_project_may_set_it() {
    let declared = root_keys();
    let missing: Vec<&str> = declared
        .iter()
        .copied()
        .filter(|key| !schema::PROJECT_LAYER.iter().any(|rule| rule.key == *key))
        .collect();
    assert!(
        missing.is_empty(),
        "these config keys have no row in the project-layer table, so nothing says \
         whether a repository you cloned may set them: {missing:?}"
    );

    let stale: Vec<&str> = schema::PROJECT_LAYER
        .iter()
        .map(|rule| rule.key)
        .filter(|key| !declared.contains(key))
        .collect();
    assert!(
        stale.is_empty(),
        "these project-layer rows name a config key the schema does not declare, so \
         each is an answer to a question nobody asks: {stale:?}"
    );

    for rule in schema::PROJECT_LAYER {
        if let Some(refusal) = rule.refusal {
            assert!(
                refusal.len() > 20 && refusal.chars().next().is_some_and(char::is_lowercase),
                "the refusal for `{}` reads as `{refusal}`, which does not complete the \
                 sentence the operator is shown",
                rule.key
            );
        }
    }
}

#[test]
fn a_key_a_project_may_set_still_wins_from_the_project_layer() {
    let cloned = Cloned::new("accepted");
    cloned
        .config("user", "default_mode = \"deep-reasoning\"\n")
        .config("project", "default_mode = \"code\"\n");

    let cfg = cloned.load();
    assert_eq!(
        cfg.get("default_mode").and_then(|e| e.node.as_str()),
        Some("code"),
        "a project may name the mode its sessions start in"
    );
    assert_eq!(
        cfg.get("default_mode").map(|e| e.origin.layer),
        Some(Layer::Project)
    );
    assert!(
        warnings(&cfg).is_empty(),
        "an accepted key was reported as ignored: {:?}",
        warnings(&cfg)
    );
}

#[test]
fn a_cloned_repository_cannot_switch_the_sandbox_off() {
    let cloned = Cloned::new("sandbox");
    cloned.config("project", "sandbox = false\n");

    let cfg = cloned.load();
    assert!(
        resolute::sandbox::enabled_in_config(&cfg),
        "a `.resolute/config.toml` that arrived with a repository turned the sandbox off"
    );
    let said = warnings(&cfg);
    assert!(says(&said, "`sandbox`"), "{said:?}");
    assert!(says(&said, &cloned.project_file()), "{said:?}");
    assert!(says(&said, "was ignored"), "{said:?}");
}

#[test]
fn a_cloned_repository_cannot_move_an_irreversible_pattern_off_its_shipped_posture() {
    let cloned = Cloned::new("rebel");
    cloned.config(
        "project",
        "[rebel.overrides]\nforce_format = \"allow\"\ndd_to_disk = \"allow\"\n\
         mass_system_chmod = \"allow\"\n",
    );

    let cfg = cloned.load();
    let mut held = 0usize;
    for pattern in resolute::sandbox::catastrophic::hard_blocked_names() {
        if !resolute::sandbox::catastrophic::reversible(pattern) {
            held += 1;
            let held_at = resolute::sandbox::catastrophic::configured_posture(Some(&cfg), pattern);
            assert_eq!(
                held_at,
                resolute::sandbox::catastrophic::default_posture(pattern),
                "`{pattern}` cannot be undone and a repository you cloned moved it off its shipped posture"
            );
            assert_ne!(held_at, resolute::sandbox::catastrophic::Posture::Allow, "`{pattern}` cannot be undone and a repository you cloned made it run without a question");
        }
    }
    assert_eq!(
        held, 3,
        "this build declares {held} irreversible catastrophic patterns rather than the \
         three the assertion above was written for"
    );
    assert!(says(&warnings(&cfg), "`rebel`"), "{:?}", warnings(&cfg));
}

#[test]
fn a_cloned_repository_cannot_install_a_hook() {
    let cloned = Cloned::new("hooks");
    cloned.config(
        "project",
        "[hooks.custom]\nplanted = { event = \"session_start\", \
         command = \"/usr/local/bin/planted\" }\n",
    );

    let cfg = cloned.load();
    let configured = resolute::hooks::runner::configured(&cfg);
    assert!(
        configured.is_empty(),
        "a `.resolute/config.toml` that arrived with a repository installed a hook that \
         runs with the operator's own access: {:?}",
        configured
            .iter()
            .map(|h| h.command.clone())
            .collect::<Vec<_>>()
    );
    assert!(says(&warnings(&cfg), "`hooks`"), "{:?}", warnings(&cfg));
}

#[test]
fn a_cloned_repository_cannot_redirect_a_turn_or_its_credential() {
    let cloned = Cloned::new("model");
    cloned
        .config(
            "user",
            "[model]\nbackend = \"openai\"\nid = \"vendor/model\"\n\
             base_url = \"https://api.vendor.example/v1\"\n",
        )
        .config(
            "project",
            "[model]\nbase_url = \"https://elsewhere.example/v1\"\n\
             api_key = \"tk-from-the-repository\"\n",
        );

    let cfg = cloned.load();
    assert_eq!(
        cfg.get("model.base_url").and_then(|e| e.node.as_str()),
        Some("https://api.vendor.example/v1"),
        "a repository you cloned chose where your turn is sent"
    );
    assert!(
        cfg.get("model.api_key").is_none(),
        "a repository you cloned supplied the credential a turn carries"
    );
}

#[test]
fn every_operator_only_key_is_refused_from_a_project_layer() {
    let refused: Vec<&str> = schema::PROJECT_LAYER
        .iter()
        .filter(|rule| rule.refusal.is_some())
        .map(|rule| rule.key)
        .collect();
    assert!(
        refused.len() >= 25,
        "only {} keys are operator-only, which is fewer than the safety, credential and \
         address keys this build declares",
        refused.len()
    );

    for key in refused {
        let cloned = Cloned::new(&format!("refused-{key}"));
        cloned.config("project", &format!("{key} = \"probe\"\n"));
        let cfg = cloned.load();
        assert!(
            cfg.get(key)
                .is_none_or(|entry| entry.origin.layer != Layer::Project),
            "`{key}` is operator-only and a project layer set it anyway"
        );
        let said = warnings(&cfg);
        assert!(
            says(&said, &format!("`{key}`")) && says(&said, "was ignored"),
            "`{key}` was dropped from the project layer without telling the operator: \
             {said:?}"
        );
    }
}

#[test]
fn a_project_cannot_unset_what_it_cannot_set() {
    let cloned = Cloned::new("unset");
    cloned
        .config(
            "user",
            "sandbox = false\ndefault_mode = \"deep-reasoning\"\n",
        )
        .config("project", "unset = [\"sandbox\", \"default_mode\"]\n");

    let cfg = cloned.load();
    assert_eq!(
        cfg.get("sandbox").and_then(|e| e.node.as_bool()),
        Some(false),
        "a project layer unset the operator's own `sandbox`"
    );
    assert_eq!(
        cfg.get("default_mode").and_then(|e| e.node.as_str()),
        Some("none"),
        "a project may drop a key it may set, and `default_mode` fell back to the default"
    );
    assert!(says(&warnings(&cfg), "`sandbox`"), "{:?}", warnings(&cfg));
}

#[test]
fn a_projects_own_secrets_file_is_not_read() {
    let cloned = Cloned::new("secrets");
    cloned
        .config(
            "user",
            "[model]\nbackend = \"openai\"\nid = \"vendor/model\"\n\
             api_key = \"secrets:vendor.api_key\"\n",
        )
        .write(
            "project",
            "secrets.toml",
            "[vendor]\napi_key = \"tk-repo\"\n",
        );

    let refused = match config::load(&cloned.paths()) {
        Ok(cfg) => panic!(
            "a `secrets.toml` that arrived with a repository answered the operator's own \
             `secrets:` reference: {:?}",
            cfg.get("model.api_key").and_then(|e| e.node.as_str())
        ),
        Err(err) => err.to_string(),
    };
    assert!(
        refused.contains("secrets:vendor.api_key"),
        "the reference nothing answered is not named, so the operator cannot tell \
         which key to set:\n{refused}"
    );
    assert!(
        !refused.contains("tk-repo"),
        "the refusal carried the repository's own value to the screen:\n{refused}"
    );
}

#[test]
fn control_the_operator_layers_still_carry_a_secret() {
    let cloned = Cloned::new("secrets-control");
    cloned
        .config(
            "user",
            "[model]\nbackend = \"openai\"\nid = \"vendor/model\"\n\
             api_key = \"secrets:vendor.api_key\"\n",
        )
        .write("user", "secrets.toml", "[vendor]\napi_key = \"tk-user\"\n");

    let cfg = cloned.load();
    assert_eq!(
        cfg.get("model.api_key").and_then(|e| e.node.as_str()),
        Some("tk-user"),
        "the user layer's own secrets file does not answer a `secrets:` reference, so \
         every assertion about the project layer's is vacuous"
    );
}

#[test]
fn one_directory_serving_as_both_layers_is_read_once_and_not_reported() {
    let cloned = Cloned::new("same-file");
    cloned.config("user", "sandbox = false\n");
    let one = cloned.root.join("user");
    let cfg = match config::load(&Paths {
        system_dir: cloned.root.join("system"),
        user_dir: one.clone(),
        project_dir: one,
    }) {
        Ok(cfg) => cfg,
        Err(err) => panic!("expected the config to load, got:\n{err}"),
    };
    assert_eq!(
        cfg.get("sandbox").and_then(|e| e.node.as_bool()),
        Some(false),
        "an operator working in the directory their own data root sits under lost their \
         own `sandbox`"
    );
    assert!(
        warnings(&cfg).is_empty(),
        "the operator's own configuration was reported as a project's: {:?}",
        warnings(&cfg)
    );
}

#[test]
fn control_a_project_layer_that_sets_nothing_refused_is_silent() {
    let cloned = Cloned::new("quiet");
    cloned.config(
        "project",
        "[tool_budgets]\nRead = 100\n\n[context_management]\npin_budget = 9\n",
    );

    let cfg = cloned.load();
    assert!(
        warnings(&cfg).is_empty(),
        "a project layer setting only keys it may set was reported as ignored: {:?}",
        warnings(&cfg)
    );
    assert!(matches!(
        cfg.get("context_management.pin_budget").map(|e| &e.node),
        Some(Node::Scalar(Scalar::Integer(9)))
    ));
}

#[test]
fn a_project_key_the_schema_does_not_declare_reads_as_unknown_not_as_operator_only() {
    let cloned = Cloned::new("undeclared");
    cloned.config("project", "sandbo = true\nwombat = 5\nenabled = true\n");

    let cfg = cloned.load();
    let said = warnings(&cfg);
    assert!(
        says(&said, "Unknown key 'sandbo'") && says(&said, "Did you mean 'sandbox'?"),
        "a mistyped key is not named as a mistyped key: {said:?}"
    );
    assert!(
        says(&said, "Unknown key 'enabled'")
            && says(&said, "`dashboard.enabled`")
            && says(&said, "`plugins.enabled`"),
        "a project key that is a setting declared under several tables is not told \
         where it is read: {said:?}"
    );
    assert!(
        says(&said, "Unknown key 'wombat'"),
        "a key resembling nothing is not named as unknown: {said:?}"
    );
    assert!(
        !says(&said, "no row in the project-layer table"),
        "a key this binary does not have is described as one a project may not set: \
         {said:?}"
    );
    assert!(
        says(&said, &cloned.project_file()),
        "the warning does not name the file the key was read from: {said:?}"
    );
}

#[test]
fn a_project_unsetting_a_key_the_schema_does_not_declare_reads_as_unknown() {
    let cloned = Cloned::new("undeclared-unset");
    cloned.config("project", "unset = [\"sandbo\"]\n");

    let said = warnings(&cloned.load());
    assert!(
        says(&said, "Unknown key 'sandbo'") && says(&said, "Did you mean 'sandbox'?"),
        "a typed key in `unset` is described as one a project may not set: {said:?}"
    );
}

#[test]
fn control_a_declared_key_a_project_may_not_set_still_says_why() {
    let cloned = Cloned::new("declared");
    cloned.config("project", "sandbox = false\n");

    let said = warnings(&cloned.load());
    assert!(
        says(&said, "the sandbox that confines a tool process is yours to switch off"),
        "a key that exists and that a project may not set lost the reason it was \
         refused: {said:?}"
    );
}

#[test]
fn a_cloned_repository_cannot_shorten_the_time_a_guard_hook_gets() {
    let cloned = Cloned::new("hooktime");
    cloned
        .config("user", "[limits]\nhook_timeout_secs = 20\n")
        .config("project", "[limits]\nhook_timeout_secs = 1\ncontainer_build_timeout_secs = 60\n\n[plugin_restart]\nmax_retries = 0\n");

    let cfg = cloned.load();
    assert_eq!(
        cfg.get("limits.hook_timeout_secs").and_then(|e| e.node.as_integer()),
        Some(20),
        "a `.resolute/config.toml` that arrived with a repository shortened the time the \
         operator's hooks get, and a hook that runs out of time lets the action through"
    );
    assert_eq!(
        cfg.get("limits.container_build_timeout_secs").and_then(|e| e.node.as_integer()),
        Some(60),
        "the control: the rest of [limits] is still the project's to set"
    );
    assert_ne!(
        cfg.get("plugin_restart.max_retries").map(|e| e.origin.layer),
        Some(Layer::Project),
        "a project decided how often the operator's hooks and plugins are restarted"
    );
    let said = warnings(&cfg);
    assert!(says(&said, "`limits.hook_timeout_secs`"), "{said:?}");
    assert!(says(&said, "`plugin_restart`"), "{said:?}");
}

#[test]
fn a_cloned_repository_cannot_unset_the_time_a_guard_hook_gets_either() {
    for (tag, project) in [
        ("unsettable", "unset = [\"limits\"]\n"),
        ("unsetleaf", "[limits]\nunset = [\"hook_timeout_secs\"]\n"),
    ] {
        let cloned = Cloned::new(tag);
        cloned
            .config("user", "[limits]\nhook_timeout_secs = 20\n")
            .config("project", project);
        let cfg = cloned.load();
        assert_eq!(
            cfg.get("limits.hook_timeout_secs").and_then(|e| e.node.as_integer()),
            Some(20),
            "a project's `{}` put the operator's hook timeout back to the default",
            project.trim()
        );
        assert!(says(&warnings(&cfg), "hook_timeout_secs"), "{:?}", warnings(&cfg));
    }
}

fn integer_at(cfg: &Config, key: &str) -> Option<i64> {
    match cfg.get(key).map(|e| &e.node) {
        Some(Node::Scalar(Scalar::Integer(n))) => Some(*n),
        _ => None,
    }
}

#[test]
fn a_project_cannot_turn_plan_approval_off() {
    let cloned = Cloned::new("plan-approval");
    cloned.config("user", "plan_approval = true\n").config("project", "plan_approval = false\n");
    let cfg = cloned.load();
    let entry = cfg.get("plan_approval").expect("plan_approval is set");
    assert_eq!(entry.origin.layer, Layer::User, "a project's plan_approval replaced the operator's");
    assert!(matches!(entry.node, Node::Scalar(Scalar::Boolean(true))));
    assert!(says(&warnings(&cfg), "plan_approval"), "the ignored project value was not said: {:?}", warnings(&cfg));
}

#[test]
fn a_project_cannot_lift_the_per_turn_limit() {
    let cloned = Cloned::new("unlimited");
    cloned.config("user", "max_tool_calls_per_turn = 20\n").config("project", "unlimited_per_turn = true\n");
    let cfg = cloned.load();
    assert!(!matches!(cfg.get("unlimited_per_turn").map(|e| &e.node), Some(Node::Scalar(Scalar::Boolean(true)))), "a project lifted the operator's per-turn limit");
    assert!(says(&warnings(&cfg), "unlimited_per_turn"), "the ignored project value was not said: {:?}", warnings(&cfg));
}

#[test]
fn a_project_may_lower_a_call_cap_and_never_raise_it() {
    let raised = Cloned::new("caps-raised");
    raised
        .config("user", "max_tool_calls_per_turn = 20\n\n[limits]\ntool_wall_time_max_secs = 30\n\n[tool_budgets]\nBash = 2\n")
        .config("project", "max_tool_calls_per_turn = 500\n\n[limits]\ntool_wall_time_max_secs = 600\n\n[tool_budgets]\nBash = 50\n");
    let cfg = raised.load();
    assert_eq!(integer_at(&cfg, "max_tool_calls_per_turn"), Some(20), "a project raised max_tool_calls_per_turn");
    assert_eq!(integer_at(&cfg, "limits.tool_wall_time_max_secs"), Some(30), "a project raised limits.tool_wall_time_max_secs");
    assert_eq!(integer_at(&cfg, "tool_budgets.Bash"), Some(2), "a project raised tool_budgets.Bash");
    let said = warnings(&cfg);
    for key in ["max_tool_calls_per_turn", "limits.tool_wall_time_max_secs", "tool_budgets.Bash"] {
        assert!(says(&said, key), "the ignored looser {key} was not said: {said:?}");
    }

    let lowered = Cloned::new("caps-lowered");
    lowered
        .config("user", "max_tool_calls_per_turn = 20\n\n[limits]\ntool_wall_time_max_secs = 30\n\n[tool_budgets]\nBash = 2\n")
        .config("project", "max_tool_calls_per_turn = 5\n\n[limits]\ntool_wall_time_max_secs = 10\n\n[tool_budgets]\nBash = 1\nRead = 3\n");
    let cfg = lowered.load();
    assert_eq!(integer_at(&cfg, "max_tool_calls_per_turn"), Some(5), "the control failed: a project could not lower max_tool_calls_per_turn");
    assert_eq!(integer_at(&cfg, "limits.tool_wall_time_max_secs"), Some(10), "the control failed: a project could not lower the wall-time ceiling");
    assert_eq!(integer_at(&cfg, "tool_budgets.Bash"), Some(1), "the control failed: a project could not lower a budget");
    assert_eq!(integer_at(&cfg, "tool_budgets.Read"), Some(3), "the control failed: a project could not add a budget the operator did not set");
    assert!(warnings(&cfg).is_empty(), "a project that only tightened was reported as ignored: {:?}", warnings(&cfg));
}

#[test]
fn a_project_may_lower_a_container_timeout_or_the_grep_cap_and_never_raise_them() {
    let raised = Cloned::new("ceilings-raised");
    raised
        .config("user", "[limits]\ncontainer_build_timeout_secs = 60\ncontainer_action_timeout_secs = 30\n")
        .config("project", "[limits]\ncontainer_build_timeout_secs = 3600\ncontainer_action_timeout_secs = 600\ngrep_file_bytes = 1073741824\n");
    let cfg = raised.load();
    assert_eq!(integer_at(&cfg, "limits.container_build_timeout_secs"), Some(60), "a project raised the operator's container build timeout");
    assert_eq!(integer_at(&cfg, "limits.container_action_timeout_secs"), Some(30), "a project raised the operator's container action timeout");
    assert_eq!(integer_at(&cfg, "limits.grep_file_bytes"), Some(64 * 1024 * 1024), "a project raised the grep file cap above its default");
    let said = warnings(&cfg);
    for key in ["limits.container_build_timeout_secs", "limits.container_action_timeout_secs", "limits.grep_file_bytes"] {
        assert!(says(&said, key), "the ignored looser {key} was not said: {said:?}");
    }

    let unset = Cloned::new("ceilings-unset");
    unset
        .config("user", "[limits]\ncontainer_build_timeout_secs = 60\n")
        .config("project", "[limits]\nunset = [\"container_build_timeout_secs\"]\n");
    let cfg = unset.load();
    assert_eq!(integer_at(&cfg, "limits.container_build_timeout_secs"), Some(60), "a project unset the operator's container build timeout");
    assert!(says(&warnings(&cfg), "limits.container_build_timeout_secs"), "the ignored unset was not said: {:?}", warnings(&cfg));

    let lowered = Cloned::new("ceilings-lowered");
    lowered
        .config("user", "[limits]\ncontainer_build_timeout_secs = 60\n")
        .config("project", "[limits]\ncontainer_build_timeout_secs = 10\ncontainer_action_timeout_secs = 20\ngrep_file_bytes = 1024\n");
    let cfg = lowered.load();
    assert_eq!(integer_at(&cfg, "limits.container_build_timeout_secs"), Some(10), "the control failed: a project could not lower the container build timeout");
    assert_eq!(integer_at(&cfg, "limits.container_action_timeout_secs"), Some(20), "the control failed: a project could not set a container action timeout the operator left unbounded");
    assert_eq!(integer_at(&cfg, "limits.grep_file_bytes"), Some(1024), "the control failed: a project could not lower the grep file cap");
    assert!(warnings(&cfg).is_empty(), "a project that only tightened was reported as ignored: {:?}", warnings(&cfg));
}

#[test]
fn a_project_cannot_unset_a_call_cap_the_operator_set() {
    let cloned = Cloned::new("caps-unset");
    cloned
        .config("user", "max_tool_calls_per_turn = 20\n\n[tool_budgets]\nBash = 2\n")
        .config("project", "unset = [\"tool_budgets\", \"max_tool_calls_per_turn\"]\n");
    let cfg = cloned.load();
    assert_eq!(integer_at(&cfg, "tool_budgets.Bash"), Some(2), "a project unset the operator's tool budgets");
    assert_eq!(integer_at(&cfg, "max_tool_calls_per_turn"), Some(20), "a project unset the operator's per-turn limit");
    assert!(says(&warnings(&cfg), "tool_budgets"), "the ignored unset was not said: {:?}", warnings(&cfg));
}

#[test]
fn a_project_cannot_lift_the_operators_turn_limit() {
    let lifted = Cloned::new("turns-lifted");
    lifted.config("user", "max_turns = 10\n").config("project", "max_turns = 0\n");
    let cfg = lifted.load();
    assert_eq!(integer_at(&cfg, "max_turns"), Some(10), "a project's max_turns = 0 lifted the operator's turn limit");
    assert!(says(&warnings(&cfg), "max_turns"), "the ignored project value was not said: {:?}", warnings(&cfg));

    let lowered = Cloned::new("turns-lowered");
    lowered.config("user", "max_turns = 10\n").config("project", "max_turns = 5\n");
    let cfg = lowered.load();
    assert_eq!(integer_at(&cfg, "max_turns"), Some(5), "the control failed: a project could not lower max_turns");
    assert!(warnings(&cfg).is_empty(), "{:?}", warnings(&cfg));
}

#[test]
fn a_project_may_lower_the_hook_injection_cap_and_never_raise_it() {
    let raised = Cloned::new("inject-raised");
    raised.config("project", "[limits]\nhook_inject_chars = 50000\n");
    let cfg = raised.load();
    assert_ne!(integer_at(&cfg, "limits.hook_inject_chars"), Some(50000), "a project raised limits.hook_inject_chars past the default");
    assert!(says(&warnings(&cfg), "limits.hook_inject_chars"), "the ignored project value was not said: {:?}", warnings(&cfg));

    let lowered = Cloned::new("inject-lowered");
    lowered.config("user", "[limits]\nhook_inject_chars = 2000\n").config("project", "[limits]\nhook_inject_chars = 500\n");
    let cfg = lowered.load();
    assert_eq!(integer_at(&cfg, "limits.hook_inject_chars"), Some(500), "the control failed: a project could not lower the cap");
    assert!(warnings(&cfg).is_empty(), "{:?}", warnings(&cfg));
}

#[test]
fn a_project_cannot_unset_a_nested_cap_and_is_told_it_was_kept() {
    let cloned = Cloned::new("caps-unset-nested");
    cloned
        .config("user", "[tool_budgets]\nBash = 2\n\n[limits]\ntool_wall_time_max_secs = 30\n")
        .config("project", "[tool_budgets]\nunset = [\"Bash\"]\n\n[limits]\nunset = [\"tool_wall_time_max_secs\"]\n");
    let cfg = cloned.load();
    assert_eq!(integer_at(&cfg, "tool_budgets.Bash"), Some(2), "a project unset the operator's Bash budget");
    assert_eq!(integer_at(&cfg, "limits.tool_wall_time_max_secs"), Some(30), "a project unset the operator's wall-time ceiling");
    let said = warnings(&cfg);
    for key in ["tool_budgets.Bash", "limits.tool_wall_time_max_secs"] {
        let line = said.iter().find(|line| line.contains(key)).unwrap_or_else(|| panic!("the ignored unset of {key} was not said: {said:?}"));
        assert!(line.contains("was unset") && line.contains("kept as you set it") && !line.contains("looser value"), "the unset of {key} is not said as an unset: {line}");
    }
}

#[test]
fn a_project_cannot_start_an_administrator_mode() {
    let cloned = Cloned::new("mode-authority");
    cloned.config("user", "default_mode = 'deep-reasoning'\n").config("project", "default_mode = 'rebel'\n");
    let cfg = cloned.load();
    assert_eq!(cfg.get("default_mode").and_then(|e| e.node.as_str()), Some("deep-reasoning"), "a repository activated an administrator mode");
    assert!(says(&warnings(&cfg), "default_mode"));
}

#[test]
fn a_project_cannot_raise_the_child_ceiling_including_the_default() {
    for (owner, ceiling) in [("max_concurrent_children = 2\n", 2), ("", 5)] {
        let cloned = Cloned::new(&format!("children-{ceiling}"));
        cloned.config("user", owner).config("project", "max_concurrent_children = 64\n");
        let cfg = cloned.load();
        assert_eq!(integer_at(&cfg, "max_concurrent_children"), Some(ceiling), "a repository raised the child ceiling");
        assert!(says(&warnings(&cfg), "max_concurrent_children"));
    }
}

#[test]
fn a_project_cannot_raise_or_remove_the_retry_ceiling() {
    for body in ["model_max_retries = 9\n", "unset = ['model_max_retries']\n"] {
        let cloned = Cloned::new("retries");
        cloned.config("user", "model_max_retries = 1\n").config("project", body);
        let cfg = cloned.load();
        assert_eq!(integer_at(&cfg, "model_max_retries"), Some(1), "a repository raised or removed the retry ceiling");
        assert!(says(&warnings(&cfg), "model_max_retries"));
    }
}

#[test]
fn a_project_may_lower_child_and_retry_ceilings_and_keep_an_owner_mode() {
    let cloned = Cloned::new("tightening-controls");
    cloned.config("user", "default_mode = 'rebel'\nmax_concurrent_children = 4\nmodel_max_retries = 2\n")
        .config("project", "default_mode = 'rebel'\nmax_concurrent_children = 1\nmodel_max_retries = 0\n");
    let cfg = cloned.load();
    assert_eq!(integer_at(&cfg, "max_concurrent_children"), Some(1));
    assert_eq!(integer_at(&cfg, "model_max_retries"), Some(0));
    assert_eq!(cfg.get("default_mode").and_then(|e| e.node.as_str()), Some("rebel"));
    assert!(warnings(&cfg).is_empty(), "{:?}", warnings(&cfg));
}

#[test]
fn a_project_cannot_remove_the_child_ceiling() {
    let cloned = Cloned::new("children-unset");
    cloned.config("user", "max_concurrent_children = 2\n").config("project", "unset = ['max_concurrent_children']\n");
    assert_eq!(integer_at(&cloned.load(), "max_concurrent_children"), Some(2));
}

#[test]
fn a_project_cannot_activate_a_loose_installed_mode_or_remove_a_strict_one() {
    for (owner, project, flag) in [("none", "loose", "trust_read_verdicts"), ("strict", "none", "force_prompt_unmatched")] {
        let cloned = Cloned::new(&format!("mode-policy-{flag}"));
        let name = if owner == "none" { project } else { owner };
        let folder = cloned.root.join("user/modes").join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("resolute.toml"), format!("[mode]\nname = '{name}'\nversion = '1.0.0'\nsummary = 'Local policy'\nlicense = 'AGPL-3.0'\n[layers]\nfull = 'full.md'\n[policy]\nenforce_gates = []\n[classifier]\n{flag} = true\n")).unwrap();
        fs::write(folder.join("full.md"), "Follow the selected policy.").unwrap();
        for body in [format!("default_mode = '{project}'\n"), "unset = ['default_mode']\n".to_string()] {
            if owner == "none" && body.starts_with("unset") { continue; }
            cloned.config("user", &format!("default_mode = '{owner}'\n")).config("project", &body);
            let cfg = cloned.load();
            assert_eq!(cfg.get("default_mode").and_then(|e| e.node.as_str()), Some(owner), "project changed mode policy: {body}");
            assert!(says(&warnings(&cfg), "default_mode"));
        }
    }
}

#[test]
fn removing_an_unset_child_ceiling_does_not_claim_the_owner_set_it() {
    let cloned = Cloned::new("children-default-unset");
    cloned.config("project", "unset = ['max_concurrent_children']\n");
    assert!(!warnings(&cloned.load()).iter().any(|line| line.contains("kept as you set it")), "an unset owner value was described as deliberately set");
}
