use std::fs;
use std::path::{Path, PathBuf};

use resolute::config::diag::Severity;
use resolute::config::load::Paths;
use resolute::config::value::{Layer, Node, Scalar};
use resolute::config::{self, Config, LoadError};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-cfg-{}-{}-{:?}",
            name,
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        for layer in ["system", "user", "project"] {
            fs::create_dir_all(root.join(layer)).unwrap();
        }
        Sandbox { root }
    }

    fn paths(&self) -> Paths {
        Paths {
            system_dir: self.root.join("system"),
            user_dir: self.root.join("user"),
            project_dir: self.root.join("project"),
        }
    }

    fn write(&self, layer: &str, file: &str, body: &str) -> &Self {
        fs::write(self.root.join(layer).join(file), body).unwrap();
        self
    }

    fn config(&self, layer: &str, body: &str) -> &Self {
        self.write(layer, "config.toml", body)
    }

    fn secrets(&self, layer: &str, body: &str) -> &Self {
        self.write(layer, "secrets.toml", body)
    }

    fn load(&self) -> Result<Config, LoadError> {
        config::load(&self.paths())
    }

    fn ok(&self) -> Config {
        match self.load() {
            Ok(cfg) => cfg,
            Err(err) => panic!("expected the config to load, got:\n{err}"),
        }
    }

    fn err(&self) -> LoadError {
        match self.load() {
            Ok(_) => panic!("expected the daemon to refuse this config"),
            Err(err) => err,
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn int(cfg: &Config, path: &str) -> Option<i64> {
    match cfg.get(path)?.node {
        Node::Scalar(Scalar::Integer(i)) => Some(i),
        _ => None,
    }
}

fn string(cfg: &Config, path: &str) -> Option<String> {
    cfg.get(path)?.node.as_str().map(str::to_string)
}

fn array(cfg: &Config, path: &str) -> Option<Vec<String>> {
    match &cfg.get(path)?.node {
        Node::Array(items) => Some(
            items
                .iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect(),
        ),
        _ => None,
    }
}

fn layer_of(cfg: &Config, path: &str) -> Option<Layer> {
    Some(cfg.get(path)?.origin.layer)
}

fn messages(cfg: &Config) -> Vec<String> {
    cfg.diagnostics()
        .items()
        .iter()
        .map(|d| d.message.clone())
        .collect()
}

fn says(haystack: &[String], needle: &str) -> bool {
    haystack.iter().any(|m| m.contains(needle))
}

#[test]
fn project_beats_user_beats_system() {
    let s = Sandbox::new("precedence");
    s.config(
        "system",
        "default_mode = \"sentinel\"\nmodel_timeout_sec = 1\n",
    )
    .config("user", "default_mode = \"deep-reasoning\"\n")
    .config("project", "default_mode = \"code\"\n");

    let cfg = s.ok();
    assert_eq!(string(&cfg, "default_mode").as_deref(), Some("code"));
    assert_eq!(layer_of(&cfg, "default_mode"), Some(Layer::Project));

    assert_eq!(int(&cfg, "model_timeout_sec"), Some(1));
    assert_eq!(
        layer_of(&cfg, "model_timeout_sec"),
        Some(Layer::System)
    );
}

#[test]
fn missing_layers_are_skipped_silently() {
    let s = Sandbox::new("missing");
    let cfg = s.ok();
    assert!(
        cfg.diagnostics().items().is_empty(),
        "a machine with zero config files must produce no diagnostics, got {:?}",
        messages(&cfg)
    );
    assert_eq!(string(&cfg, "default_mode").as_deref(), Some("none"));
    assert_eq!(layer_of(&cfg, "default_mode"), Some(Layer::Default));
}

#[test]
fn tool_budgets_deep_merge_across_layers() {
    let s = Sandbox::new("deep-merge");
    s.config(
        "user",
        "[tool_budgets]\nBash = 500\nRead = 500\nWrite = 200\nEdit = 200\n",
    )
    .config("project", "[tool_budgets]\nRead = 100\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "tool_budgets.Bash"), Some(500));
    assert_eq!(int(&cfg, "tool_budgets.Read"), Some(100));
    assert_eq!(int(&cfg, "tool_budgets.Write"), Some(200));
    assert_eq!(int(&cfg, "tool_budgets.Edit"), Some(200));

    assert_eq!(layer_of(&cfg, "tool_budgets.Bash"), Some(Layer::User));
    assert_eq!(layer_of(&cfg, "tool_budgets.Read"), Some(Layer::Project));
}

#[test]
fn nested_tables_merge_at_every_depth() {
    let s = Sandbox::new("nested");
    s.config(
        "system",
        "[mcp.servers.github]\nurl = \"https://a\"\ntoken = \"t\"\n",
    )
    .config("user", "[mcp.servers.github]\nurl = \"https://b\"\n");

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "mcp.servers.github.url").as_deref(),
        Some("https://b")
    );
    assert_eq!(
        string(&cfg, "mcp.servers.github.token").as_deref(),
        Some("t")
    );
}

#[test]
fn keyed_tables_are_additive_without_a_flag() {
    let s = Sandbox::new("additive");
    s.config("system", "[mcp.servers.github]\nurl = \"https://gh\"\n")
        .config("user", "[mcp.servers.k8s]\nurl = \"https://k8s\"\n");

    let cfg = s.ok();
    assert!(cfg.get("mcp.servers.github").is_some());
    assert!(cfg.get("mcp.servers.k8s").is_some());
}

#[test]
fn unset_removes_an_inherited_value() {
    let s = Sandbox::new("unset");
    s.config("system", "[tool_budgets]\nRead = 500\nBash = 500\n")
        .config("user", "[tool_budgets]\nunset = [\"Read\"]\n");

    let cfg = s.ok();
    assert!(
        cfg.get("tool_budgets.Read").is_none(),
        "unset must remove the key from the effective config"
    );
    assert_eq!(int(&cfg, "tool_budgets.Bash"), Some(500));
}

#[test]
fn unset_never_appears_in_the_effective_config() {
    let s = Sandbox::new("unset-stripped");
    s.config("system", "[tool_budgets]\nRead = 500\n")
        .config("user", "[tool_budgets]\nunset = [\"Read\"]\n");

    let cfg = s.ok();
    assert!(
        cfg.get("tool_budgets.unset").is_none(),
        "'unset' is a directive, not a value"
    );
    assert!(!config::render_show(&cfg).contains("unset"));
}

#[test]
fn unset_at_the_root_removes_a_top_level_key() {
    let s = Sandbox::new("unset-root");
    s.config("system", "model_timeout_sec = 40\n")
        .config("user", "unset = [\"model_timeout_sec\"]\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "model_timeout_sec"), None);
    assert_eq!(
        layer_of(&cfg, "model_timeout_sec"),
        None
    );
}

#[test]
fn unset_removes_a_key_that_has_no_default_entirely() {
    let s = Sandbox::new("unset-root-nodefault");
    s.config("system", "allowed_tools = [\"read\"]\n")
        .config("user", "unset = [\"allowed_tools\"]\n");

    let cfg = s.ok();
    assert!(cfg.get("allowed_tools").is_none());
}

#[test]
fn unset_falls_back_to_the_built_in_default() {
    let s = Sandbox::new("unset-default");
    s.config("system", "session_retention_days = 30\n")
        .config("user", "unset = [\"session_retention_days\"]\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "session_retention_days"), Some(7));
    assert_eq!(
        layer_of(&cfg, "session_retention_days"),
        Some(Layer::Default)
    );
}

#[test]
fn unset_must_be_an_array_of_strings() {
    let s = Sandbox::new("unset-type");
    s.config("project", "[tool_budgets]\nunset = 5\n");
    let err = s.err();
    assert!(err.diagnostics.has_fatal());
}

#[test]
fn bare_arrays_replace_by_default() {
    let s = Sandbox::new("array-replace");
    s.config(
        "system",
        "allowed_tools = [\"read\", \"write\", \"bash\"]\n",
    )
    .config("user", "allowed_tools = [\"read\", \"grep\", \"glob\"]\n");

    let cfg = s.ok();
    assert_eq!(
        array(&cfg, "allowed_tools"),
        Some(vec_of(&["read", "grep", "glob"]))
    );
}

#[test]
fn plus_prefix_appends() {
    let s = Sandbox::new("array-append");
    s.config(
        "system",
        "allowed_tools = [\"read\", \"write\", \"bash\"]\n",
    )
    .config("user", "allowed_tools = [\"+grep\", \"+glob\"]\n");

    let cfg = s.ok();
    assert_eq!(
        array(&cfg, "allowed_tools"),
        Some(vec_of(&["read", "write", "bash", "grep", "glob"]))
    );
}

#[test]
fn append_deduplicates() {
    let s = Sandbox::new("array-dedup");
    s.config("system", "allowed_tools = [\"read\", \"write\"]\n")
        .config("user", "allowed_tools = [\"+write\", \"+grep\"]\n");

    let cfg = s.ok();
    assert_eq!(
        array(&cfg, "allowed_tools"),
        Some(vec_of(&["read", "write", "grep"]))
    );
}

#[test]
fn append_strips_the_prefix_even_with_nothing_below() {
    let s = Sandbox::new("array-append-alone");
    s.config("user", "allowed_tools = [\"+grep\"]\n");

    let cfg = s.ok();
    assert_eq!(array(&cfg, "allowed_tools"), Some(vec_of(&["grep"])));
}

#[test]
fn mixed_arrays_are_a_hard_error() {
    let s = Sandbox::new("array-mixed");
    s.config(
        "user",
        "allowed_tools = [\"+new_tool\", \"replaced_list\"]\n",
    );

    let err = s.err();
    let msgs: Vec<String> = err
        .diagnostics
        .items()
        .iter()
        .map(|d| d.message.clone())
        .collect();
    assert!(says(&msgs, "Mixed array"), "got {msgs:?}");
    assert!(
        err.diagnostics
            .items()
            .iter()
            .any(|d| d.severity == Severity::Fatal)
    );
}

#[test]
fn a_declared_key_in_the_wrong_table_is_told_where_it_is_read() {
    let s = Sandbox::new("wrong-table");
    s.config("user", "[daemon]\nmodel_max_retries = 0\n");

    let cfg = s.ok();
    let msgs = messages(&cfg);
    assert!(
        says(&msgs, "Unknown key 'daemon.model_max_retries'"),
        "the warning does not say which table the key is in: {msgs:?}"
    );
    assert!(
        says(&msgs, "That key is read at `model_max_retries`"),
        "a key that is declared somewhere else is not told where: {msgs:?}"
    );
    let near = Sandbox::new("wrong-table-near");
    near.config("user", "[model]\nmax_turns = 5\n");
    let msgs = messages(&near.ok());
    assert!(
        says(&msgs, "That key is read at `max_turns`"),
        "a key declared at the top level and misspelled nowhere is offered a \
         spelling rather than its own place: {msgs:?}"
    );
    assert!(
        !says(&msgs, "Did you mean"),
        "a key spelled correctly in the wrong table is offered the nearest key in \
         the table it was written in: {msgs:?}"
    );

    let several = Sandbox::new("wrong-table-several");
    several.config("user", "[web]\nenabled = true\n");
    let msgs = messages(&several.ok());
    assert!(
        says(&msgs, "dashboard.enabled") && says(&msgs, "plugins.enabled"),
        "a key declared under several tables names only one of them, so the \
         operator is sent to a table that may not be the one they meant: {msgs:?}"
    );
}

#[test]
fn an_unknown_key_is_named_by_the_path_it_was_written_at() {
    let s = Sandbox::new("unknown-nested");
    s.config("user", "[model]\nnosuchkey = 1\n");

    let cfg = s.ok();
    let msgs = messages(&cfg);
    assert!(
        says(&msgs, "Unknown key 'model.nosuchkey'"),
        "a key nested in a table is named without its table, so an operator with \
         the same word in two tables cannot tell which one is meant: {msgs:?}"
    );
}

#[test]
fn unknown_key_warns_suggests_and_does_not_shadow_the_default() {
    let s = Sandbox::new("unknown");
    s.config("user", "tool_budgts = 5\n");

    let cfg = s.ok();
    let msgs = messages(&cfg);
    assert!(says(&msgs, "Unknown key 'tool_budgts'"), "got {msgs:?}");
    assert!(says(&msgs, "Did you mean 'tool_budgets'?"), "got {msgs:?}");
    assert!(
        says(&msgs, "line 1"),
        "the message must carry the line number: {msgs:?}"
    );
    assert!(
        cfg.get("tool_budgts").is_none(),
        "an unknown key must not reach the config"
    );
}

#[test]
fn file_permissions_set_in_user_config_is_not_used() {
    let s = Sandbox::new("permsuser");
    s.config("user", "file_permissions = \"0640\"\n");
    let cfg = s.ok();
    let msgs = messages(&cfg);
    assert!(says(&msgs, "read from the system configuration only"), "got {msgs:?}");
    assert_eq!(
        cfg.get("file_permissions").and_then(|e| e.node.as_str()),
        Some("0600"),
        "a user-layer mode was applied"
    );

    let control = Sandbox::new("permssystem");
    control.config("system", "file_permissions = \"0640\"\n");
    let cfg = control.ok();
    assert_eq!(
        cfg.get("file_permissions").and_then(|e| e.node.as_str()),
        Some("0640"),
        "the system layer's mode was not applied"
    );
}

#[test]
fn a_data_root_in_user_config_is_said_not_to_be_used_and_not_shown_as_effective() {
    let s = Sandbox::new("dataroot");
    s.config("user", "data_root = \"/srv/elsewhere\"\n");
    let cfg = s.ok();
    let msgs = messages(&cfg);
    assert!(says(&msgs, "`data_root` is read from the system configuration only"), "got {msgs:?}");
    assert!(cfg.get("data_root").is_none(), "an unused data_root is still presented as set");
}

#[test]
fn wrong_type_refuses_startup() {
    let s = Sandbox::new("type");
    s.config("project", "[context_management]\nenabled = \"yes\"\n");

    let err = s.err();
    let msgs: Vec<String> = err
        .diagnostics
        .items()
        .iter()
        .map(|d| d.message.clone())
        .collect();
    assert!(says(&msgs, "Type error"), "got {msgs:?}");
    assert!(says(&msgs, "context_management.enabled"), "got {msgs:?}");
    assert!(says(&msgs, "expects boolean"), "got {msgs:?}");
    assert!(says(&msgs, "got string"), "got {msgs:?}");
}

#[test]
fn out_of_range_warns_and_clamps() {
    let s = Sandbox::new("range");
    s.config("project", "max_turns = -5\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "max_turns"), Some(1));
    let msgs = messages(&cfg);
    assert!(says(&msgs, "out of range"), "got {msgs:?}");
    assert!(says(&msgs, "Clamped to 1"), "got {msgs:?}");
}

#[test]
fn negative_tool_budgets_clamp_to_zero() {
    let s = Sandbox::new("range-budget");
    s.config("project", "[tool_budgets]\nBash = -3\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "tool_budgets.Bash"), Some(0));
}

#[test]
fn a_syntax_error_refuses_startup() {
    let s = Sandbox::new("syntax");
    s.config("project", "this is not = = toml\n");
    let err = s.err();
    assert!(err.diagnostics.has_fatal());
}

#[test]
fn documented_defaults_are_present() {
    let s = Sandbox::new("defaults");
    let cfg = s.ok();

    assert_eq!(string(&cfg, "default_mode").as_deref(), Some("none"));
    assert_eq!(
        cfg.get("context_management.enabled")
            .unwrap()
            .node
            .as_bool(),
        Some(true)
    );
    assert_eq!(int(&cfg, "context_management.force_prune_turns"), Some(5));
    assert_eq!(int(&cfg, "context_management.pin_threshold"), Some(2));
    assert_eq!(int(&cfg, "context_management.pin_budget"), None);
    assert_eq!(int(&cfg, "context_management.pin_share"), Some(25));
    assert_eq!(int(&cfg, "context_management.retrieval_budget"), Some(10));
    assert_eq!(
        cfg.get("plan_approval").unwrap().node.as_bool(),
        Some(false)
    );
    assert_eq!(int(&cfg, "model_timeout_sec"), None);
    assert_eq!(int(&cfg, "session_retention_days"), Some(7));
}

#[test]
fn there_is_no_default_model() {
    let s = Sandbox::new("no-default-model");
    let cfg = s.ok();
    assert!(cfg.get("default_model").is_none());
    assert!(cfg.get("model.id").is_none());
    assert!(cfg.get("model.backend").is_none());
    assert!(cfg.get("model.base_url").is_none());
    assert!(
        !config::render_show(&cfg)
            .to_lowercase()
            .contains("pathfinder")
    );
}

#[test]
fn env_reference_resolves() {
    let name = "RESOLUTE_TEST_ENV_REF_PRESENT";
    unsafe { std::env::set_var(name, "tk-or-v1-abc123") };

    let s = Sandbox::new("env-present");
    s.config(
        "user",
        &format!("[mcp.servers.x]\napi_key = \"${{{name}}}\"\n"),
    );

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "mcp.servers.x.api_key").as_deref(),
        Some("tk-or-v1-abc123")
    );
    unsafe { std::env::remove_var(name) };
}

#[test]
fn missing_env_reference_refuses_and_names_the_source() {
    let s = Sandbox::new("env-missing");
    s.config(
        "user",
        "[mcp.servers.x]\napi_key = \"${RESOLUTE_TEST_ENV_REF_ABSENT}\"\n",
    );

    let err = s.err();
    assert!(err.diagnostics.has_fatal());
    let out = err.to_string();
    for expected in ["RESOLUTE_TEST_ENV_REF_ABSENT", "mcp.servers.x.api_key", "config.toml", "config check"] {
        assert!(out.contains(expected), "{out}");
    }
}

#[test]
fn a_string_that_merely_contains_a_dollar_is_untouched() {
    let s = Sandbox::new("env-literal");
    s.config(
        "user",
        "[mcp.servers.x]\napi_key = \"cost is $5 ${not a ref\"\n",
    );

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "mcp.servers.x.api_key").as_deref(),
        Some("cost is $5 ${not a ref")
    );
}

#[test]
fn secrets_file_reference_resolves() {
    let s = Sandbox::new("secrets-ref");
    s.config(
        "user",
        "[providers.openrouter]\napi_key = \"secrets:openrouter.api_key\"\n",
    )
    .secrets("user", "[openrouter]\napi_key = \"tk-or-v1-abc123\"\n");

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.openrouter.api_key").as_deref(),
        Some("tk-or-v1-abc123")
    );
}

#[test]
fn secrets_files_layer_like_config() {
    let s = Sandbox::new("secrets-layers");
    s.config(
        "system",
        "[providers.openrouter]\napi_key = \"secrets:openrouter.api_key\"\n",
    )
    .secrets("system", "[openrouter]\napi_key = \"system-key\"\n")
    .secrets("user", "[openrouter]\napi_key = \"user-key\"\n");

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.openrouter.api_key").as_deref(),
        Some("user-key")
    );
}

#[test]
fn missing_secret_refuses_and_names_the_source() {
    let s = Sandbox::new("secrets-missing");
    s.config(
        "user",
        "[providers.openrouter]\napi_key = \"secrets:openrouter.api_key\"\n",
    );

    let err = s.err();
    assert!(err.diagnostics.has_fatal());
    let out = err.to_string();
    for expected in ["secrets:openrouter.api_key", "providers.openrouter.api_key", "config.toml", "config check"] {
        assert!(out.contains(expected), "{out}");
    }
}

#[test]
fn a_secret_may_itself_be_an_env_reference() {
    let name = "RESOLUTE_TEST_SECRET_VIA_ENV";
    unsafe { std::env::set_var(name, "resolved-through-both") };

    let s = Sandbox::new("secrets-then-env");
    s.config(
        "user",
        "[providers.openrouter]\napi_key = \"secrets:openrouter.api_key\"\n",
    )
    .secrets(
        "user",
        &format!("[openrouter]\napi_key = \"${{{name}}}\"\n"),
    );

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.openrouter.api_key").as_deref(),
        Some("resolved-through-both")
    );
    unsafe { std::env::remove_var(name) };
}

#[test]
fn config_show_annotates_every_value_with_its_source() {
    let s = Sandbox::new("show");
    s.config("user", "[tool_budgets]\nBash = 500\n")
        .config("project", "default_mode = \"code\"\n");

    let cfg = s.ok();
    let out = config::render_show(&cfg);

    assert!(out.contains("default_mode = \"code\""), "{out}");
    assert!(
        out.lines()
            .any(|l| l.starts_with("default_mode") && l.contains("project")),
        "{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.starts_with("tool_budgets.Bash") && l.contains("user")),
        "{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.starts_with("session_retention_days") && l.contains("default")),
        "{out}"
    );
}

fn vec_of(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn paths_point_where_they_are_declared_to() {
    let paths = Paths::discover(Some(Path::new("/home/op")), Path::new("/work/proj"));
    assert_eq!(paths.system_dir, PathBuf::from("/etc/resolute"));
    assert_eq!(paths.project_dir, PathBuf::from("/work/proj/.resolute"));
    assert_eq!(
        paths.config(Layer::System).unwrap(),
        PathBuf::from("/etc/resolute/config.toml")
    );
    assert_eq!(
        paths.secrets(Layer::Project).unwrap(),
        PathBuf::from("/work/proj/.resolute/secrets.toml")
    );
}

#[test]
fn diagnostics_report_the_real_line_not_the_first() {
    let s = Sandbox::new("lines");
    s.config(
        "user",
        "# a comment\n\
         default_mode = \"rebel\"\n\
         \n\
         max_turns = -5\n\
         \n\
         tool_budgts = 5\n",
    );

    let cfg = s.ok();
    let msgs = messages(&cfg);
    assert!(says(&msgs, "line 4"), "max_turns is on line 4: {msgs:?}");
    assert!(says(&msgs, "line 6"), "tool_budgts is on line 6: {msgs:?}");
    assert!(
        !says(&msgs, "line 1"),
        "nothing here is on line 1: {msgs:?}"
    );
}

#[test]
fn line_numbers_work_inside_nested_tables() {
    let s = Sandbox::new("lines-nested");
    s.config(
        "project",
        "[context_management]\n\
         enabled = true\n\
         pin_budget = -1\n",
    );

    let cfg = s.ok();
    assert!(says(&messages(&cfg), "line 3"), "{:?}", messages(&cfg));
}

#[test]
fn the_source_file_is_named() {
    let s = Sandbox::new("file-named");
    s.config("project", "max_turns = -5\n");
    let cfg = s.ok();
    assert!(says(&messages(&cfg), "project config"));
    assert_eq!(
        cfg.get("max_turns")
            .unwrap()
            .origin
            .file
            .as_ref()
            .unwrap()
            .file_name()
            .unwrap(),
        "config.toml"
    );
}

#[test]
fn a_bare_provider_table_is_not_legal() {
    let s = Sandbox::new("bare-provider");
    s.config("user", "[openrouter]\napi_key = \"inline\"\n");

    let cfg = s.ok();
    assert!(
        cfg.get("openrouter").is_none(),
        "a bare provider table must be dropped"
    );
    assert!(
        says(&messages(&cfg), "Unknown key 'openrouter'"),
        "{:?}",
        messages(&cfg)
    );
}

#[test]
fn providers_sub_tables_are_recognized_and_unvalidated() {
    let s = Sandbox::new("providers-free");
    s.config(
        "user",
        "[providers.openrouter]\n\
         base_url = \"https://openrouter.ai/api/v1\"\n\
         some_future_field = 42\n",
    );

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.openrouter.base_url").as_deref(),
        Some("https://openrouter.ai/api/v1")
    );
    assert!(cfg.get("providers.openrouter.some_future_field").is_some());
    assert!(cfg.diagnostics().items().is_empty(), "{:?}", messages(&cfg));
}

#[test]
fn log_level_defaults_to_info() {
    let s = Sandbox::new("loglevel-default");
    let cfg = s.ok();
    assert_eq!(string(&cfg, "daemon.log_level").as_deref(), Some("info"));
    assert_eq!(layer_of(&cfg, "daemon.log_level"), Some(Layer::Default));
}

#[test]
fn every_documented_log_level_is_accepted() {
    for level in ["trace", "debug", "info", "warn", "error"] {
        let s = Sandbox::new(&format!("loglevel-{level}"));
        s.config("user", &format!("[daemon]\nlog_level = \"{level}\"\n"));
        let cfg = s.ok();
        assert_eq!(string(&cfg, "daemon.log_level").as_deref(), Some(level));
        assert!(cfg.diagnostics().items().is_empty(), "{:?}", messages(&cfg));
    }
}

#[test]
fn an_unknown_log_level_refuses_and_lists_the_accepted_levels() {
    let s = Sandbox::new("loglevel-bad");
    s.config("user", "[daemon]\nlog_level = \"verbose\"\n");

    let err = s.err();
    assert!(err.diagnostics.has_fatal());
    let out = err.to_string();
    for expected in ["daemon.log_level", "verbose", "trace, debug, info, warn, error"] {
        assert!(out.contains(expected), "{out}");
    }
}

#[test]
fn a_non_string_log_level_is_a_hard_error() {
    let s = Sandbox::new("loglevel-type");
    s.config("user", "[daemon]\nlog_level = 3\n");
    let err = s.err();
    assert!(err.diagnostics.has_fatal());
}

#[test]
fn every_daemon_key_the_schema_declares_is_recognized() {
    let s = Sandbox::new("daemon-keys");
    let paths = [
        ("socket_path", s.root.join("daemon.sock")),
        ("log_path", s.root.join("daemon.log")),
        ("pid_path", s.root.join("daemon.pid")),
    ];
    let mut body = String::from("[daemon]\n");
    for (key, path) in &paths {
        body.push_str(&format!("{key} = {}\n", serde_json::to_string(path).unwrap()));
    }
    body.push_str(
        "log_level = \"debug\"\n\
         shutdown_grace_secs = 45\n\
         max_concurrent_sessions = 20\n\
         session_memory_budget_mb = 1024\n",
    );
    s.config("user", &body);

    let cfg = s.ok();
    assert!(
        cfg.diagnostics().items().is_empty(),
        "no key should be unknown: {:?}",
        messages(&cfg)
    );
    for (key, path) in &paths {
        assert_eq!(
            string(&cfg, &format!("daemon.{key}")),
            Some(path.to_string_lossy().into_owned())
        );
    }
    assert_eq!(int(&cfg, "daemon.shutdown_grace_secs"), Some(45));
    assert_eq!(int(&cfg, "daemon.session_memory_budget_mb"), Some(1024));
}

#[test]
fn the_grace_period_is_clamped_to_its_documented_range() {
    let s = Sandbox::new("grace-range");
    s.config("user", "[daemon]\nshutdown_grace_secs = 9999\n");
    let cfg = s.ok();
    assert_eq!(int(&cfg, "daemon.shutdown_grace_secs"), Some(300));
    assert!(
        says(&messages(&cfg), "Clamped to 300"),
        "{:?}",
        messages(&cfg)
    );
}

#[test]
fn max_turns_has_no_built_in_default() {
    let s = Sandbox::new("maxturns-default");
    let cfg = s.ok();
    assert_eq!(int(&cfg, "max_turns"), None);
    assert_eq!(layer_of(&cfg, "max_turns"), None);
}

#[test]
fn max_turns_zero_means_unlimited_and_is_not_clamped() {
    let s = Sandbox::new("maxturns-zero");
    s.config("project", "max_turns = 0\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "max_turns"), Some(0));
    assert!(cfg.diagnostics().items().is_empty(), "{:?}", messages(&cfg));
}

#[test]
fn max_turns_still_clamps_negatives_to_one() {
    let s = Sandbox::new("maxturns-negative");
    s.config("project", "max_turns = -5\n");

    let cfg = s.ok();
    assert_eq!(int(&cfg, "max_turns"), Some(1));
    assert!(
        says(&messages(&cfg), "Clamped to 1"),
        "{:?}",
        messages(&cfg)
    );
}

#[test]
fn max_turns_is_top_level_not_under_daemon() {
    let s = Sandbox::new("maxturns-placement");
    s.config("user", "[daemon]\nmax_turns = 50\n");

    let cfg = s.ok();
    assert!(
        says(&messages(&cfg), "Unknown key 'daemon.max_turns'"),
        "{:?}",
        messages(&cfg)
    );
    assert!(
        says(&messages(&cfg), "That key is read at `max_turns`"),
        "a key written under the wrong table is not told where it is read: {:?}",
        messages(&cfg)
    );
    assert_eq!(
        int(&cfg, "max_turns"),
        None,
        "a misplaced key must not become a real top-level value"
    );
}

#[test]
fn secrets_file_overrides_the_conventional_path_for_its_layer() {
    let s = Sandbox::new("secretsfile-override");
    let elsewhere = s.root.join("elsewhere.toml");
    std::fs::write(&elsewhere, "[openrouter]\napi_key = \"from-elsewhere\"\n").unwrap();

    s.config(
        "user",
        &format!(
            "secrets_file = \"{}\"\n[providers.openrouter]\napi_key = \"secrets:openrouter.api_key\"\n",
            elsewhere.display()
        ),
    )
    .secrets("user", "[openrouter]\napi_key = \"from-conventional\"\n");

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.openrouter.api_key").as_deref(),
        Some("from-elsewhere")
    );
}

#[test]
fn secrets_file_is_read_per_layer_not_from_the_merged_result() {
    let s = Sandbox::new("secretsfile-perlayer");
    let named_secrets = s.root.join("named-secrets.toml");
    std::fs::write(&named_secrets, "[b]\nkey = \"named-value\"\n").unwrap();

    s.config("system", "[providers.a]\napi_key = \"secrets:a.key\"\n")
        .secrets("system", "[a]\nkey = \"system-value\"\n")
        .config(
            "user",
            &format!(
                "secrets_file = \"{}\"\n[providers.b]\napi_key = \"secrets:b.key\"\n",
                named_secrets.display()
            ),
        );

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.a.api_key").as_deref(),
        Some("system-value")
    );
    assert_eq!(
        string(&cfg, "providers.b.api_key").as_deref(),
        Some("named-value")
    );
}

#[test]
fn the_conventional_secrets_path_still_works_without_a_directive() {
    let s = Sandbox::new("secretsfile-conventional");
    s.config(
        "user",
        "[providers.openrouter]\napi_key = \"secrets:openrouter.api_key\"\n",
    )
    .secrets("user", "[openrouter]\napi_key = \"conventional\"\n");

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.openrouter.api_key").as_deref(),
        Some("conventional")
    );
}

#[test]
fn disallowed_tools_is_valid_in_config() {
    let s = Sandbox::new("disallowed");
    s.config("system", "disallowed_tools = [\"bash\"]\n")
        .config("user", "disallowed_tools = [\"+write\"]\n");

    let cfg = s.ok();
    assert_eq!(
        array(&cfg, "disallowed_tools"),
        Some(vec_of(&["bash", "write"]))
    );
    assert!(cfg.diagnostics().items().is_empty(), "{:?}", messages(&cfg));
}

#[test]
fn a_declared_secrets_file_replaces_the_conventional_one_entirely() {
    let s = Sandbox::new("secretsfile-no-merge");
    let declared = s.root.join("declared.toml");
    std::fs::write(&declared, "[a]\nonly_in_declared = \"yes\"\n").unwrap();

    s.config(
        "user",
        &format!(
            "secrets_file = \"{}\"\n\
             [providers.x]\n\
             from_declared = \"secrets:a.only_in_declared\"\n\
             from_conventional = \"secrets:a.only_in_conventional\"\n",
            declared.display()
        ),
    )
    .secrets("user", "[a]\nonly_in_conventional = \"should not load\"\n");

    let err = s.err();
    assert!(err.diagnostics.has_fatal());
    assert!(err.to_string().contains("secrets:a.only_in_conventional"), "{err}");
    s.config("user", &format!("secrets_file = \"{}\"\n[providers.x]\nfrom_declared = \"secrets:a.only_in_declared\"\n", declared.display()));
    assert_eq!(string(&s.ok(), "providers.x.from_declared").as_deref(), Some("yes"));
}

#[test]
fn secrets_file_may_point_outside_the_resolute_home() {
    let s = Sandbox::new("secretsfile-outside");
    let outside = resolute::storage::scratch::root().join(format!(
        "resolute-vault-{}-{:?}.toml",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&outside, "[vault]\ntoken = \"from-the-vault\"\n").unwrap();

    s.config(
        "user",
        &format!(
            "secrets_file = \"{}\"\n[providers.x]\napi_key = \"secrets:vault.token\"\n",
            outside.display()
        ),
    );

    let cfg = s.ok();
    assert_eq!(
        string(&cfg, "providers.x.api_key").as_deref(),
        Some("from-the-vault")
    );
    let _ = std::fs::remove_file(&outside);
}

#[test]
fn config_show_never_prints_a_credential() {
    let s = Sandbox::new("config-show-redacts");
    s.config(
        "user",
        "[model]\napi_key = \"secrets:openrouter.api_key\"\n",
    )
    .secrets(
        "user",
        "[openrouter]\napi_key = \"tk-or-v1-totallysecret\"\n",
    );
    let cfg = s.ok();

    assert_eq!(
        cfg.get("model.api_key").and_then(|e| e.node.as_str()),
        Some("tk-or-v1-totallysecret")
    );
    let shown = config::render_show(&cfg);
    assert!(
        !shown.contains("tk-or-v1-totallysecret"),
        "config show leaked the API key:\n{shown}"
    );
    assert!(
        shown.contains("\"secrets:openrouter.api_key\""),
        "config show prints a redaction where the reference an operator wrote would \
         tell them which secret to change:\n{shown}"
    );
}

#[test]
fn a_standing_permission_that_can_match_nothing_is_named() {
    let s = Sandbox::new("inertgrant");
    s.config(
        "user",
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:src/**\"\n",
    );

    let msgs = messages(&s.ok());
    assert!(
        says(&msgs, "`[[grants]]` for `Bash` is scoped to `write:src/**`"),
        "a row that admits nothing is not named: {msgs:?}"
    );
    assert!(
        says(&msgs, "write:**"),
        "the warning does not say what would stand for every call: {msgs:?}"
    );
}

#[test]
fn control_a_standing_permission_that_can_match_is_left_alone() {
    let s = Sandbox::new("livegrant");
    s.config(
        "user",
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:src/**\"\n",
    );

    let msgs = messages(&s.ok());
    assert!(
        !says(&msgs, "admits nothing"),
        "a row that can match was named as one that cannot: {msgs:?}"
    );
}
