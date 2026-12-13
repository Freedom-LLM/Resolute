use std::path::{Path, PathBuf};

use resolute::setup::doctor::DaemonStatus;
use resolute::setup::model::{ModelConfig, OllamaSource, Probe, Provider, Reach, Step1};
use resolute::setup::prompt::Scripted;
use resolute::setup::systemd::{Step2, SystemdHost};
use resolute::setup::{Env, Which};
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

struct Offline;
impl Probe for Offline {
    fn list_models(&mut self, _p: &Provider, _k: &str, _at: &str) -> Option<Vec<String>> {
        None
    }
    fn vllm_models(&mut self, _u: &str) -> Option<Vec<String>> {
        Some(vec!["local-model.gguf".to_string()])
    }
    fn test_prompt(&mut self, _m: &ModelConfig) -> Result<String, String> {
        Ok("Hello".into())
    }
    fn reach_the_backend(&mut self) -> Reach {
        Reach::Answered("answered".into())
    }
}

struct NoOllama;
impl OllamaSource for NoOllama {
    fn installed_models(&self) -> Option<Vec<String>> {
        None
    }
}

struct NoSystemd;
impl SystemdHost for NoSystemd {
    fn detected(&self) -> bool {
        false
    }
    fn binary_path(&self) -> PathBuf {
        PathBuf::from("/usr/bin/resolute")
    }
    fn enable(&self, _d: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
        Ok(())
    }
    fn starts_at_login(&self, _unit: &str) -> bool {
        false
    }
}

struct WithSystemd;
impl SystemdHost for WithSystemd {
    fn detected(&self) -> bool {
        true
    }
    fn binary_path(&self) -> PathBuf {
        PathBuf::from("/home/op/.local/bin/resolute")
    }
    fn enable(&self, _d: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
        Ok(())
    }
    fn starts_at_login(&self, _unit: &str) -> bool {
        true
    }
}

struct SystemdThatHasPath;
impl SystemdHost for SystemdThatHasPath {
    fn detected(&self) -> bool {
        true
    }
    fn binary_path(&self) -> PathBuf {
        PathBuf::from("/home/op/.local/bin/resolute")
    }
    fn enable(&self, _d: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
        Ok(())
    }
    fn starts_at_login(&self, _unit: &str) -> bool {
        true
    }
    fn login_environment(&self) -> Option<String> {
        Some("LANG=C.UTF-8\nPATH=/usr/bin:/bin\n".to_string())
    }
}

struct UnitsWrittenNotStarted;
impl SystemdHost for UnitsWrittenNotStarted {
    fn detected(&self) -> bool {
        true
    }
    fn binary_path(&self) -> PathBuf {
        PathBuf::from("/home/op/.local/bin/resolute")
    }
    fn enable(&self, _d: &Path, _units: &[String], _start_now: bool) -> Result<(), String> {
        Ok(())
    }
    fn starts_at_login(&self, _unit: &str) -> bool {
        false
    }
}

struct DaemonDown;
impl DaemonStatus for DaemonDown {
    fn running(&self) -> bool {
        false
    }
}

struct Fixture {
    root: PathBuf,
    layout: Layout,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-firstrun-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        resolute::setup::silent::run(&layout, Policy::default()).unwrap();
        Fixture { root, layout }
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.layout.config()).unwrap()
    }

    fn unit_dir(&self) -> PathBuf {
        self.layout.systemd_user()
    }

    fn unit(&self, kind: &str) -> PathBuf {
        self.unit_dir().join(format!("{}.{kind}", resolute::setup::systemd::unit_name_for(&self.layout)))
    }

    fn said(&self, p: &Scripted) -> String {
        p.output()
            .replace(&self.root.to_string_lossy().to_string(), "<root>")
            .to_lowercase()
    }

    fn run(
        &self,
        answers: &[&str],
        host: &dyn SystemdHost,
        which: Which,
    ) -> (Scripted, resolute::setup::Outcome) {
        let mut p = Scripted::new(answers);
        let mut probe = Offline;
        let ollama = NoOllama;
        let daemon = DaemonDown;
        let mut env = Env {
            layout: &self.layout,
            policy: Policy::default(),
            probe: &mut probe,
            ollama: &ollama,
            host,
            daemon: &daemon,
            unit_dir: self.layout.systemd_user(),
            lacking: Vec::new(),
            installer: &mut resolute::setup::programs::NothingRuns,
        };
        let outcome = resolute::setup::run(&mut p, &mut env, which).unwrap();
        (p, outcome)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const API_ANSWERS: &[&str] = &["api", "openrouter", "env", "PATH", "some-model", "n"];

#[test]
fn silent_setup_runs_before_any_prompt() {
    let f = Fixture::new("silent-first");
    assert!(f.layout.root().is_dir());
    assert!(f.layout.config().is_file());
    assert!(f.layout.sessions().is_dir());
}

#[test]
fn the_generated_config_forces_nothing() {
    let f = Fixture::new("no-forced-config");
    let doc: toml_edit::DocumentMut = f.config().parse().unwrap();
    assert!(doc.as_table().is_empty());
}

#[test]
fn a_configured_model_is_written_to_user_config() {
    let f = Fixture::new("writes-model");
    let (_, outcome) = f.run(API_ANSWERS, &NoSystemd, Which::All);

    let cfg = outcome.model.expect("a model should be configured");
    assert_eq!(cfg.model_id, "some-model");
    assert_eq!(cfg.backend, "openrouter");

    let written: toml_edit::DocumentMut = f.config().parse().unwrap();
    let model = written["model"].as_table().expect("[model] should exist");
    assert_eq!(model["id"].as_str(), Some("some-model"));
    assert_eq!(model["backend"].as_str(), Some("openrouter"));
}

#[test]
fn the_model_block_is_written_below_the_reference_header() {
    let f = Fixture::new("model-placement");
    f.run(API_ANSWERS, &NoSystemd, Which::All);

    let body = f.config();
    let header = body.find("# Resolute configuration").expect("header");
    let model = body.find("[model]").expect("[model]");
    assert!(header < model, "the [model] block should follow the header");
}

#[test]
fn license_class_is_recorded_but_never_shown() {
    let f = Fixture::new("license-hidden");
    let (p, outcome) = f.run(API_ANSWERS, &NoSystemd, Which::All);

    assert_eq!(outcome.model.unwrap().license_class, "proprietary");
    let written: toml_edit::DocumentMut = f.config().parse().unwrap();
    assert_eq!(
        written["model"]["license_class"].as_str(),
        Some("proprietary")
    );

    let shown = f.said(&p);
    assert!(
        !shown.contains("license"),
        "license class leaked to the operator"
    );
    assert!(!shown.contains("proprietary"));
}

#[test]
fn an_env_var_reference_keeps_the_key_out_of_every_file() {
    let f = Fixture::new("env-ref");
    f.run(API_ANSWERS, &NoSystemd, Which::All);

    let body = f.config();
    assert!(body.contains("api_key = \"${PATH}\""));
    assert!(
        !f.layout.secrets().exists(),
        "no secrets file should be created"
    );
}

#[test]
fn the_secrets_file_method_puts_the_key_in_the_secrets_file_not_the_config() {
    let f = Fixture::new("secrets-file");
    let answers = &["api", "openai", "secrets", "tk-live-secret", "gpt-5", "n"];
    f.run(answers, &NoSystemd, Which::All);

    let config = f.config();
    assert!(
        !config.contains("tk-live-secret"),
        "the raw key must not be in config.toml"
    );
    assert!(config.contains("api_key = \"secrets:openai.api_key\""));

    let secrets = std::fs::read_to_string(f.layout.secrets()).expect("secrets file");
    assert!(secrets.contains("tk-live-secret"));
}

#[test]
fn the_secrets_file_is_private_not_shareable() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("secrets-perms");
    let answers = &["api", "openai", "secrets", "tk-live-secret", "gpt-5", "n"];
    f.run(answers, &NoSystemd, Which::All);

    let mode = std::fs::metadata(f.layout.secrets())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "the secrets file must be 0600");
}

#[test]
fn skipping_the_model_leaves_the_daemon_usable() {
    let f = Fixture::new("skip-model");
    let (_, outcome) = f.run(&["skip"], &NoSystemd, Which::All);

    assert!(outcome.model.is_none());
    assert!(f.layout.config().is_file());
    let written: toml_edit::DocumentMut = f.config().parse().unwrap();
    assert!(written.get("model").is_none());
}

#[test]
fn systemd_is_skipped_silently_when_absent() {
    let f = Fixture::new("no-systemd");
    let (_, outcome) = f.run(API_ANSWERS, &NoSystemd, Which::All);
    assert_eq!(outcome.systemd, Some(Step2::NoSystemd));
    assert!(!f.unit("service").exists());
    assert!(!f.unit("socket").exists());
}

#[test]
fn a_login_step_left_with_units_written_and_nothing_enabled_is_asked_again() {
    let f = Fixture::new("systemd-interrupted");
    std::fs::create_dir_all(f.unit_dir()).unwrap();
    std::fs::write(f.unit("service"), "[Unit]\n").unwrap();
    std::fs::write(f.unit("socket"), "[Unit]\n").unwrap();
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", "y"];
    let (p, outcome) = f.run(answers, &UnitsWrittenNotStarted, Which::All);
    assert!(
        p.output().contains("Start Resolute automatically on login?"),
        "unit files with nothing enabled were taken as the question answered:\n{}",
        p.output()
    );
    assert!(matches!(outcome.systemd, Some(Step2::Enabled { .. })), "{:?}", outcome.systemd);
}

#[test]
fn systemd_defaults_to_not_enabling() {
    let f = Fixture::new("systemd-default-no");
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", ""];
    let (_, outcome) = f.run(answers, &WithSystemd, Which::All);
    assert_eq!(outcome.systemd, Some(Step2::Declined));
}

#[test]
fn a_second_setup_does_not_ask_about_login_again_or_move_the_units() {
    let f = Fixture::new("systemd-once");
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", "y"];
    f.run(answers, &WithSystemd, Which::All);
    let written = std::fs::read_to_string(f.unit("service")).unwrap();
    let (p, outcome) = f.run(&[], &WithSystemd, Which::All);
    assert_eq!(outcome.systemd, Some(Step2::AlreadyAnswered));
    assert!(
        !p.output().contains("Start Resolute automatically on login?"),
        "the login question was asked again:\n{}",
        p.output()
    );
    let backups: Vec<String> = std::fs::read_dir(f.unit_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".bak"))
        .collect();
    assert!(backups.is_empty(), "a second setup moved the units aside: {backups:?}");
    assert_eq!(std::fs::read_to_string(f.unit("service")).unwrap(), written);
    let (_, again) = f.run(&["y"], &WithSystemd, Which::Systemd);
    assert!(matches!(again.systemd, Some(Step2::Enabled { .. })));
    assert!(
        std::fs::read_dir(f.unit_dir()).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".bak")),
        "asking again on purpose backed up units that had not changed"
    );
}

#[test]
fn accepting_systemd_writes_both_units() {
    let f = Fixture::new("systemd-yes");
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", "y"];
    let (_, outcome) = f.run(answers, &WithSystemd, Which::All);

    match outcome.systemd {
        Some(Step2::Enabled { units }) => assert_eq!(units.len(), 2),
        other => panic!("expected Enabled, got {other:?}"),
    }
    assert!(f.unit("service").is_file());
    assert!(f.unit("socket").is_file());
}

#[test]
fn the_doctor_report_covers_every_declared_area() {
    let f = Fixture::new("doctor-areas");
    let (_, outcome) = f.run(API_ANSWERS, &NoSystemd, Which::All);

    let report = outcome.report.expect("step 3 runs automatically");
    let names: Vec<&str> = report.checks.iter().map(|c| c.name).collect();
    for area in [
        "daemon",
        "sandbox",
        "model",
        "backend",
        "disk",
        "optional deps",
    ] {
        assert!(names.contains(&area), "{area} should be reported");
    }
}

#[test]
fn input_that_ends_at_the_test_message_question_keeps_the_model_typed_before_it() {
    let f = Fixture::new("eof-at-test");
    let (_, outcome) = f.run(&["api", "openrouter", "env", "PATH", "some-model"], &NoSystemd, Which::Model);
    assert_eq!(outcome.model.map(|model| model.model_id), Some("some-model".to_string()), "the model typed before the input ended was thrown away");
    assert!(f.config().contains("some-model"), "the model typed before the input ended was not written: {}", f.config());
}

#[test]
fn input_that_ends_at_the_second_password_skips_the_password_and_says_so() {
    let f = Fixture::new("eof-at-again");
    let (p, _) = f.run(&["a long enough passphrase"], &NoSystemd, Which::Credentials);
    assert!(p.output().contains(&resolute::setup::credentials::the_password_step_skipped()), "{}", p.output());
}

#[test]
fn the_step_headers_number_what_runs_in_the_order_it_runs() {
    let f = Fixture::new("step-order");
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", "y"];
    let (p, _) = f.run(answers, &WithSystemd, Which::All);
    let out = p.output();
    assert!(!out.contains("Add the household assistant?") && !out.contains("Who answers incoming chat messages?"), "{out}");
    assert!(!out.contains("household assistant"), "{out}");
    assert!(!out.contains(" of 3"), "a step count that does not match the questions asked: {out}");
    let at = |header: &str| out.find(header).unwrap_or_else(|| panic!("`{header}` was not shown: {out}"));
    let order = [
        "Step 1: model",
        "Step 2: start at login",
        "Step 3: select your user password",
        "Step 4: updates",
        "Step 5: dashboard on the home network",
        "Last: quick check",
    ];
    assert!(order.windows(2).all(|pair| at(pair[0]) < at(pair[1])), "the headers are not in the order setup runs: {out}");
}

#[test]
fn the_doctor_runs_without_being_asked() {
    let f = Fixture::new("doctor-auto");
    let (p, outcome) = f.run(&["skip"], &NoSystemd, Which::All);
    assert!(outcome.report.is_some());
    assert!(p.output().contains("Last: quick check"));
}

#[test]
fn a_rerun_does_not_ask_again_for_an_already_configured_model() {
    let f = Fixture::new("rerun-keeps-model");
    f.run(API_ANSWERS, &NoSystemd, Which::All);

    let (p, outcome) = f.run(&[], &NoSystemd, Which::All);
    assert_eq!(outcome.model.unwrap().model_id, "some-model");
    assert!(p.output().contains("Step 1: model - configured"));
}

#[test]
fn a_rerun_preserves_existing_config_and_data() {
    let f = Fixture::new("rerun-preserves");
    std::fs::write(f.layout.memory().join("note.md"), "operator data").unwrap();
    f.run(API_ANSWERS, &NoSystemd, Which::All);
    let after_first = f.config();

    f.run(&[], &NoSystemd, Which::All);

    assert_eq!(f.config(), after_first);
    assert_eq!(
        std::fs::read_to_string(f.layout.memory().join("note.md")).unwrap(),
        "operator data"
    );
}

#[test]
fn setup_model_forces_reconfiguration_of_that_step_only() {
    let f = Fixture::new("force-model");
    f.run(API_ANSWERS, &NoSystemd, Which::All);

    let answers = &["api", "anthropic", "env", "PATH", "claude-x", "n"];
    let (_, outcome) = f.run(answers, &WithSystemd, Which::Model);

    assert_eq!(outcome.model.unwrap().model_id, "claude-x");
    assert_eq!(outcome.systemd, None);
    assert_eq!(outcome.report, None);
}

#[test]
fn reconfiguring_replaces_the_model_block_rather_than_duplicating_it() {
    let f = Fixture::new("no-duplicate-model");
    f.run(API_ANSWERS, &NoSystemd, Which::All);
    let answers = &["api", "anthropic", "env", "PATH", "claude-x", "n"];
    f.run(answers, &NoSystemd, Which::Model);

    let body = f.config();
    assert_eq!(body.matches("[model]").count(), 1, "config:\n{body}");
    let doc: toml_edit::DocumentMut = body.parse().unwrap();
    assert_eq!(doc["model"]["id"].as_str(), Some("claude-x"));
}

#[test]
fn setup_doctor_runs_only_the_report() {
    let f = Fixture::new("force-doctor");
    let (_, outcome) = f.run(&[], &WithSystemd, Which::Doctor);
    assert!(outcome.report.is_some());
    assert_eq!(outcome.systemd, None);
}

#[test]
fn an_unknown_step_name_is_rejected() {
    assert_eq!(Which::parse(None), Some(Which::All));
    assert_eq!(Which::parse(Some("model")), Some(Which::Model));
    assert_eq!(Which::parse(Some("systemd")), Some(Which::Systemd));
    assert_eq!(Which::parse(Some("doctor")), Some(Which::Doctor));
    assert_eq!(Which::parse(Some("telemetry")), None);
}

#[test]
fn telemetry_is_never_mentioned_during_first_run() {
    let f = Fixture::new("no-telemetry");
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", "y"];
    let (p, _) = f.run(answers, &WithSystemd, Which::All);
    assert!(
        !f.said(&p).contains("telemetry"),
        "telemetry must not appear in the wizard"
    );
}

#[test]
fn no_freedom_llm_model_is_offered_anywhere_in_the_wizard() {
    let f = Fixture::new("no-default-model");
    let (p, _) = f.run(&["skip"], &NoSystemd, Which::All);
    let shown = f.said(&p);
    for name in [
        "freedom-llm",
        "freedomllm",
        "freedom llm model",
        "pathfinder",
        "minuteman",
    ] {
        assert!(!shown.contains(name), "{name} must not be offered");
    }
}

#[test]
fn the_local_path_is_own_class_and_the_api_path_is_proprietary() {
    let f = Fixture::new("license-by-path");
    let answers = &["local", "llamacpp", "", "1", "n"];
    let (_, outcome) = f.run(answers, &NoSystemd, Which::Model);
    assert_eq!(outcome.model.unwrap().license_class, "own");
}

#[test]
fn a_local_server_address_without_a_scheme_is_asked_again_rather_than_saved() {
    for server in ["llamacpp", "vllm"] {
        let f = Fixture::new(&format!("schemeless-{server}"));
        let (p, outcome) = f.run(&["local", server, "localhost:8000/v1", "http://localhost:8000/v1", "1", "n"], &NoSystemd, Which::Model);
        assert!(p.output().contains("`localhost:8000/v1` is not an address Resolute can send to"), "{}", p.output());
        assert_eq!(
            outcome.model.and_then(|model| model.base_url),
            Some("http://localhost:8000/v1".to_string()),
            "{server}: an address with no scheme was saved, so every request fails while doctor calls the backend reachable"
        );
    }
}

#[test]
fn a_skipped_step1_still_reports_a_yellow_model_check() {
    let f = Fixture::new("skip-then-doctor");
    let (_, outcome) = f.run(&["skip"], &NoSystemd, Which::All);
    let report = outcome.report.unwrap();
    let model = report.checks.iter().find(|c| c.name == "model").unwrap();
    assert_eq!(model.health, resolute::setup::doctor::Health::Yellow);
    assert_ne!(report.worst(), resolute::setup::doctor::Health::Green);
}

#[test]
fn step1_returns_skipped_rather_than_a_placeholder_model() {
    let mut p = Scripted::new(&["skip"]);
    let mut probe = Offline;
    let step = resolute::setup::model::run(&mut p, &mut probe, &NoOllama).unwrap();
    assert_eq!(step, Step1::Skipped);
}

#[test]
fn a_key_in_a_variable_the_login_daemon_lacks_is_said_with_the_way_to_give_it() {
    let answers = &["api", "openrouter", "env", "PATH", "some-model", "n", "y"];
    for (host, lacks) in [(&WithSystemd as &dyn SystemdHost, true), (&SystemdThatHasPath as &dyn SystemdHost, false)] {
        let f = Fixture::new(if lacks { "login-env-lacks" } else { "login-env-has" });
        let (p, outcome) = f.run(answers, host, Which::All);
        assert!(matches!(outcome.systemd, Some(Step2::Enabled { .. })), "the control failed: login start was not enabled: {:?}", outcome.systemd);
        assert!(f.config().contains("${PATH}"), "the control failed: the key is not a variable reference:\n{}", f.config());
        let warned = p.output().contains("The configuration reads $PATH") && p.output().contains("environment.d");
        assert_eq!(warned, lacks, "the login daemon's missing variable was {} said:\n{}", if lacks { "not" } else { "wrongly" }, p.output());
    }
}

#[test]
fn a_skipped_model_step_promises_only_what_run_does() {
    let f = Fixture::new("skip-promise");
    let (p, _) = f.run(&["skip"], &NoSystemd, Which::All);
    assert!(p.output().contains("Model: skipped"), "the control failed: the skip was not taken:\n{}", p.output());
    assert!(!p.output().contains("will ask for a model"), "skip promises a question that `resolute run` never asks:\n{}", p.output());
    assert!(
        !p.output().replace('\n', " ").contains("refuses to start a session"),
        "skip says `resolute run` refuses to start a session without a model, and it starts one that answers by naming `resolute setup model`:\n{}",
        p.output()
    );
    assert!(p.output().contains("resolute setup model"), "skip does not name the command that configures a model later:\n{}", p.output());
}
