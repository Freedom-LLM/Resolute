use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use crate::permission_files::{layout, private_replacement, private_replacement_of};

#[test]
fn model_setup_keeps_operator_configuration_private() {
    let layout = layout("model");
    let write = |provider: &str| {
        let mut prompt = crate::setup::prompt::Scripted::new(&[
            "api", "custom", provider, "https://endpoint.example/v1", "secrets", "fixture-key", "test-model", "own", "n",
        ]);
        let mut probe = crate::setup::model::OfflineProbe;
        let quiet = Quiet;
        let mut env = crate::setup::Env {
            layout: &layout, policy: crate::storage::perms::Policy::default(), probe: &mut probe,
            ollama: &quiet, host: &quiet, daemon: &quiet, unit_dir: layout.root().join("units"),
            lacking: Vec::new(), installer: &mut crate::setup::programs::NothingRuns,
        };
        crate::setup::run(&mut prompt, &mut env, crate::setup::Which::Model).unwrap();
        assert!(prompt.exhausted());
    };
    let path = layout.config();
    write("Example");
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let mut held = std::fs::File::open(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    write("Second Example");
    assert_ne!(held.metadata().unwrap().ino(), std::fs::metadata(&path).unwrap().ino());
    let mut bytes = Vec::new(); held.read_to_end(&mut bytes).unwrap(); assert_eq!(bytes, original);
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::remove_dir_all(layout.root()).unwrap();
}

#[test]
fn approved_commands_are_published_privately() {
    let layout = layout("approval");
    let approval = crate::contribution::approval::Approval {
        kind: crate::contribution::Kind::Agent, name: "test-agent".into(), version: "test".into(), trust: None, key: None,
        reach: crate::contribution::approval::Reach::new().scope("command", "program --account operator"), approved_at: "test".into(),
    };
    private_replacement(&layout.root().join(crate::contribution::approval::FILE), || approval.write(layout.root()).unwrap());
    assert_eq!(crate::contribution::approval::Approval::read(layout.root()).unwrap().unwrap(), approval);
    std::fs::remove_dir_all(layout.root()).unwrap();
}

#[test]
fn plugin_schema_record_and_forget_publish_private_replacements() {
    let layout = layout("schemas");
    let entry = crate::plugin::toolcache::Entry {
        version: "test".into(), fingerprint: [1, 2, 3, 4], refused_tools: vec![],
        tools: vec![crate::plugin::toolcache::CachedTool { name: "lookup".into(), description: "operator account".into(), input_schema: serde_json::json!({"type": "object"}), annotations: Default::default() }],
    };
    let path = crate::plugin::toolcache::path(&layout);
    private_replacement(&path, || crate::plugin::toolcache::record(&layout, "test-plugin", &entry));
    assert_eq!(crate::plugin::toolcache::load(&layout).get("test-plugin"), Some(&entry));
    private_replacement(&path, || crate::plugin::toolcache::forget(&layout, "test-plugin"));
    assert!(crate::plugin::toolcache::load(&layout).is_empty());
    std::fs::remove_dir_all(layout.root()).unwrap();
}

#[test]
fn config_update_uses_the_operator_data_class() {
    let source = include_str!("../../src/main.rs");
    let update = source
        .split("fn cmd_config_check(")
        .last()
        .unwrap()
        .split("Updated {}")
        .next()
        .unwrap();
    assert!(
        update.len() < source.len(),
        "this gate finds the update by the confirmation it writes, and that marker is \
         not in the source"
    );
    assert!(
        update.contains("resolute::storage::atomic::update("),
        "a config update must read, change and publish under one hold through the \
         private atomic writer"
    );
    assert!(
        update.contains("resolute::storage::perms::class_for_a_configuration(&path)"),
        "a config update must use the private configuration class so authority never follows the data mode"
    );
    assert!(!update.contains("Class::Shareable"), "the config update asked for a shareable file whatever it holds");
}

#[test]
fn model_manifests_are_private_atomic_replacements() {
    use crate::gateway::manifest::{Fallback, InstructionTier, Manifest, Sampling};
    let layout = layout("model-manifest");
    let manifest = Manifest {
        id: "test-model".into(), name: "Test model".into(), description: None,
        backend: "openai_compat".into(), license_class: "own".into(), added_at: None,
        added_by: None, config_key: "custom".into(),
        sampling: Sampling { temperature: None, max_tokens: None, top_p: None },
        window: 4096, oversized_threshold: None, ingestion_stub_bytes: None,
        pruning_threshold: None, compaction_threshold: None, tool_calls: None, vision: None,
        instruction_tier: InstructionTier::Medium, fallback: Fallback::default(), unknown_fields: vec![],
    };
    let path = layout.models().join("test-model/manifest.toml");
    private_replacement(&path, || { crate::gateway::store::write(&layout.models(), &manifest).unwrap(); });
    assert!(std::fs::read_to_string(&path).unwrap().contains("Test model"));
    std::fs::remove_dir_all(layout.root()).unwrap();
}

struct Quiet;

impl crate::setup::model::OllamaSource for Quiet {
    fn installed_models(&self) -> Option<Vec<String>> { panic!("the API fixture must not inspect local models") }
}

impl crate::setup::systemd::SystemdHost for Quiet {
    fn detected(&self) -> bool { panic!("model setup must not inspect systemd") }
    fn binary_path(&self) -> std::path::PathBuf { panic!("model setup must not find a binary") }
    fn enable(&self, _: &std::path::Path, _units: &[String], _start_now: bool) -> Result<(), String> { panic!("model setup must not enable a service") }
    fn starts_at_login(&self, _unit: &str) -> bool { panic!("model setup must not inspect systemd") }
}

impl crate::setup::doctor::DaemonStatus for Quiet {
    fn running(&self) -> bool { panic!("model setup must not inspect a daemon") }
}

#[test]
fn an_instruction_tier_override_is_a_private_replacement() {
    let layout = layout("tier-override");
    crate::cli::models::run(
        &layout,
        None,
        &["add", "--backend", "openrouter", "--id", "vendor/example"],
    )
    .expect("a model to override");
    let path = layout.license_overrides();
    let held = b"[[model]]\nid = \"vendor/held\"\ninstruction_tier = \"low\"\n";
    private_replacement_of(&path, held, || {
        crate::cli::models::run(&layout, None, &["edit", "vendor/example", "--instruction-tier", "high"])
            .expect("the override is written");
    });
    assert!(std::fs::read_to_string(&path).unwrap().contains("high"));
    std::fs::remove_dir_all(layout.root()).unwrap();
}

#[test]
fn command_writers_do_not_replace_the_configured_policy_with_the_default() {
    let source = include_str!("../../src/main.rs");
    for name in ["cmd_sessions_clean", "cmd_daemon_start", "cmd_setup", "cmd_config_check"] {
        let marker = format!("fn {name}(");
        let function = source.split(&marker).nth(1).unwrap().split("\nfn ").next().unwrap();
        assert!(!function.contains("storage::perms::Policy::default()"), "{name} ignores file_permissions");
    }
}
