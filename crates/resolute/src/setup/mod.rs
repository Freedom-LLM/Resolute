pub mod assistant;
pub mod cadence;
pub mod credentials;
pub mod doctor;
pub mod firewall;
pub mod home_network;
pub mod isolation;
pub mod model;
pub mod programs;
pub mod platforms;
pub mod prompt;
pub mod silent;
pub mod systemd;
pub mod updates;

use std::io;

use crate::storage::Layout;
use crate::storage::perms::{Class, Policy};
use model::{ModelConfig, Step1};
use prompt::Prompt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    All,
    Model,
    Systemd,
    Credentials,
    Updates,
    Assistant,
    Dashboard,
    Programs,
    Platforms,
    Doctor,
}

impl Which {
    pub fn parse(arg: Option<&str>) -> Option<Which> {
        match arg {
            None => Some(Which::All),
            Some("model") => Some(Which::Model),
            Some("systemd") => Some(Which::Systemd),
            Some("credentials") => Some(Which::Credentials),
            Some("updates") => Some(Which::Updates),
            Some("assistant") => Some(Which::Assistant),
            Some("dashboard") => Some(Which::Dashboard),
            Some("programs") => Some(Which::Programs),
            Some("platforms") => Some(Which::Platforms),
            Some("doctor") => Some(Which::Doctor),
            Some(_) => None,
        }
    }
}

pub const NOT_AN_OPERATOR_AT_A_TERMINAL: &str = "Setup asks its questions only of an operator at a terminal, and stdin is not one. To answer from a pipe on purpose, run it again with `--answers-on-stdin`.";

pub const RUN_BY_A_TOOL: &str = "Setup asks its questions only of an operator at a terminal, and this process is in a session's tool tree, so it asks and installs nothing. Run `resolute setup` in your own terminal.";

pub fn attended(stdin_is_a_terminal: bool, answers_on_stdin: bool, tool_owner: Option<&std::ffi::OsStr>) -> Result<(), String> {
    if tool_owner.is_some_and(|owner| !owner.is_empty()) || crate::sandbox::kill::inside_a_tool_tree()? {
        return Err(RUN_BY_A_TOOL.to_string());
    }
    if !stdin_is_a_terminal && !answers_on_stdin {
        return Err(NOT_AN_OPERATOR_AT_A_TERMINAL.to_string());
    }
    Ok(())
}

pub fn an_operator_is_at_the_terminal(answers_on_stdin: bool) -> Result<(), String> {
    attended(
        std::io::IsTerminal::is_terminal(&std::io::stdin()),
        answers_on_stdin,
        std::env::var_os(crate::sandbox::kill::PROCESS_OWNER).as_deref(),
    )
}

pub struct Env<'a> {
    pub layout: &'a Layout,
    pub policy: Policy,
    pub probe: &'a mut dyn model::Probe,
    pub ollama: &'a dyn model::OllamaSource,
    pub host: &'a dyn systemd::SystemdHost,
    pub daemon: &'a dyn doctor::DaemonStatus,
    pub unit_dir: std::path::PathBuf,
    pub lacking: Vec<crate::install::optional::Lack>,
    pub installer: &'a mut dyn programs::Installer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub model: Option<ModelConfig>,
    pub model_skipped: bool,
    pub systemd: Option<systemd::Step2>,
    pub report: Option<doctor::Report>,
}

pub fn run(p: &mut dyn Prompt, env: &mut Env<'_>, which: Which) -> io::Result<Outcome> {
    let (already, unread) = match existing_model(env.layout) {
        Ok(found) => (found, None),
        Err(why) => (None, Some(why)),
    };

    let mut outcome = Outcome {
        model: already.clone(),
        model_skipped: false,
        systemd: None,
        report: None,
    };

    if let Some(why) = &unread {
        p.say("");
        p.say(&format!("Step 1: model - configuration does not load, nothing changed: {why}"));
        p.say("Fix: resolute config check, then resolute setup");
        if which == Which::All {
            return Ok(outcome);
        }
    } else if which == Which::Model || (which == Which::All && already.is_none()) {
        match model::run(p, env.probe, env.ollama)? {
            Step1::Configured(mut cfg) => {
                let _provider_guard = crate::cli::providers::own_provider_lock(env.layout).map_err(io::Error::other)?;
                if let Some(label) = &cfg.own_label { crate::cli::providers::new_provider_in(env.layout, label).map_err(io::Error::other)?; }
                model::offer_test_prompt(p, env.probe, &cfg)?;
                let dropped = save_model(env.layout, env.policy, &mut cfg)?;
                if !dropped.is_empty() {
                    p.say(&format!("Removed from [model]: {}. To keep one: add it back to [model] in config.toml.", dropped.join(", ")));
                }
                outcome.model = Some(*cfg);
            }
            Step1::Skipped => outcome.model_skipped = true,
        }
    } else if which == Which::All && already.is_some() {
        p.say("");
        p.say("Step 1: model - configured. Change: resolute setup model");
    }

    let answered = cadence::Marker::read(env.layout).has("systemd")
        || systemd::starts_at_login_already(env.host, &env.unit_dir, &systemd::unit_name_for(env.layout));
    if which == Which::Systemd || (which == Which::All && !answered) {
        let step = systemd::run(p, env.host, &env.unit_dir, env.layout)?;
        if step == systemd::Step2::NoSystemd {
            if which == Which::All {
                p.say("");
                p.say("Step 2: start at login");
            }
            p.say(systemd::NO_USER_MANAGER);
        }
        outcome.systemd = Some(step);
    } else if which == Which::All && env.host.detected() {
        p.say("");
        p.say("Step 2: start at login - answered. Change: resolute setup systemd");
        outcome.systemd = Some(systemd::Step2::AlreadyAnswered);
    }

    if which == Which::All {
        isolation::offer_namespace_profile(p)?;
    }

    if which == Which::Credentials {
        credentials::run(p, env.layout, false)?;
    } else if which == Which::All && !crate::daemon::credentials::is_set(env.layout.root()) {
        p.say("");
        p.say(&the_password_step(&crate::daemon::credentials::reset_command()));
    }

    if which == Which::Updates || (which == Which::All && !updates::is_answered(env.layout)) {
        if which == Which::All {
            p.say("");
            p.say("Step 4: updates");
        }
        updates::ask_update_mode(p, env.layout)?;
    }

    if which == Which::Platforms {
        platforms::run(p, env.layout)?;
    }

    if which == Which::Assistant {
        assistant::explain_the_own_agent(p, env.layout)?;
    }

    if which == Which::Dashboard || (which == Which::All && !home_network::home_network_is_answered(env.layout)) {
        if which == Which::All {
            p.say("");
            p.say("Step 5: dashboard on the home network");
        }
        home_network::ask_about_the_home_network(p, env.layout)?;
    }

    if matches!(which, Which::All | Which::Programs) {
        programs::offer(p, &env.lacking, env.installer)?;
    }

    if matches!(which, Which::All | Which::Doctor) {
        let survey = crate::install::requirements::Survey::probe(env.layout.root());
        let reach = match outcome.model.as_ref() {
            Some(_) => Some(env.probe.reach_the_backend()),
            None => None,
        };
        let report = doctor::check(env.layout, &survey, env.daemon, outcome.model.as_ref(), reach.as_ref());
        doctor::run(p, &report);
        outcome.report = Some(report);
    }

    Ok(outcome)
}

fn existing_model(layout: &Layout) -> Result<Option<ModelConfig>, String> {
    existing_model_in(&crate::config::load::Paths::for_the_daemon(layout.root()))
}

fn existing_model_in(paths: &crate::config::load::Paths) -> Result<Option<ModelConfig>, String> {
    let cfg = crate::config::load(paths).map_err(|why| why.to_string())?;
    let text = |key: &str| {
        cfg.get(&format!("model.{key}"))
            .and_then(|entry| entry.node.as_str())
            .map(str::to_string)
    };
    let (Some(backend), Some(model_id)) = (text("backend"), text("id")) else {
        return Ok(None);
    };
    if model_id.trim().is_empty() {
        return Err("The saved default model id is empty. The operator adds a model on Settings, Models, or runs resolute config set model.id <id> before saving it again.".into());
    }
    Ok(Some(ModelConfig {
        backend,
        model_id,
        license_class: text("license_class")
            .as_deref()
            .and_then(crate::events::LicenseClass::parse)
            .unwrap_or(crate::events::LicenseClass::Proprietary)
            .as_str()
            .to_string(),
        key_storage: None,
        key_value: text("api_key"),
        base_url: text("base_url"),
        context_length: cfg
            .get("model.context_length")
            .and_then(|entry| entry.node.as_integer())
            .map(|n| n as u32),
        own_label: None,
    }))
}

fn save_model(layout: &Layout, policy: Policy, cfg: &mut ModelConfig) -> io::Result<Vec<String>> {
    #[cfg(test)]
    { save_model_checked(layout, policy, cfg, &|| {}) }
    #[cfg(not(test))]
    { save_model_checked(layout, policy, cfg) }
}

fn save_model_checked(layout: &Layout, policy: Policy, cfg: &mut ModelConfig, #[cfg(test)] stashed: &dyn Fn()) -> io::Result<Vec<String>> {
    if cfg.model_id.trim().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "The default model needs an id. The operator chooses a model with resolute setup model; nothing was saved."));
    }
    crate::storage::atomic::refuse_linked_configuration(&layout.config())?;
    let secret_path = layout.secrets();
    let previous = match crate::storage::atomic::read_regular_text(&secret_path) {
        Ok(text) => Some(text),
        Err(why) if why.kind() == io::ErrorKind::NotFound => None,
        Err(why) => return Err(why),
    };
    let saves_secret = cfg.key_storage == Some(model::KeyStorage::SecretsFile) && cfg.key_value.is_some();
    stash_secret(layout, cfg)?;
    let staged_secret = if saves_secret { Some(crate::storage::atomic::read_regular_text(&secret_path)?) } else { None };
    #[cfg(test)]
    stashed();
    let configuration = std::cell::RefCell::new(None);
    match write_model_recorded(layout, policy, cfg, &configuration) {
        Ok(dropped) => Ok(dropped),
        Err(why) => {
            if let Some((before, prepared)) = configuration.borrow().as_ref()
                && crate::storage::atomic::read_regular_text(layout.config()).is_ok_and(|current| current == *prepared && current != *before)
            {
                let restored = crate::storage::atomic::update(&layout.config(), policy, Class::Private, |current| {
                    if current != prepared { return Err(io::Error::other("another writer changed the configuration; its changes were kept")); }
                    Ok((before.clone(), ()))
                });
                if let Err(rollback) = restored
                    && crate::storage::atomic::read_regular_text(layout.config()).ok().as_deref() != Some(before.as_str())
                {
                    return Err(io::Error::other(format!("Model setup partial: {why}. Configuration not restored: {rollback}. Fix: repair config.toml and secrets.toml (keep both credentials), then retry.")));
                }
            }
            if let Some(staged) = staged_secret {
                let rollback = crate::storage::atomic::update(&secret_path, Policy::new(crate::config::edit::SECRET_MODE), Class::Data, |current| {
                    if current != staged { return Err(io::Error::other("the secrets file was changed by another writer; its changes were kept")); }
                    Ok((previous.clone().unwrap_or_default(), ()))
                });
                if let Err(rollback) = rollback { return Err(io::Error::other(format!("Model not saved: {why}. Previous credential not restored: {rollback}. Fix: repair config.toml and secrets.toml (keep both credentials), then retry."))); }
            }
            Err(io::Error::other(format!("Model not saved: {why}. Previous credential restored. Fix: repair the configuration path, then retry.")))
        }
    }
}

fn stash_secret(layout: &Layout, cfg: &mut ModelConfig) -> io::Result<()> {
    if cfg.key_storage != Some(model::KeyStorage::SecretsFile) {
        return Ok(());
    }
    let Some(secret) = cfg.key_value.clone() else {
        return Ok(());
    };

    crate::config::load::declared_secrets_file(&layout.config()).map_err(|why| {
        io::Error::other(format!("{why}; key not written"))
    })?;
    let path = layout.secrets();
    let backend = cfg.backend.clone();
    crate::storage::atomic::update(&path, Policy::new(crate::config::edit::SECRET_MODE), Class::Data, |existing| {
        let mut doc: toml_edit::DocumentMut = existing
            .parse()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, format!("{err}")))?;
        doc[&backend]["api_key"] = toml_edit::value(secret.as_str());
        Ok((doc.to_string(), ()))
    })?;

    cfg.key_value = Some(format!(
        "{}{backend}.api_key",
        crate::config::secrets::SECRETS_PREFIX
    ));
    Ok(())
}

#[cfg(test)]
fn write_model(layout: &Layout, policy: Policy, cfg: &ModelConfig) -> io::Result<Vec<String>> {
    write_model_recorded(layout, policy, cfg, &std::cell::RefCell::new(None))
}

fn write_model_recorded(layout: &Layout, policy: Policy, cfg: &ModelConfig, recorded: &std::cell::RefCell<Option<(String, String)>>) -> io::Result<Vec<String>> {
    if cfg.model_id.trim().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "The default model needs an id. The operator chooses a model with resolute setup model; nothing was saved."));
    }
    let path = layout.config();
    crate::storage::atomic::refuse_linked_configuration(&path)?;
    let class = crate::storage::perms::class_for_a_configuration(&path);
    crate::storage::atomic::update(&path, policy, class, |existing| {
        crate::storage::atomic::refuse_linked_configuration(&path)?;
        let mut doc: toml_edit::DocumentMut = existing
            .parse()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, format!("{err}")))?;
        if cfg.own_label.is_some() && doc.get("providers").and_then(toml_edit::Item::as_table_like).is_some_and(|providers| providers.contains_key(&cfg.backend)) {
            return Err(io::Error::other(format!("Provider `{}` already exists; nothing replaced. Fix: choose it from the provider list, or use another name.", cfg.backend)));
        }
        let written = ["backend", "id", "license_class", "api_key", "base_url", "context_length"];
        let dropped: Vec<String> = doc
            .get("model")
            .and_then(|model| model.as_table_like())
            .map(|model| {
                model
                    .iter()
                    .map(|(key, _)| key.to_string())
                    .filter(|key| !written.contains(&key.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        doc.remove("model");
        if let (Some(label), Some(url)) = (&cfg.own_label, &cfg.base_url) {
            let mut yours = toml_edit::Table::new();
            yours.insert("label", toml_edit::value(label.as_str()));
            yours.insert("base_url", toml_edit::value(url.as_str()));
            yours.insert("adapter", toml_edit::value(crate::gateway::AdapterId::OpenAiCompat.as_str()));
            if !doc.contains_key("providers") {
                let mut providers = toml_edit::Table::new();
                providers.set_implicit(true);
                doc.insert("providers", toml_edit::Item::Table(providers));
            }
            if let Some(providers) = doc.get_mut("providers").and_then(toml_edit::Item::as_table_mut) {
                providers.insert(&cfg.backend, toml_edit::Item::Table(yours));
            }
        }

        let mut body = doc.to_string();
        if !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str(&render_model(cfg));
        recorded.replace(Some((existing.to_string(), body.clone())));
        Ok((body, dropped))
    })
}

fn render_model(cfg: &ModelConfig) -> String {
    let mut table = toml_edit::Table::new();
    table.insert("backend", toml_edit::value(cfg.backend.as_str()));
    table.insert("id", toml_edit::value(cfg.model_id.as_str()));
    table.insert(
        "license_class",
        toml_edit::value(cfg.license_class.as_str()),
    );
    if let Some(key) = &cfg.key_value {
        table.insert("api_key", toml_edit::value(key.as_str()));
    }
    if let Some(url) = &cfg.base_url {
        table.insert("base_url", toml_edit::value(url.as_str()));
    }
    if let Some(ctx) = cfg.context_length {
        table.insert("context_length", toml_edit::value(ctx as i64));
    }

    let mut doc = toml_edit::DocumentMut::new();
    doc.insert("model", toml_edit::Item::Table(table));
    format!("\n# Written by `resolute setup`.\n{doc}")
}

fn the_password_step(reset: &str) -> String {
    format!("Step 3: select your user password when the launch link opens the dashboard. A forgotten one is reset only as root, so the agent's session tools cannot reset it: on Linux, `{reset}`.")
}

#[cfg(test)]
mod the_password_step_says_why_its_reset_needs_root {
    #[test]
    fn the_reset_command_comes_with_the_reason_it_runs_as_root() {
        let said = super::the_password_step("sudo resolute setup credentials");
        assert!(said.contains("`sudo resolute setup credentials`"), "the step lost the reset command: {said}");
        assert!(said.contains("only as root") && said.contains("session tools cannot reset it"), "a tester is handed sudo to reset their own password with no reason given: {said}");
    }
}

#[cfg(test)]
mod a_model_configured_elsewhere {
    #[test]
    fn a_model_the_system_layer_configures_is_a_configured_model() {
        let dir = crate::storage::scratch::root().join(format!("setup-system-model-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("system")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(dir.join("system").join("config.toml"), "[model]\nbackend = \"ollama\"\nid = \"site/model\"\n").unwrap();
        std::fs::write(dir.join("home").join("config.toml"), "[dashboard]\nenabled = false\n").unwrap();
        let paths = crate::config::load::Paths {
            system_dir: dir.join("system"),
            user_dir: dir.join("home"),
            project_dir: dir.join("home"),
        };
        let found = super::existing_model_in(&paths).ok().flatten().map(|model| model.model_id);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            found.as_deref(),
            Some("site/model"),
            "a model every session starts on, configured in the system layer, reads as no model, so setup asks for one again"
        );
    }

    struct Untouched;

    impl crate::setup::model::OllamaSource for Untouched {
        fn installed_models(&self) -> Option<Vec<String>> {
            None
        }
    }

    impl crate::setup::systemd::SystemdHost for Untouched {
        fn detected(&self) -> bool {
            false
        }
        fn binary_path(&self) -> std::path::PathBuf {
            std::path::PathBuf::new()
        }
        fn enable(&self, _: &std::path::Path, _units: &[String], _start_now: bool) -> Result<(), String> {
            Err("not here".into())
        }
        fn starts_at_login(&self, _unit: &str) -> bool {
            false
        }
    }

    impl crate::setup::doctor::DaemonStatus for Untouched {
        fn running(&self) -> bool {
            false
        }
    }

    #[test]
    fn the_walkthrough_numbers_its_steps_without_a_gap() {
        let dir = crate::storage::scratch::root().join(format!("setup-step-numbers-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::write(layout.config(), "[model]\nbackend = \"custom\"\nid = \"kept/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n").unwrap();
        let mut prompt = crate::setup::prompt::Scripted::new(&[]);
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = super::Env {
            layout: &layout,
            policy: crate::storage::perms::Policy::default(),
            probe: &mut probe,
            ollama: &Untouched,
            host: &Untouched,
            daemon: &Untouched,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        let _ = super::run(&mut prompt, &mut env, super::Which::All);
        let said = prompt.output();
        let _ = std::fs::remove_dir_all(&dir);
        let mut numbers: Vec<u32> = Vec::new();
        for line in said.lines() {
            let Some(rest) = line.trim().strip_prefix("Step ") else { continue };
            let Some(number) = rest.split(':').next().and_then(|digits| digits.parse::<u32>().ok()) else { continue };
            if numbers.last() != Some(&number) {
                numbers.push(number);
            }
        }
        assert!(numbers.len() >= 4 && numbers.contains(&5), "the control failed: the walkthrough did not say its steps: {numbers:?}\n{said}");
        let expected: Vec<u32> = (1..=numbers.len() as u32).collect();
        assert_eq!(numbers, expected, "the walkthrough's steps skip a number or come out of order:\n{said}");
    }

    #[test]
    fn the_walkthrough_says_why_it_skips_starting_at_login_on_a_host_without_systemd() {
        let dir = crate::storage::scratch::root().join(format!("setup-no-user-manager-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::write(layout.config(), "[model]\nbackend = \"custom\"\nid = \"kept/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n").unwrap();
        let mut prompt = crate::setup::prompt::Scripted::new(&[]);
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = super::Env {
            layout: &layout,
            policy: crate::storage::perms::Policy::default(),
            probe: &mut probe,
            ollama: &Untouched,
            host: &Untouched,
            daemon: &Untouched,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        let _ = super::run(&mut prompt, &mut env, super::Which::All);
        let said = prompt.output();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(said.contains("Step 2: start at login") && said.contains(crate::setup::systemd::NO_USER_MANAGER), "the walkthrough skipped starting at login without saying why: {said}");
        assert!(!dir.join("units").exists(), "a unit directory was written on a host without systemd");
    }

    #[test]
    fn a_configuration_that_does_not_load_is_said_and_not_taken_for_no_model() {
        let dir = crate::storage::scratch::root().join(format!("setup-config-broken-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        let written = "[model]\nbackend = \"custom\"\nid = \"kept/model\"\n\n[dashboard\nenabled = false\n";
        std::fs::write(layout.config(), written).unwrap();
        let mut prompt = crate::setup::prompt::Scripted::new(&[]);
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = super::Env {
            layout: &layout,
            policy: crate::storage::perms::Policy::default(),
            probe: &mut probe,
            ollama: &Untouched,
            host: &Untouched,
            daemon: &Untouched,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        let ran = super::run(&mut prompt, &mut env, super::Which::Model);
        let said = prompt.output();
        let after = std::fs::read_to_string(layout.config()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ran.is_ok(), "setup failed instead of saying what is wrong: {ran:?}\n{said}");
        assert!(said.contains("does not load"), "a configuration that does not load was read as no model configured:\n{said}");
        assert_eq!(after, written, "setup rewrote a configuration it could not read");
    }

    #[test]
    fn a_new_first_run_provider_never_replaces_an_existing_provider_or_secret() {
        let dir=crate::storage::scratch::root().join(format!("setup-collision-{}-{:?}",std::process::id(),std::thread::current().id()));
        let _=std::fs::remove_dir_all(&dir);std::fs::create_dir_all(&dir).unwrap();let layout=crate::storage::Layout::at(&dir);
        let before="[providers.own-cloud]\nlabel = \"Own Cloud\"\nbase_url = \"http://127.0.0.1:1/v1\"\nadapter = \"openai\"\n";
        std::fs::write(layout.config(),before).unwrap();std::fs::write(layout.secrets(),"[own-cloud]\napi_key = \"kept-value\"\n").unwrap();let secrets=std::fs::read(layout.secrets()).unwrap();
        let mut prompt=crate::setup::prompt::Scripted::new(&["api","custom","Own Cloud","http://127.0.0.1:2/v1","secrets","replacement-value","test-model","own","n"]);
        let mut probe=crate::setup::model::OfflineProbe;let mut env=super::Env {layout:&layout,policy:crate::storage::perms::Policy::default(),probe:&mut probe,ollama:&Untouched,host:&Untouched,daemon:&Untouched,unit_dir:dir.join("units"),lacking:Vec::new(),installer:&mut crate::setup::programs::NothingRuns};
        let result=super::run(&mut prompt,&mut env,super::Which::Model);
        let after=std::fs::read_to_string(layout.config()).unwrap();let secret_after=std::fs::read(layout.secrets()).unwrap();let _=std::fs::remove_dir_all(&dir);
        assert!(result.is_err(),"first-run silently replaced an existing own provider");assert_eq!(after,before);assert_eq!(secret_after,secrets);
    }

    #[test]
    fn a_model_written_over_names_the_settings_it_did_not_keep() {
        let dir = crate::storage::scratch::root().join(format!("setup-model-kept-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::write(
            layout.config(),
            "[model]\nbackend = \"custom\"\nid = \"old/model\"\ntimeout_sec = 90\nadapter = \"openai\"\n",
        )
        .unwrap();
        let mut prompt = crate::setup::prompt::Scripted::new(&[
            "api", "custom", "Example", "https://endpoint.example/v1", "secrets", "fixture-key", "test-model", "own", "n",
        ]);
        let mut probe = crate::setup::model::OfflineProbe;
        let mut env = super::Env {
            layout: &layout,
            policy: crate::storage::perms::Policy::default(),
            probe: &mut probe,
            ollama: &Untouched,
            host: &Untouched,
            daemon: &Untouched,
            unit_dir: dir.join("units"),
            lacking: Vec::new(),
            installer: &mut crate::setup::programs::NothingRuns,
        };
        super::run(&mut prompt, &mut env, super::Which::Model).unwrap();
        let said = prompt.output();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            said.contains("timeout_sec") && said.contains("adapter"),
            "the model was written over and the settings it dropped were not named:\n{said}"
        );
    }
}

#[cfg(test)]
mod a_provider_of_your_own {
    #[test]
    fn a_provider_named_at_first_run_is_written_under_its_name_and_listed() {
        let dir = crate::storage::scratch::root().join(format!("setup-own-provider-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(dir.clone());
        let cfg = crate::setup::model::ModelConfig {
            backend: "example".into(),
            model_id: "m-1".into(),
            license_class: "proprietary".into(),
            key_storage: None,
            key_value: None,
            base_url: Some("https://llm.example/v1".into()),
            context_length: None,
            own_label: Some("Example".into()),
        };
        super::write_model(&layout, crate::storage::perms::Policy::default(), &cfg).unwrap();
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let loaded = crate::config::load_for_the_daemon(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let loaded = loaded.unwrap_or_else(|err| panic!("the file written does not load: {err}\n{written}"));
        let listed = crate::cli::providers::find_listed(Some(&loaded), "example")
            .unwrap_or_else(|| panic!("the provider named at first run is not on the list:\n{written}"));
        assert!(listed.own && listed.label == "Example" && listed.base_url == "https://llm.example/v1", "{listed:?}");
    }
}

#[cfg(test)]
mod failed_model_save {
    #[test]
    fn setup_refuses_a_blank_model_before_touching_credentials_or_configuration() {
        let root = crate::storage::scratch::root().join(format!("setup-model-complete-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        std::fs::write(layout.config(), "[model]\nid = \"kept\"\n").unwrap();
        let before = std::fs::read_to_string(layout.config()).unwrap();
        let mut cfg = super::ModelConfig { backend: "ollama".into(), model_id: " ".into(), license_class: "own".into(), key_storage: None, key_value: None, base_url: Some("http://localhost:11434/v1".into()), context_length: None, own_label: None };
        assert!(super::save_model(&layout, crate::storage::perms::Policy::default(), &mut cfg).is_err());
        assert!(super::write_model(&layout, crate::storage::perms::Policy::default(), &cfg).is_err());
        assert_eq!(std::fs::read_to_string(layout.config()).unwrap(), before);
        assert!(!layout.secrets().exists());
        cfg.model_id = "served".into();
        super::save_model(&layout, crate::storage::perms::Policy::default(), &mut cfg).unwrap();
        assert!(std::fs::read_to_string(layout.config()).unwrap().contains("served"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn configured_data_mode_never_changes_the_secret_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("setup-data-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        let policy = crate::storage::perms::Policy::from_config(Some("0640")).unwrap();
        crate::setup::silent::run(&layout, policy).unwrap();
        let mut cfg = super::ModelConfig { backend: "openai".into(), model_id: "test-model".into(), license_class: "proprietary".into(), key_storage: Some(super::model::KeyStorage::SecretsFile), key_value: Some("fixture-credential".into()), base_url: None, context_length: None, own_label: None };
        super::save_model(&layout, policy, &mut cfg).unwrap();
        let modes = [layout.config(), layout.secrets()].map(|path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(modes, [0o600, 0o600], "setup configuration and credentials must remain private");
    }

    #[test]
    fn model_credential_snapshots_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check(b"[provider]\napi_key = \"old\"\n", |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap());
            std::fs::write(layout.config(), "[model]\nbackend = \"provider\"\nid = \"old\"\n").unwrap();
            let target = layout.secrets();
            crate::storage::atomic::regular_file_tests::relocated(path, &target, || {
                let mut cfg = super::ModelConfig { backend: "provider".into(), model_id: "new".into(), license_class: "proprietary".into(), key_storage: Some(super::model::KeyStorage::SecretsFile), key_value: Some("replacement".into()), base_url: None, context_length: None, own_label: None };
                super::save_model(&layout, crate::storage::perms::Policy::default(), &mut cfg).map(|_| ()).map_err(|why| why.to_string())
            })
        });
    }

    #[test]
    fn a_failed_model_save_keeps_the_previous_credential() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("setup-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = crate::storage::Layout::at(&dir);
        std::fs::write(layout.config(), "[model]\nbackend = \"openai\"\nid = \"old\"\napi_key = \"secrets:openai.api_key\"\n").unwrap();
        let original = "[openai]\napi_key = \"old credential\"\n";
        std::fs::write(layout.secrets(), original).unwrap();
        let mut cfg = super::ModelConfig { backend: "openai".into(), model_id: "new".into(), license_class: "proprietary".into(), key_storage: Some(super::model::KeyStorage::SecretsFile), key_value: Some("new credential".into()), base_url: None, context_length: None, own_label: None };
        let failed = super::save_model_checked(&layout, crate::storage::perms::Policy::new(0o640), &mut cfg, &|| {
            std::fs::rename(layout.config(), dir.join("previous.toml")).unwrap();
            std::fs::create_dir(layout.config()).unwrap();
        });
        std::fs::remove_dir(layout.config()).unwrap();
        std::fs::rename(dir.join("previous.toml"), layout.config()).unwrap();
        assert!(failed.is_err());
        assert_eq!(std::fs::metadata(layout.secrets()).unwrap().permissions().mode() & 0o777, 0o600, "the credential rollback followed the data policy");
        assert_eq!(std::fs::read_to_string(layout.secrets()).unwrap(), original, "the failed model save changed its old credential");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
pub(crate) fn write_link_gate(layout: &Layout) -> io::Result<Vec<String>> {
    let cfg = ModelConfig { backend: "openai".into(), model_id: "new".into(), license_class: "proprietary".into(), key_storage: None, key_value: None, base_url: None, context_length: None, own_label: None };
    write_model(layout, Policy::default(), &cfg)
}

#[cfg(test)]
mod incomplete_existing_model_tests {
    #[test]
    fn a_saved_blank_model_id_names_the_operator_repair_instead_of_being_resaved() {
        let dir = crate::storage::scratch::root().join(format!("setup-empty-model-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = crate::config::load::Paths { system_dir: dir.join("system"), user_dir: dir.clone(), project_dir: dir.join("project") };
        for id in ["", " "] {
            std::fs::write(dir.join("config.toml"), format!("[model]\nbackend = \"ollama\"\nid = {id:?}\n")).unwrap();
            let refusal = match super::existing_model_in(&paths) { Err(why) => why, Ok(_) => panic!("a blank id was accepted") };
            assert!(refusal.contains("operator") && refusal.contains("resolute config set model.id <id>"));
        }
        std::fs::write(dir.join("config.toml"), "[model]\nbackend = \"ollama\"\nid = \"served\"\n").unwrap();
        assert_eq!(super::existing_model_in(&paths).unwrap().unwrap().model_id, "served");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
